//! Cloudflare DNS 管理接口。

use std::sync::Arc;

use axum::extract::{Extension, Json, Path, Query, State};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::json;

use crate::cloudflare_dns::DnsService;
use crate::common::error::{AppError, AppResult};
use crate::common::utils::mask_secret;
use crate::web::middleware::auth::CurrentUser;
use crate::web::response::ok;
use crate::web::AppState;

pub async fn dns_domains(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    let statuses = state.dns.status_list().await;
    let sanitized = state.config.sanitized().await;
    let token_preview = sanitized["cloudflare"]["token_preview"]
        .as_str()
        .unwrap_or("")
        .to_string();
    Ok(ok(json!({
        "token_set": !cfg.cloudflare.api_token_enc.is_empty(),
        "token_preview": token_preview,
        "zones": cfg.cloudflare.zones,
        "domains": statuses,
        "auto_update": cfg.dns.auto_update,
        "record_count": cfg.dns.record_count,
        "ttl": cfg.dns.ttl,
    })))
}

#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub token: String,
}

pub async fn save_token(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<TokenRequest>,
) -> AppResult<impl IntoResponse> {
    if payload.token.trim().is_empty() {
        return Err(AppError::bad_request("请输入 Cloudflare API Token"));
    }
    let status = DnsService::test_token(&payload.token).await?;
    state.config.set_cf_token(&payload.token).await?;
    state.logs.info(
        "dns",
        format!(
            "{} 更新了 Cloudflare API Token（{}）",
            user.username,
            mask_secret(payload.token.trim())
        ),
    );
    Ok(ok(json!({
        "verified": status,
        "token_preview": mask_secret(payload.token.trim()),
        "message": "Token 校验通过并已加密保存",
    })))
}

pub async fn sync_zones(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let zones = state.dns.sync_zones(&user.username).await?;
    Ok(ok(json!({
        "zones": zones,
        "message": format!("已同步 {} 个域名", zones.len()),
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateRequest {
    pub domain_id: String,
    #[serde(default)]
    pub ips: Option<Vec<String>>,
    #[serde(default)]
    pub force: bool,
}

pub async fn update(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<UpdateRequest>,
) -> AppResult<impl IntoResponse> {
    let ips = match payload.ips {
        Some(ips) if !ips.is_empty() => ips,
        _ => state.speedtest.best_ips(&payload.domain_id).await?.0,
    };
    let result = state
        .dns
        .update_domain(
            &payload.domain_id,
            ips,
            &user.username,
            "manual",
            payload.force,
        )
        .await?;
    Ok(ok(result))
}

#[derive(Debug, Deserialize, Default)]
pub struct HistoryQuery {
    pub limit: Option<usize>,
}

pub async fn history(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HistoryQuery>,
) -> AppResult<impl IntoResponse> {
    let changes = state
        .dns
        .history(query.limit.unwrap_or(50).clamp(1, 200))
        .await
        .into_iter()
        .map(|change| change.sanitized())
        .collect::<Vec<_>>();
    Ok(ok(changes))
}

pub async fn rollback(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Path(id): Path<String>,
) -> AppResult<impl IntoResponse> {
    let message = state.dns.rollback(&id, &user.username).await?;
    Ok(ok(json!({"message": message})))
}

/// 按最新测速结果批量更新所有启用自动更新的域名。
pub async fn apply_all(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    let targets: Vec<_> = cfg
        .domains
        .iter()
        .filter(|d| d.enabled && d.auto_dns)
        .cloned()
        .collect();
    if targets.is_empty() {
        return Err(AppError::bad_request("没有启用自动更新的域名"));
    }
    let mut updated = 0usize;
    let mut skipped = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for domain in targets {
        let ips = match state.speedtest.best_ips(&domain.id).await {
            Ok((ips, _)) => ips,
            Err(err) => {
                errors.push(format!("{}：{err}", domain.domain));
                continue;
            }
        };
        match state
            .dns
            .update_domain(&domain.id, ips, &user.username, "manual", false)
            .await
        {
            Ok(result) if result.skipped => skipped += 1,
            Ok(_) => updated += 1,
            Err(err) => errors.push(format!("{}：{err}", domain.domain)),
        }
    }
    Ok(ok(json!({
        "updated": updated,
        "skipped": skipped,
        "errors": errors,
        "message": if skipped > 0 {
            format!("已更新 {} 个域名解析，跳过 {} 个 CNAME 托管域名", updated, skipped)
        } else {
            format!("已更新 {updated} 个域名解析")
        },
    })))
}
