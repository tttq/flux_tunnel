//! 平滑切换：先启动新进程并确认连接成功，再停止旧进程；失败自动回滚。

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::config::schema::TunnelConfig;

use super::process::TunnelProcess;

pub async fn wait_until_healthy(process: &Arc<TunnelProcess>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if process.healthy.load(Ordering::SeqCst) {
            return true;
        }
        if process.exited.load(Ordering::SeqCst) {
            return false;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// 热切换：新进程注册成功后才销毁旧进程，任何失败都保留旧进程。
pub async fn hot_switch(
    binary: &Path,
    cfg: &TunnelConfig,
    token: &str,
    edges: &[String],
    logs: Arc<LogStore>,
    old: Option<Arc<TunnelProcess>>,
    generation: u64,
) -> AppResult<Arc<TunnelProcess>> {
    let reserved_metrics = old.as_ref().map(|process| process.metrics_port());
    let candidate = TunnelProcess::spawn(
        binary,
        cfg,
        token,
        edges,
        logs.clone(),
        generation,
        reserved_metrics,
    )
    .await?;
    let timeout = Duration::from_secs(cfg.switch_timeout_secs.clamp(5, 120));
    if wait_until_healthy(&candidate, timeout).await {
        if let Some(old) = old {
            old.stop().await;
        }
        logs.info(
            "tunnel",
            format!(
                "平滑切换成功：{}，当前边缘节点 {}",
                candidate.id,
                if edges.is_empty() {
                    "自动".to_string()
                } else {
                    edges.join(", ")
                }
            ),
        );
        Ok(candidate)
    } else {
        let reason = candidate
            .status()
            .exit_reason
            .unwrap_or_else(|| format!("等待 {} 秒未连接到边缘", timeout.as_secs()));
        candidate.stop().await;
        Err(AppError::upstream(format!(
            "新隧道未能建立连接（{reason}），已保留原隧道进程"
        )))
    }
}
