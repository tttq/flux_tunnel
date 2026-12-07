//! 仪表盘数据接口。

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::State;
use axum::response::IntoResponse;
use chrono::{Duration, Local, Utc};
use serde_json::json;

use crate::common::error::AppResult;
use crate::web::response::ok;
use crate::web::AppState;

pub async fn overview(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    let enabled_ids: HashSet<&str> = cfg
        .domains
        .iter()
        .filter(|domain| domain.enabled)
        .map(|domain| domain.id.as_str())
        .collect();
    let history = state.speedtest.history(None, 300).await;
    let latest_summary = history
        .iter()
        .filter(|run| enabled_ids.contains(run.domain_id.as_str()))
        .max_by_key(|run| run.finished_at);
    let latest = match latest_summary {
        Some(summary) => state.speedtest.load_history(&summary.id).await.ok(),
        None => None,
    };
    let uptime = (Utc::now() - state.started_at).num_seconds().max(0);
    let tunnel = state.tunnel.status().await;
    let progress = state.speedtest.status().await;
    let dns_history = state.dns.history(1).await;
    let cached_status = state.dns.cached_status().await;
    let schedule = state.schedule.lock().map(|s| s.clone()).unwrap_or_default();

    let today = Local::now().date_naive();
    let mut trend = Vec::new();
    for offset in (0..7).rev() {
        let day = today - Duration::days(offset);
        let day_runs: Vec<_> = history
            .iter()
            .filter(|run| enabled_ids.contains(run.domain_id.as_str()))
            .filter(|run| run.finished_at.with_timezone(&Local).date_naive() == day)
            .collect();
        let latency = day_runs
            .iter()
            .filter_map(|run| run.best_latency_ms)
            .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let speeds: Vec<f64> = day_runs
            .iter()
            .filter_map(|run| run.best_download_mbps)
            .collect();
        let download = if speeds.is_empty() {
            None
        } else {
            Some((speeds.iter().sum::<f64>() / speeds.len() as f64 * 100.0).round() / 100.0)
        };
        trend.push(json!({
            "date": day.format("%m-%d").to_string(),
            "latency": latency.map(|v| (v * 100.0).round() / 100.0),
            "download": download,
            "runs": day_runs.len(),
        }));
    }

    let dns_ok = cached_status.iter().filter(|s| s.status == "ok").count();
    let latest_dns = dns_history.first();
    let dns_state = if cfg.cloudflare.api_token_enc.is_empty() {
        "unconfigured"
    } else if latest_dns.map(|c| c.status == "failed").unwrap_or(false) {
        "error"
    } else if dns_ok > 0 || latest_dns.map(|c| c.status == "success").unwrap_or(false) {
        "ok"
    } else {
        "pending"
    };

    let top_nodes: Vec<_> = latest
        .as_ref()
        .map(|run| run.nodes.iter().take(5).cloned().collect())
        .unwrap_or_default();

    let recent_logs: Vec<_> = state
        .logs
        .tail("system", 30)
        .into_iter()
        .filter(|entry| entry.level != "debug")
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let enabled_domains = cfg.domains.iter().filter(|d| d.enabled).count();
    let auto_domains = cfg
        .domains
        .iter()
        .filter(|d| d.enabled && d.auto_dns)
        .count();

    Ok(ok(json!({
        "version": cfg.version,
        "uptime_secs": uptime,
        "speedtest_running": progress.running,
        "progress": progress,
        "best_node": latest.as_ref().and_then(|r| r.best.clone()),
        "top_nodes": top_nodes,
        "latest_run": latest.as_ref().map(|run| json!({
            "id": run.id,
            "domain": run.domain,
            "finished_at": run.finished_at,
            "node_count": run.node_count,
            "avg_latency_ms": run.avg_latency_ms,
            "avg_download_mbps": run.avg_download_mbps,
            "warning": run.warning,
        })),
        "tunnel": tunnel,
        "saas": state.saas.quick_summary().await,
        "dns": {
            "token_set": !cfg.cloudflare.api_token_enc.is_empty(),
            "zone_count": cfg.cloudflare.zones.len(),
            "domain_count": cfg.domains.len(),
            "auto_count": auto_domains,
            "verified_count": dns_ok,
            "status": dns_state,
            "last_change": latest_dns.map(|c| json!({
                "domain": c.domain,
                "status": c.status,
                "message": c.message,
                "created_at": c.created_at,
            })),
        },
        "schedule": schedule,
        "domains": {
            "total": cfg.domains.len(),
            "enabled": enabled_domains,
        },
        "trend": trend,
        "recent_logs": recent_logs,
    })))
}
