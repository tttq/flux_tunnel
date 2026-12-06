//! 测速历史存储与管理（每个域名保留最近 20 次）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::common::error::{AppError, AppResult};
use crate::common::utils::{atomic_write, escape_csv, sanitize_filename};

pub const MAX_HISTORY_PER_DOMAIN: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeResult {
    pub rank: usize,
    pub ip: String,
    /// Cloudflare 三字码，如 HKG。
    pub region: String,
    /// 中文地区展示，如「香港 · HKG」。
    pub location: String,
    pub latency_avg: f64,
    pub latency_min: f64,
    pub latency_max: f64,
    /// 丢包率，0.0 ~ 1.0。
    pub loss_rate: f64,
    pub download_mbps: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedtestRun {
    pub id: String,
    pub domain_id: String,
    pub domain: String,
    pub group: String,
    pub trigger: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub node_count: usize,
    pub top_n: usize,
    pub download_enabled: bool,
    pub avg_latency_ms: f64,
    pub avg_download_mbps: f64,
    pub best: Option<NodeResult>,
    pub nodes: Vec<NodeResult>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunSummary {
    pub id: String,
    pub domain_id: String,
    pub domain: String,
    pub group: String,
    pub trigger: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub node_count: usize,
    pub avg_latency_ms: f64,
    pub avg_download_mbps: f64,
    pub best_ip: Option<String>,
    pub best_latency_ms: Option<f64>,
    pub best_download_mbps: Option<f64>,
}

impl From<&SpeedtestRun> for RunSummary {
    fn from(run: &SpeedtestRun) -> Self {
        Self {
            id: run.id.clone(),
            domain_id: run.domain_id.clone(),
            domain: run.domain.clone(),
            group: run.group.clone(),
            trigger: run.trigger.clone(),
            started_at: run.started_at,
            finished_at: run.finished_at,
            node_count: run.node_count,
            avg_latency_ms: run.avg_latency_ms,
            avg_download_mbps: run.avg_download_mbps,
            best_ip: run.best.as_ref().map(|b| b.ip.clone()),
            best_latency_ms: run.best.as_ref().map(|b| b.latency_avg),
            best_download_mbps: run.best.as_ref().and_then(|b| b.download_mbps),
        }
    }
}

pub fn history_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("history").join("speedtest")
}

fn run_path(dir: &Path, id: &str) -> AppResult<PathBuf> {
    let safe = sanitize_filename(id);
    if safe != id || id.is_empty() {
        return Err(AppError::bad_request("非法的历史记录 ID"));
    }
    Ok(dir.join(format!("{id}.json")))
}

pub async fn save_run(dir: &Path, run: &SpeedtestRun) -> AppResult<()> {
    tokio::fs::create_dir_all(dir).await?;
    let bytes = serde_json::to_vec_pretty(run)?;
    atomic_write(&run_path(dir, &run.id)?, &bytes).await?;
    cleanup_domain(dir, &run.domain_id).await?;
    Ok(())
}

async fn cleanup_domain(dir: &Path, domain_id: &str) -> AppResult<()> {
    let mut runs = scan_all(dir).await;
    runs.retain(|r| r.domain_id == domain_id);
    runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    for run in runs.into_iter().skip(MAX_HISTORY_PER_DOMAIN) {
        if let Ok(path) = run_path(dir, &run.id) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    Ok(())
}

pub async fn load_run(dir: &Path, id: &str) -> AppResult<SpeedtestRun> {
    let path = run_path(dir, id)?;
    let text = tokio::fs::read_to_string(&path)
        .await
        .map_err(|_| AppError::not_found("测速历史不存在"))?;
    Ok(serde_json::from_str(&text)?)
}

pub async fn list_runs(dir: &Path, filter: Option<&str>, limit: usize) -> Vec<RunSummary> {
    let mut runs = scan_all(dir).await;
    if let Some(filter) = filter.map(|f| f.trim()).filter(|f| !f.is_empty()) {
        runs.retain(|r| r.domain_id == filter || r.domain.eq_ignore_ascii_case(filter));
    }
    runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    runs.iter()
        .take(limit.max(1))
        .map(RunSummary::from)
        .collect()
}

async fn scan_all(dir: &Path) -> Vec<SpeedtestRun> {
    let mut out = Vec::new();
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(_) => return out,
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(text) = tokio::fs::read_to_string(&path).await {
            if let Ok(run) = serde_json::from_str::<SpeedtestRun>(&text) {
                out.push(run);
            }
        }
    }
    out
}

/// 启动时加载每个域名最近一次测速结果。
pub async fn load_latest_map(dir: &Path) -> HashMap<String, SpeedtestRun> {
    let mut map: HashMap<String, SpeedtestRun> = HashMap::new();
    for run in scan_all(dir).await {
        map.entry(run.domain_id.clone())
            .and_modify(|existing| {
                if run.started_at > existing.started_at {
                    *existing = run.clone();
                }
            })
            .or_insert(run);
    }
    map
}

/// 导出单个测速结果为 CSV。
pub fn export_csv(run: &SpeedtestRun) -> String {
    let mut lines = Vec::new();
    lines.push(
        "域名,测速时间,排名,IP,地区,平均延迟(ms),最小延迟(ms),最大延迟(ms),丢包率(%),下载速度(Mbps)"
            .to_string(),
    );
    for node in &run.nodes {
        lines.push(format!(
            "{},{},{},{},{},{},{},{},{},{}",
            escape_csv(&run.domain),
            run.started_at.format("%Y-%m-%d %H:%M:%S"),
            node.rank,
            node.ip,
            escape_csv(&node.location),
            node.latency_avg,
            node.latency_min,
            node.latency_max,
            (node.loss_rate * 10000.0).round() / 100.0,
            node.download_mbps
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default(),
        ));
    }
    lines.join("\n")
}
