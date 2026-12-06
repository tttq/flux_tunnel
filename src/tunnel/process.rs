//! cloudflared 子进程生命周期管理与日志解析。

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;

use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::config::schema::TunnelConfig;

use super::config::build_args;

#[derive(Debug, Clone, Serialize)]
pub struct ProcessStatus {
    pub id: String,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub uptime_secs: u64,
    pub healthy: bool,
    pub exited: bool,
    pub exit_reason: Option<String>,
    pub connections: usize,
    pub edge_locations: Vec<String>,
    pub edges: Vec<String>,
    pub protocol: String,
    pub args: Vec<String>,
}

pub struct TunnelProcess {
    pub id: String,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub args: Vec<String>,
    pub edges: Vec<String>,
    pub protocol: String,
    child: AsyncMutex<Option<Child>>,
    pub healthy: AtomicBool,
    pub exited: AtomicBool,
    exit_reason: Mutex<Option<String>>,
    connections: AtomicUsize,
    conn_indexes: Mutex<HashSet<usize>>,
    edge_locations: Mutex<Vec<String>>,
    recent_logs: Mutex<VecDeque<String>>,
}

impl TunnelProcess {
    /// 启动 cloudflared。Token 通过环境变量传入，避免出现在命令行与日志中。
    pub async fn spawn(
        binary: &Path,
        cfg: &TunnelConfig,
        token: &str,
        edges: &[String],
        logs: Arc<LogStore>,
        generation: u64,
    ) -> AppResult<Arc<Self>> {
        if token.trim().is_empty() {
            return Err(AppError::bad_request("隧道 Token 为空"));
        }
        let args = build_args(cfg, edges);
        let mut command = Command::new(binary);
        command
            .args(&args)
            .env("TUNNEL_TOKEN", token)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.as_std_mut().creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }

        let mut child = command
            .spawn()
            .map_err(|e| AppError::internal(format!("无法启动 cloudflared：{e}")))?;
        let pid = child.id().unwrap_or(0);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let process = Arc::new(Self {
            id: format!("tunnel-{generation}"),
            pid,
            started_at: Utc::now(),
            args: args.clone(),
            edges: edges.to_vec(),
            protocol: cfg.protocol.clone(),
            child: AsyncMutex::new(Some(child)),
            healthy: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            exit_reason: Mutex::new(None),
            connections: AtomicUsize::new(0),
            conn_indexes: Mutex::new(HashSet::new()),
            edge_locations: Mutex::new(Vec::new()),
            recent_logs: Mutex::new(VecDeque::new()),
        });

        if let Some(stdout) = stdout {
            spawn_reader(process.clone(), stdout, logs.clone());
        }
        if let Some(stderr) = stderr {
            spawn_reader(process.clone(), stderr, logs.clone());
        }
        spawn_monitor(process.clone(), logs.clone());

        logs.info(
            "tunnel",
            format!(
                "cloudflared 已启动：pid={pid}，协议={}，边节点={}",
                cfg.protocol,
                if edges.is_empty() {
                    "自动".to_string()
                } else {
                    edges.join(", ")
                }
            ),
        );
        Ok(process)
    }

    fn ingest_line(&self, line: &str, logs: &LogStore) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        {
            let mut recent = self.recent_logs.lock().expect("recent logs poisoned");
            if recent.len() >= 300 {
                recent.pop_front();
            }
            recent.push_back(line.to_string());
        }
        let lower = line.to_ascii_lowercase();
        let is_error =
            lower.contains(" err ") || lower.contains("error") || lower.contains("failed");
        let is_warn = lower.contains(" warn ") || lower.contains("retrying");
        let level = if is_error {
            "error"
        } else if is_warn {
            "warn"
        } else {
            "info"
        };
        logs.push(
            "tunnel",
            level,
            format!("[{}] {}", self.id, truncate_line(line)),
        );

        if lower.contains("registered tunnel connection") {
            self.healthy.store(true, Ordering::SeqCst);
            if let Some(index) =
                extract_value(line, "connIndex=").and_then(|v| v.parse::<usize>().ok())
            {
                let mut indexes = self.conn_indexes.lock().expect("conn indexes poisoned");
                if indexes.insert(index) {
                    self.connections.store(indexes.len(), Ordering::SeqCst);
                }
            }
            if let Some(location) = extract_value(line, "location=") {
                let location = location.to_uppercase();
                let mut locations = self.edge_locations.lock().expect("locations poisoned");
                if !locations.contains(&location) {
                    locations.push(location);
                }
            }
        }
    }

    pub async fn stop(&self) {
        self.healthy.store(false, Ordering::SeqCst);
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        self.exited.store(true, Ordering::SeqCst);
        let mut reason = self.exit_reason.lock().expect("exit reason poisoned");
        if reason.is_none() {
            *reason = Some("已手动停止".to_string());
        }
    }

    pub fn status(&self) -> ProcessStatus {
        let uptime_secs = (Utc::now() - self.started_at).num_seconds().max(0) as u64;
        ProcessStatus {
            id: self.id.clone(),
            pid: self.pid,
            started_at: self.started_at,
            uptime_secs,
            healthy: self.healthy.load(Ordering::SeqCst) && !self.exited.load(Ordering::SeqCst),
            exited: self.exited.load(Ordering::SeqCst),
            exit_reason: self
                .exit_reason
                .lock()
                .expect("exit reason poisoned")
                .clone(),
            connections: self.connections.load(Ordering::SeqCst),
            edge_locations: self
                .edge_locations
                .lock()
                .expect("locations poisoned")
                .clone(),
            edges: self.edges.clone(),
            protocol: self.protocol.clone(),
            args: self.args.clone(),
        }
    }

    pub fn is_alive(&self) -> bool {
        !self.exited.load(Ordering::SeqCst)
    }
}

fn truncate_line(line: &str) -> String {
    let max = 1000;
    if line.chars().count() <= max {
        line.to_string()
    } else {
        line.chars().take(max).collect::<String>() + "…"
    }
}

fn extract_value(line: &str, key: &str) -> Option<String> {
    let start = line.find(key)? + key.len();
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == ',' || c == '}')
        .unwrap_or(rest.len());
    let value = rest[..end].trim().trim_matches('"');
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn spawn_reader(
    process: Arc<TunnelProcess>,
    stream: impl AsyncRead + Unpin + Send + 'static,
    logs: Arc<LogStore>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            process.ingest_line(&line, &logs);
        }
    });
}

fn spawn_monitor(process: Arc<TunnelProcess>, logs: Arc<LogStore>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let status = {
                let mut guard = process.child.lock().await;
                match guard.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => Some(status.to_string()),
                        _ => None,
                    },
                    None => None,
                }
            };
            match status {
                Some(status) => {
                    process.healthy.store(false, Ordering::SeqCst);
                    process.exited.store(true, Ordering::SeqCst);
                    let reason = format!("进程退出：{status}");
                    {
                        let mut slot = process.exit_reason.lock().expect("exit reason poisoned");
                        if slot.is_none() {
                            *slot = Some(reason.clone());
                        }
                    }
                    logs.warn("tunnel", format!("[{}] cloudflared {reason}", process.id));
                    break;
                }
                None => {
                    // 子进程被 stop() 主动取下时也结束监控。
                    let guard = process.child.lock().await;
                    if guard.is_none() {
                        break;
                    }
                }
            }
        }
    });
}
