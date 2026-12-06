//! 内置 Cloudflare Tunnel 管控模块。

pub mod binary;
pub mod config;
pub mod health;
pub mod process;
pub mod switch;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, RwLock};

use crate::common::error::{AppError, AppResult};
use crate::common::log::{LogEntry, LogStore};
use crate::common::utils::{atomic_write, short_id};
use crate::config::ConfigManager;
use crate::speedtest::history::NodeResult;

use process::{ProcessStatus, TunnelProcess};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelOp {
    pub id: String,
    pub time: DateTime<Utc>,
    pub action: String,
    pub detail: String,
    pub result: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TunnelStatus {
    pub enabled: bool,
    pub running: bool,
    pub healthy: bool,
    pub desired_running: bool,
    pub token_set: bool,
    pub process_id: Option<String>,
    pub pid: Option<u32>,
    pub started_at: Option<DateTime<Utc>>,
    pub uptime_secs: u64,
    pub edges: Vec<String>,
    pub connected_edges: Vec<String>,
    pub connections: usize,
    pub protocol: String,
    pub configured_connections: u32,
    pub configured_edges: usize,
    pub requests_total: Option<u64>,
    pub restarts: u32,
    pub last_error: Option<String>,
    pub binary_path: Option<String>,
    pub binary_version: Option<String>,
    pub auto_optimize: bool,
}

struct Runtime {
    process: Option<Arc<TunnelProcess>>,
}

pub struct TunnelManager {
    config: ConfigManager,
    logs: Arc<LogStore>,
    runtime: RwLock<Runtime>,
    binary_path: RwLock<Option<PathBuf>>,
    binary_version: RwLock<Option<String>>,
    desired_running: AtomicBool,
    restarts: AtomicU32,
    consecutive_failures: AtomicU32,
    last_error: RwLock<Option<String>>,
    last_edges: RwLock<Vec<String>>,
    switch_lock: AsyncMutex<()>,
    ops: RwLock<VecDeque<TunnelOp>>,
    ops_path: PathBuf,
    generation: AtomicU64,
    last_attempt: Mutex<Instant>,
}

impl TunnelManager {
    pub async fn new(config: ConfigManager, logs: Arc<LogStore>) -> Arc<Self> {
        let ops_path = config.data_dir().join("tunnel_ops.json");
        let mut ops: VecDeque<TunnelOp> = if ops_path.exists() {
            tokio::fs::read_to_string(&ops_path)
                .await
                .ok()
                .and_then(|text| serde_json::from_str::<Vec<TunnelOp>>(&text).ok())
                .map(|items| items.into())
                .unwrap_or_default()
        } else {
            VecDeque::new()
        };
        ops.truncate(200);
        let data_dir = config.data_dir().to_path_buf();
        let local_binary = binary::local_path(&data_dir);
        let (binary_path, binary_version) = if local_binary.is_file() {
            let version = tokio::fs::read_to_string(data_dir.join("bin").join("version.txt"))
                .await
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            (Some(local_binary), version)
        } else {
            (None, None)
        };
        Arc::new(Self {
            config,
            logs,
            runtime: RwLock::new(Runtime { process: None }),
            binary_path: RwLock::new(binary_path),
            binary_version: RwLock::new(binary_version),
            desired_running: AtomicBool::new(false),
            restarts: AtomicU32::new(0),
            consecutive_failures: AtomicU32::new(0),
            last_error: RwLock::new(None),
            last_edges: RwLock::new(Vec::new()),
            switch_lock: AsyncMutex::new(()),
            ops: RwLock::new(ops),
            ops_path,
            generation: AtomicU64::new(0),
            last_attempt: Mutex::new(Instant::now() - Duration::from_secs(120)),
        })
    }

    async fn ensure_binary(&self, force: bool) -> AppResult<PathBuf> {
        let path = binary::ensure_binary(&self.config, &self.logs, force).await?;
        {
            let mut cache = self.binary_path.write().await;
            *cache = Some(path.clone());
        }
        if let Some(version) = binary::detect_version(&path).await {
            *self.binary_version.write().await = Some(version);
        }
        Ok(path)
    }

    pub async fn binary_info(&self) -> AppResult<(String, Option<String>)> {
        let path = self.ensure_binary(false).await?;
        let version = self.binary_version.read().await.clone();
        Ok((path.display().to_string(), version))
    }

    /// 下载/更新 cloudflared，返回路径与版本。
    pub async fn install_binary(&self, force: bool) -> AppResult<(String, Option<String>)> {
        if force {
            let process = self.runtime.read().await.process.clone();
            if let Some(process) = process {
                if process.is_alive() {
                    return Err(AppError::bad_request(
                        "隧道正在运行，请先停止隧道后再更新 cloudflared",
                    ));
                }
            }
        }
        let path = self.ensure_binary(force).await?;
        if force {
            *self.binary_version.write().await = binary::detect_version(&path).await;
        }
        let version = self.binary_version.read().await.clone();
        self.push_op(
            if force {
                "更新 cloudflared"
            } else {
                "安装 cloudflared"
            },
            format!(
                "{}（{}）",
                path.display(),
                version.clone().unwrap_or_else(|| "未知版本".into())
            ),
            "success",
        )
        .await;
        Ok((path.display().to_string(), version))
    }

    async fn start_internal(&self, edges: Option<Vec<String>>) -> AppResult<Arc<TunnelProcess>> {
        let cfg = self.config.snapshot().await;
        if !cfg.tunnel.enabled {
            return Err(AppError::bad_request("隧道模块已停用，请先在设置中开启"));
        }
        let token = self.config.tunnel_token().await?;
        let binary = self.ensure_binary(false).await?;
        let edges = match edges {
            Some(edges) => edges,
            None => self.last_edges.read().await.clone(),
        };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let process = TunnelProcess::spawn(
            &binary,
            &cfg.tunnel,
            &token,
            &edges,
            self.logs.clone(),
            generation,
        )
        .await?;
        {
            let mut runtime = self.runtime.write().await;
            runtime.process = Some(process.clone());
        }
        *self.last_edges.write().await = edges.clone();
        *self.last_error.write().await = None;
        self.desired_running.store(true, Ordering::SeqCst);
        self.logs.info(
            "tunnel",
            format!(
                "隧道进程已启动（{}），边节点：{}",
                process.id,
                if edges.is_empty() {
                    "自动选择".to_string()
                } else {
                    edges.join(", ")
                }
            ),
        );
        Ok(process)
    }

    pub async fn start(&self) -> AppResult<TunnelStatus> {
        self.desired_running.store(true, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        {
            let runtime = self.runtime.read().await;
            if let Some(process) = &runtime.process {
                if process.is_alive() {
                    drop(runtime);
                    drop(guard);
                    return Ok(self.status().await);
                }
            }
        }
        let result = self.start_internal(None).await;
        drop(guard);
        match result {
            Ok(_) => {
                self.push_op("启动隧道", "手动启动 cloudflared", "success")
                    .await;
                self.consecutive_failures.store(0, Ordering::SeqCst);
                Ok(self.status().await)
            }
            Err(err) => {
                self.desired_running.store(false, Ordering::SeqCst);
                *self.last_error.write().await = Some(err.to_string());
                self.push_op("启动隧道", err.to_string(), "failed").await;
                Err(err)
            }
        }
    }

    pub async fn stop(&self) -> TunnelStatus {
        self.desired_running.store(false, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        let old = {
            let mut runtime = self.runtime.write().await;
            runtime.process.take()
        };
        if let Some(process) = old {
            process.stop().await;
            self.logs.info("tunnel", "隧道进程已停止");
        }
        *self.last_error.write().await = None;
        drop(guard);
        self.push_op("停止隧道", "手动停止 cloudflared", "success")
            .await;
        self.status().await
    }

    pub async fn restart(&self) -> AppResult<TunnelStatus> {
        self.desired_running.store(true, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        let old = {
            let mut runtime = self.runtime.write().await;
            runtime.process.take()
        };
        if let Some(process) = old {
            process.stop().await;
        }
        let result = self.start_internal(None).await;
        drop(guard);
        match result {
            Ok(_) => {
                self.restarts.fetch_add(1, Ordering::SeqCst);
                self.push_op("重启隧道", "手动重启 cloudflared", "success")
                    .await;
                Ok(self.status().await)
            }
            Err(err) => {
                *self.last_error.write().await = Some(err.to_string());
                self.push_op("重启隧道", err.to_string(), "failed").await;
                Err(err)
            }
        }
    }

    /// 按给定最优节点热切换隧道边缘。
    pub async fn switch_edges(&self, edges: Vec<String>, action: &str) -> AppResult<TunnelStatus> {
        if edges.is_empty() {
            return Err(AppError::bad_request("没有可用的最优节点，请先测速"));
        }
        let guard = self.switch_lock.lock().await;
        let cfg = self.config.snapshot().await;
        if !cfg.tunnel.enabled {
            return Err(AppError::bad_request("隧道模块已停用"));
        }
        let token = self.config.tunnel_token().await?;
        let binary = self.ensure_binary(false).await?;
        let old = {
            let runtime = self.runtime.read().await;
            runtime.process.clone().filter(|process| process.is_alive())
        };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let detail = format!("目标边节点：{}", edges.join(", "));
        match switch::hot_switch(
            &binary,
            &cfg.tunnel,
            &token,
            &edges,
            self.logs.clone(),
            old,
            generation,
        )
        .await
        {
            Ok(process) => {
                {
                    let mut runtime = self.runtime.write().await;
                    runtime.process = Some(process.clone());
                }
                *self.last_edges.write().await = edges;
                *self.last_error.write().await = None;
                self.desired_running.store(true, Ordering::SeqCst);
                self.consecutive_failures.store(0, Ordering::SeqCst);
                self.logs.info(
                    "tunnel",
                    format!("{action}完成，当前进程 {}，{detail}", process.id),
                );
                drop(guard);
                self.push_op(action, detail, "success").await;
                Ok(self.status().await)
            }
            Err(err) => {
                *self.last_error.write().await = Some(err.to_string());
                self.logs.error("tunnel", format!("{action}失败：{err}"));
                drop(guard);
                self.push_op(action, format!("{detail}；{err}"), "failed")
                    .await;
                Err(err)
            }
        }
    }

    pub async fn optimize_with_nodes(
        &self,
        nodes: &[NodeResult],
        action: &str,
    ) -> AppResult<TunnelStatus> {
        let cfg = self.config.snapshot().await;
        let edges = config::edge_list(&cfg.tunnel, nodes);
        self.switch_edges(edges, action).await
    }

    pub async fn status(&self) -> TunnelStatus {
        let cfg = self.config.snapshot().await;
        let process = self.runtime.read().await.process.clone();
        let process_status: Option<ProcessStatus> = process.as_ref().map(|p| p.status());
        let running = process_status.as_ref().map(|s| !s.exited).unwrap_or(false);
        let requests_total = if running {
            health::fetch_metrics_total(cfg.tunnel.metrics_port).await
        } else {
            None
        };
        let binary_path = self.binary_path.read().await.clone();
        let binary_version = self.binary_version.read().await.clone();
        TunnelStatus {
            enabled: cfg.tunnel.enabled,
            running,
            healthy: process_status.as_ref().map(|s| s.healthy).unwrap_or(false),
            desired_running: self.desired_running.load(Ordering::SeqCst),
            token_set: !cfg.tunnel.token_enc.is_empty(),
            process_id: process_status.as_ref().map(|s| s.id.clone()),
            pid: process_status.as_ref().map(|s| s.pid),
            started_at: process_status.as_ref().map(|s| s.started_at),
            uptime_secs: process_status.as_ref().map(|s| s.uptime_secs).unwrap_or(0),
            edges: process_status
                .as_ref()
                .map(|s| s.edges.clone())
                .unwrap_or_default(),
            connected_edges: process_status
                .as_ref()
                .map(|s| s.edge_locations.clone())
                .unwrap_or_default(),
            connections: process_status.as_ref().map(|s| s.connections).unwrap_or(0),
            protocol: cfg.tunnel.protocol.clone(),
            configured_connections: cfg.tunnel.connections,
            configured_edges: cfg.tunnel.edge_count,
            requests_total,
            restarts: self.restarts.load(Ordering::SeqCst),
            last_error: self.last_error.read().await.clone(),
            binary_path: binary_path.map(|p| p.display().to_string()),
            binary_version,
            auto_optimize: cfg.tunnel.auto_optimize,
        }
    }

    pub async fn logs(&self, limit: usize) -> Vec<LogEntry> {
        self.logs.tail("tunnel", limit.clamp(1, 500))
    }

    pub async fn ops(&self, limit: usize) -> Vec<TunnelOp> {
        self.ops
            .read()
            .await
            .iter()
            .take(limit.clamp(1, 200))
            .cloned()
            .collect()
    }

    async fn push_op(&self, action: &str, detail: impl Into<String>, result: &str) {
        let detail = detail.into();
        let op = TunnelOp {
            id: short_id(),
            time: Utc::now(),
            action: action.to_string(),
            detail,
            result: result.to_string(),
        };
        {
            let mut ops = self.ops.write().await;
            ops.push_front(op);
            while ops.len() > 200 {
                ops.pop_back();
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&ops.iter().collect::<Vec<_>>()) {
                let _ = atomic_write(&self.ops_path, &bytes).await;
            }
        }
    }

    /// 自动启动（受 tunnel.auto_start 控制），供 main 启动阶段调用。
    pub async fn auto_start_if_configured(&self) -> AppResult<()> {
        let cfg = self.config.snapshot().await;
        if !cfg.tunnel.enabled || !cfg.tunnel.auto_start || cfg.tunnel.token_enc.trim().is_empty() {
            return Ok(());
        }
        self.desired_running.store(true, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        {
            let runtime = self.runtime.read().await;
            if let Some(process) = &runtime.process {
                if process.is_alive() {
                    return Ok(());
                }
            }
        }
        let result = self.start_internal(None).await;
        drop(guard);
        match result {
            Ok(_) => {
                self.push_op("自动启动", "开机自动启动隧道", "success")
                    .await;
                Ok(())
            }
            Err(err) => {
                *self.last_error.write().await = Some(err.to_string());
                self.logs
                    .error("tunnel", format!("自动启动隧道失败：{err}"));
                Err(err)
            }
        }
    }

    /// 进程异常退出自动重启。
    pub async fn supervisor_loop(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let cfg = self.config.snapshot().await;
            if !cfg.tunnel.enabled || !self.desired_running.load(Ordering::SeqCst) {
                continue;
            }
            let alive = {
                let runtime = self.runtime.read().await;
                runtime
                    .process
                    .as_ref()
                    .map(|p| p.is_alive())
                    .unwrap_or(false)
            };
            if alive {
                continue;
            }
            let failures = self.consecutive_failures.load(Ordering::SeqCst);
            let delay = Duration::from_secs((5u64 * 2u64.saturating_pow(failures.min(5))).min(300));
            let elapsed = self
                .last_attempt
                .lock()
                .map(|instant| instant.elapsed())
                .unwrap_or(Duration::from_secs(600));
            if elapsed < delay {
                continue;
            }
            if let Ok(mut instant) = self.last_attempt.lock() {
                *instant = Instant::now();
            }
            self.logs.warn(
                "tunnel",
                format!("检测到隧道进程不在运行，正在自动重启（连续失败 {failures} 次）"),
            );
            let guard = self.switch_lock.lock().await;
            if !cfg.tunnel.enabled || !self.desired_running.load(Ordering::SeqCst) {
                drop(guard);
                continue;
            }
            let result = self.start_internal(None).await;
            drop(guard);
            match result {
                Ok(_) => {
                    self.restarts.fetch_add(1, Ordering::SeqCst);
                    self.consecutive_failures.store(0, Ordering::SeqCst);
                    self.push_op("自动重启", "进程异常退出后自动拉起", "success")
                        .await;
                }
                Err(err) => {
                    self.consecutive_failures.fetch_add(1, Ordering::SeqCst);
                    *self.last_error.write().await = Some(err.to_string());
                    self.logs
                        .error("tunnel", format!("自动重启隧道失败：{err}"));
                    self.push_op("自动重启", err.to_string(), "failed").await;
                }
            }
        }
    }
}
