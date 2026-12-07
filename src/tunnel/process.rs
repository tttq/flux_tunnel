//! cloudflared 子进程生命周期管理与日志解析。

use std::collections::{HashSet, VecDeque};
use std::net::TcpListener;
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
    pub metrics_port: u16,
    pub args: Vec<String>,
}

pub struct TunnelProcess {
    pub id: String,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub args: Vec<String>,
    pub edges: Vec<String>,
    pub protocol: String,
    pub metrics_port: u16,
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
        _edges: &[String],
        logs: Arc<LogStore>,
        generation: u64,
        reserved_metrics_port: Option<u16>,
    ) -> AppResult<Arc<Self>> {
        if token.trim().is_empty() {
            return Err(AppError::bad_request("隧道 Token 为空"));
        }
        let metrics_port = allocate_metrics_port(cfg.metrics_port, reserved_metrics_port);
        let mut effective = cfg.clone();
        effective.metrics_port = metrics_port;
        let args = build_args(&effective, &[]);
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
            edges: Vec::new(),
            protocol: cfg.protocol.clone(),
            metrics_port,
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
                "cloudflared 已启动：pid={pid}，协议={}，边缘节点由 cloudflared 自动选择",
                cfg.protocol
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
        // cloudflared 的 WRN 行常带 `error="..."` 属性，不能因为出现 error
        // 字样就升级成 ERROR；按日志级别 token 判断。
        let tokens: Vec<&str> = lower.split_whitespace().collect();
        let is_error = tokens
            .iter()
            .any(|token| matches!(*token, "err" | "error" | "ftl" | "fatal"))
            || lower.contains("level=error")
            || lower.contains("level=fatal");
        let is_warn = tokens
            .iter()
            .any(|token| matches!(*token, "wrn" | "warn" | "warning"))
            || lower.contains("retrying");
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
            metrics_port: self.metrics_port,
            args: self.args.clone(),
        }
    }

    pub fn metrics_port(&self) -> u16 {
        self.metrics_port
    }

    pub fn is_alive(&self) -> bool {
        !self.exited.load(Ordering::SeqCst)
    }
}

fn allocate_metrics_port(configured: u16, reserved: Option<u16>) -> u16 {
    if configured == 0 {
        return 0;
    }
    // 平滑切换会同时存在新旧两个 cloudflared；固定 metrics 端口会让新进程
    // 因 “address already in use” 退出。这里从配置端口开始找第一个空闲端口，
    // 并避开旧进程仍占用的端口。
    let start = configured as u32;
    for offset in 0..=50 {
        let port = start + offset;
        if port > u16::MAX as u32 {
            break;
        }
        let port = port as u16;
        if Some(port) == reserved {
            continue;
        }
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    0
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

#[cfg(test)]
mod tests {
    use super::allocate_metrics_port;

    #[test]
    fn metrics_port_zero_keeps_metrics_disabled() {
        assert_eq!(allocate_metrics_port(0, None), 0);
    }

    #[test]
    fn metrics_port_never_reuses_the_old_process_port() {
        let configured = 47222;
        let allocated = allocate_metrics_port(configured, Some(configured));
        assert_ne!(allocated, configured);
    }
}
