//! 域名测速管理接口。

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::common::error::{AppError, AppResult};
use crate::common::utils::normalize_domain;
use crate::config::schema::DomainConfig;
use crate::web::response::ok;
use crate::web::AppState;

#[derive(Debug, Serialize)]
pub struct DomainView {
    pub id: String,
    pub domain: String,
    pub group: String,
    pub enabled: bool,
    pub auto_dns: bool,
    pub record_count: Option<usize>,
    pub source_domain_id: Option<String>,
    pub record_name: Option<String>,
    pub zone_id: Option<String>,
    pub zone_name: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_test_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_best_ip: Option<String>,
    pub node_count: usize,
    pub latest_latency_ms: Option<f64>,
    pub latest_loss_rate: Option<f64>,
    pub latest_download_mbps: Option<f64>,
    pub latest_finished_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn list_domains(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    let latest = state.speedtest.latest_all().await;
    let by_id: std::collections::HashMap<&str, &crate::speedtest::history::SpeedtestRun> = latest
        .iter()
        .map(|run| (run.domain_id.as_str(), run))
        .collect();
    let domains: Vec<DomainView> = cfg
        .domains
        .iter()
        .map(|domain| {
            let run = by_id.get(domain.id.as_str());
            DomainView {
                id: domain.id.clone(),
                domain: domain.domain.clone(),
                group: domain.group.clone(),
                enabled: domain.enabled,
                auto_dns: domain.auto_dns,
                record_count: domain.record_count,
                source_domain_id: domain.source_domain_id.clone(),
                record_name: domain.record_name.clone(),
                zone_id: domain.zone_id(&cfg),
                zone_name: cfg.zone_for_domain(&domain.domain).map(|z| z.name.clone()),
                created_at: domain.created_at,
                last_test_at: domain.last_test_at,
                last_best_ip: domain.last_best_ip.clone(),
                node_count: run.map(|r| r.node_count).unwrap_or(0),
                latest_latency_ms: run.and_then(|r| r.best.as_ref().map(|b| b.latency_avg)),
                latest_loss_rate: run.map(|r| {
                    if r.nodes.is_empty() {
                        0.0
                    } else {
                        r.nodes.iter().map(|node| node.loss_rate).sum::<f64>()
                            / r.nodes.len() as f64
                    }
                }),
                latest_download_mbps: run
                    .and_then(|r| r.best.as_ref().and_then(|b| b.download_mbps)),
                latest_finished_at: run.map(|r| r.finished_at),
            }
        })
        .collect();
    let groups: Vec<String> = cfg
        .domains
        .iter()
        .map(|d| d.group.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(ok(json!({
        "domains": domains,
        "groups": groups,
        "running": state.speedtest.is_running(),
        "progress": state.speedtest.status().await,
    })))
}

#[derive(Debug, Deserialize)]
pub struct AddDomainRequest {
    pub domain: String,
    #[serde(default)]
    pub group: String,
    #[serde(default = "default_true")]
    pub auto_dns: bool,
}

fn default_true() -> bool {
    true
}

pub async fn add_domain(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<AddDomainRequest>,
) -> AppResult<impl IntoResponse> {
    let domain_name = normalize_domain(&payload.domain)?;
    let cfg = state.config.snapshot().await;
    if cfg.domains.iter().any(|d| d.domain == domain_name) {
        return Err(AppError::conflict("该域名已存在"));
    }
    let mut domain = DomainConfig::new(&domain_name, &payload.group);
    domain.auto_dns = payload.auto_dns;
    domain.zone_id = cfg.zone_for_domain(&domain_name).map(|z| z.id.clone());
    let domain_clone = domain.clone();
    state.config.mutate(|cfg| cfg.domains.push(domain)).await?;
    state
        .logs
        .info("speedtest", format!("添加域名 {domain_name}"));
    Ok(ok(domain_clone))
}

#[derive(Debug, Deserialize)]
pub struct ImportRequest {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub group: String,
    #[serde(default = "default_true")]
    pub auto_dns: bool,
}

pub async fn import_domains(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<ImportRequest>,
) -> AppResult<impl IntoResponse> {
    if payload.text.trim().is_empty() {
        return Err(AppError::bad_request("导入内容不能为空"));
    }
    let cfg = state.config.snapshot().await;
    let mut seen: BTreeSet<String> = cfg.domains.iter().map(|d| d.domain.clone()).collect();
    let mut to_add: Vec<DomainConfig> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for raw in payload.text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, ',').map(|s| s.trim());
        let domain_raw = parts.next().unwrap_or("");
        let group = parts
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(payload.group.as_str());
        match normalize_domain(domain_raw) {
            Ok(name) => {
                if seen.contains(&name) {
                    continue;
                }
                let mut domain = DomainConfig::new(&name, group);
                domain.auto_dns = payload.auto_dns;
                domain.zone_id = cfg.zone_for_domain(&name).map(|z| z.id.clone());
                seen.insert(name);
                to_add.push(domain);
                if to_add.len() >= 200 {
                    errors.push("单次最多导入 200 个域名，其余已忽略".to_string());
                    break;
                }
            }
            Err(err) => errors.push(err.to_string()),
        }
    }
    let added = to_add.len();
    if added > 0 {
        state
            .config
            .mutate(|cfg| cfg.domains.extend(to_add))
            .await?;
    }
    state.logs.info(
        "speedtest",
        format!("批量导入域名：新增 {added} 个，失败 {} 个", errors.len()),
    );
    Ok(ok(json!({
        "added": added,
        "skipped": errors.len(),
        "errors": errors,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateDomainRequest {
    pub group: Option<String>,
    pub enabled: Option<bool>,
    pub auto_dns: Option<bool>,
    pub record_count: Option<usize>,
    pub source_domain_id: Option<String>,
    pub record_name: Option<String>,
}

pub async fn update_domain(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateDomainRequest>,
) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    if let Some(source) = payload.source_domain_id.as_deref() {
        let source = source.trim();
        if !source.is_empty() {
            if source == id {
                return Err(AppError::bad_request("关联测速源不能选择域名自身"));
            }
            if !cfg.domains.iter().any(|d| d.id == source) {
                return Err(AppError::bad_request("关联测速源域名不存在"));
            }
        }
    }
    let found = state
        .config
        .mutate(|cfg| {
            let domain = cfg.domains.iter_mut().find(|d| d.id == id);
            if let Some(domain) = domain {
                if let Some(group) = &payload.group {
                    if !group.trim().is_empty() {
                        domain.group = group.trim().to_string();
                    }
                }
                if let Some(enabled) = payload.enabled {
                    domain.enabled = enabled;
                }
                if let Some(auto_dns) = payload.auto_dns {
                    domain.auto_dns = auto_dns;
                }
                if let Some(record_count) = payload.record_count {
                    domain.record_count = if record_count == 0 {
                        None
                    } else {
                        Some(record_count.clamp(1, 10))
                    };
                }
                if let Some(source) = &payload.source_domain_id {
                    let source = source.trim();
                    domain.source_domain_id = if source.is_empty() {
                        None
                    } else {
                        Some(source.to_string())
                    };
                }
                if let Some(record_name) = &payload.record_name {
                    domain.record_name = if record_name.trim().is_empty() {
                        None
                    } else {
                        Some(record_name.trim().to_string())
                    };
                }
                true
            } else {
                false
            }
        })
        .await?;
    if !found {
        return Err(AppError::not_found("域名不存在"));
    }
    Ok(ok(json!({"message": "已更新"})))
}

#[derive(Debug, Deserialize, Default)]
pub struct ToggleRequest {
    pub enabled: Option<bool>,
}

pub async fn toggle_domain(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(payload): Json<ToggleRequest>,
) -> AppResult<impl IntoResponse> {
    let result = state
        .config
        .mutate(|cfg| {
            if let Some(domain) = cfg.domains.iter_mut().find(|d| d.id == id) {
                domain.enabled = payload.enabled.unwrap_or(!domain.enabled);
                Some((domain.domain.clone(), domain.enabled))
            } else {
                None
            }
        })
        .await?;
    let (name, enabled) = result.ok_or_else(|| AppError::not_found("域名不存在"))?;
    state.logs.info(
        "speedtest",
        format!("域名 {name} 已{}", if enabled { "启用" } else { "停用" }),
    );
    Ok(ok(json!({"enabled": enabled})))
}

pub async fn delete_domain(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<impl IntoResponse> {
    let removed = state
        .config
        .mutate(|cfg| {
            let before = cfg.domains.len();
            cfg.domains.retain(|d| d.id != id);
            cfg.domains.len() != before
        })
        .await?;
    if !removed {
        return Err(AppError::not_found("域名不存在"));
    }
    state.speedtest.forget_domain(&id).await;
    state.logs.info("speedtest", format!("删除域名 {id}"));
    Ok(ok(json!({"message": "已删除"})))
}

#[derive(Debug, Deserialize, Default)]
pub struct RunRequest {
    pub domain_id: Option<String>,
    pub group: Option<String>,
}

pub async fn run_speedtest(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<RunRequest>,
) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    let domains: Vec<DomainConfig> = if let Some(id) = payload.domain_id.as_deref() {
        cfg.domains
            .iter()
            .filter(|d| d.id == id && d.enabled)
            .cloned()
            .collect()
    } else if let Some(group) = payload.group.as_deref() {
        cfg.domains
            .iter()
            .filter(|d| d.enabled && d.group == group)
            .cloned()
            .collect()
    } else {
        cfg.domains.iter().filter(|d| d.enabled).cloned().collect()
    };
    if domains.is_empty() {
        return Err(AppError::bad_request("没有可测速的启用域名"));
    }
    if state.speedtest.is_running() {
        return Err(AppError::conflict("已有测速任务正在执行，请稍候"));
    }
    let names: Vec<String> = domains.iter().map(|d| d.domain.clone()).collect();
    let count = domains.len();
    let state_clone = state.clone();
    tokio::spawn(async move {
        crate::scheduler::run_cycle(state_clone, domains, "manual").await;
    });
    Ok(ok(json!({
        "started": true,
        "count": count,
        "domains": names,
    })))
}

pub async fn status(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    ok(state.speedtest.status().await)
}

#[derive(Debug, Deserialize, Default)]
pub struct RouteTraceRequest {
    pub domain_id: Option<String>,
    pub domain: Option<String>,
}

/// 域名路由跳点测试：追踪到目标域名的网络路径，不执行下载测速。
pub async fn route_trace(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<RouteTraceRequest>,
) -> AppResult<impl IntoResponse> {
    let domain = if let Some(id) = payload.domain_id.as_deref() {
        let cfg = state.config.snapshot().await;
        cfg.domains
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.domain.clone())
            .ok_or_else(|| AppError::not_found("域名不存在"))?
    } else {
        normalize_domain(payload.domain.as_deref().unwrap_or_default())?
    };
    if domain.is_empty() {
        return Err(AppError::bad_request("请选择或填写要测试的域名"));
    }
    Ok(ok(crate::speedtest::route::trace_domain(&domain).await?))
}

#[derive(Debug, Deserialize, Default)]
pub struct LatestQuery {
    pub domain_id: Option<String>,
}

pub async fn latest_result(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LatestQuery>,
) -> AppResult<impl IntoResponse> {
    let run = state.speedtest.latest(query.domain_id.as_deref()).await;
    Ok(ok(run))
}

#[derive(Debug, Deserialize, Default)]
pub struct HistoryQuery {
    pub domain_id: Option<String>,
    pub limit: Option<usize>,
}

pub async fn history_list(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HistoryQuery>,
) -> AppResult<impl IntoResponse> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let runs = state
        .speedtest
        .history(query.domain_id.as_deref(), limit)
        .await;
    Ok(ok(runs))
}

pub async fn history_detail(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<impl IntoResponse> {
    let run = state.speedtest.load_history(&id).await?;
    Ok(ok(run))
}

pub async fn history_export(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let (filename, csv) = state.speedtest.export_history_csv(&id).await?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    let disposition = format!(
        "attachment; filename=\"{}\"",
        filename.replace(['"', '\\'], "_")
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition)
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    let body = format!("\u{feff}{csv}");
    Ok((headers, body).into_response())
}
