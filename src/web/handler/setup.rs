//! 首次登录初始化引导接口。
//!
//! 只在 `auth.onboarding_completed == false` 时开放。管理员先使用首次启动
//! 打印的初始密码登录，再通过本接口一次性设置正式账号密码与 Cloudflare
//! 凭证；完成前其他业务 API 会被鉴权中间件拦截。

use std::sync::Arc;

use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use crate::cloudflare_dns::client::CfClient;
use crate::cloudflare_dns::DnsService;
use crate::common::error::{AppError, AppResult};
use crate::config::schema::ZoneConfig;
use crate::tunnel::token::parse_tunnel_token;
use crate::web::middleware::auth::CurrentUser;
use crate::web::response::ok;
use crate::web::AppState;

#[derive(Debug, Deserialize)]
pub struct CompleteSetupRequest {
    pub username: String,
    pub password: String,
    pub confirm_password: String,
    pub tunnel_token: String,
    pub cloudflare_token: String,
    #[serde(default)]
    pub account_id: String,
}

pub async fn status(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    Ok(ok(json!({
        "completed": cfg.auth.onboarding_completed,
        "username": cfg.auth.username,
        "session_username": user.username,
        "tunnel_token_set": !cfg.tunnel.token_enc.trim().is_empty(),
        "cloudflare_token_set": !cfg.cloudflare.api_token_enc.trim().is_empty(),
        "account_id": cfg.cloudflare.account_id,
        "zones": cfg.cloudflare.zones.len(),
    })))
}

pub async fn complete(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    axum::Json(payload): axum::Json<CompleteSetupRequest>,
) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    if cfg.auth.onboarding_completed {
        return Err(AppError::bad_request("初始化已完成，不能重复提交"));
    }

    let username = payload.username.trim();
    if username.is_empty() || username.chars().count() > 64 {
        return Err(AppError::bad_request("管理员用户名需为 1-64 个字符"));
    }
    if payload.password != payload.confirm_password {
        return Err(AppError::bad_request("两次输入的密码不一致"));
    }

    let claims = parse_tunnel_token(&payload.tunnel_token)?;
    let token_account = claims.a.trim();
    let provided_account = payload.account_id.trim();
    if !provided_account.is_empty() && provided_account != token_account {
        return Err(AppError::bad_request(format!(
            "Account ID 与 Tunnel Token 不一致：Tunnel Token 属于账号 {token_account}"
        )));
    }

    // 1) 校验 API Token 处于 active 状态。
    DnsService::test_token(&payload.cloudflare_token).await?;
    // 2) 校验 Zone:Read 权限，并提前拉取 Zone 列表，避免初始化后再失败。
    let client = CfClient::new(payload.cloudflare_token.trim().to_string());
    let cf_zones = client.list_all_zones().await?;
    // 3) 校验 Account → Cloudflare Tunnel:Read；隧道列表为空也视为通过。
    let tunnels = client.list_tunnels(token_account).await?;
    let now = Utc::now();
    let zones: Vec<ZoneConfig> = cf_zones
        .into_iter()
        .map(|zone| ZoneConfig {
            id: zone.id,
            name: zone.name,
            status: if zone.status.trim().is_empty() {
                "active".to_string()
            } else {
                zone.status
            },
            enabled: true,
            synced_at: Some(now),
        })
        .collect();
    let zone_count = zones.len();

    // 4) 一次性写入账号、密码、Tunnel Token、API Token、Account ID 与 Zone。
    state
        .config
        .complete_onboarding(
            username,
            &payload.password,
            &payload.tunnel_token,
            &payload.cloudflare_token,
            token_account,
            zones,
        )
        .await?;

    // 初始化完成后旧会话全部失效，强制用新账号重新登录。
    state.sessions.write().await.clear();
    state.logs.warn(
        "system",
        format!(
            "管理员 {} 完成首次初始化，账号已切换为 {username}，Tunnel/API Token 已加密保存，同步 {zone_count} 个 Zone、{} 个隧道；请重新登录",
            user.username,
            tunnels.len()
        ),
    );

    Ok(ok(json!({
        "message": "初始化完成，请使用新的管理员账号重新登录",
        "username": username,
        "account_id": token_account,
        "zones": zone_count,
        "tunnels": tunnels.len(),
    })))
}
