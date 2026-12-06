//! 隧道管理接口。

use std::sync::Arc;

use axum::extract::{Extension, Json, Query, State};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::json;

use crate::common::error::{AppError, AppResult};
use crate::web::middleware::auth::CurrentUser;
use crate::web::response::ok;
use crate::web::AppState;

pub async fn status(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    Ok(ok(state.tunnel.status().await))
}

pub async fn start(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let status = state.tunnel.start().await?;
    state
        .logs
        .info("tunnel", format!("{} 手动启动隧道", user.username));
    Ok(ok(status))
}

pub async fn stop(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let status = state.tunnel.stop().await;
    state
        .logs
        .info("tunnel", format!("{} 手动停止隧道", user.username));
    Ok(ok(status))
}

pub async fn restart(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let status = state.tunnel.restart().await?;
    state
        .logs
        .info("tunnel", format!("{} 手动重启隧道", user.username));
    Ok(ok(status))
}

pub async fn optimize(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    let nodes = state
        .speedtest
        .best_nodes(cfg.tunnel.edge_count.max(1))
        .await;
    if nodes.is_empty() {
        return Err(AppError::bad_request("还没有测速结果，请先执行测速"));
    }
    let status = state
        .tunnel
        .optimize_with_nodes(&nodes, "手动节点优化")
        .await?;
    state.logs.info(
        "tunnel",
        format!(
            "{} 触发节点优化：{}",
            user.username,
            status.edges.join(", ")
        ),
    );
    Ok(ok(status))
}

#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub token: String,
    #[serde(default)]
    pub restart: bool,
}

pub async fn save_token(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<TokenRequest>,
) -> AppResult<impl IntoResponse> {
    if payload.token.trim().is_empty() {
        return Err(AppError::bad_request("请输入隧道 Token"));
    }
    state.config.set_tunnel_token(&payload.token).await?;
    state.logs.info(
        "tunnel",
        format!("{} 更新了隧道 Token（已加密保存）", user.username),
    );
    let mut restarted = false;
    if payload.restart {
        let status = state.tunnel.status().await;
        if status.running || status.desired_running {
            state.tunnel.restart().await?;
            restarted = true;
        }
    }
    Ok(ok(json!({
        "message": if restarted { "Token 已保存并重启隧道" } else { "Token 已加密保存" },
        "restarted": restarted,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct LimitQuery {
    pub limit: Option<usize>,
}

pub async fn logs(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LimitQuery>,
) -> AppResult<impl IntoResponse> {
    Ok(ok(state.tunnel.logs(query.limit.unwrap_or(200)).await))
}

pub async fn ops(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LimitQuery>,
) -> AppResult<impl IntoResponse> {
    Ok(ok(state.tunnel.ops(query.limit.unwrap_or(50)).await))
}

#[derive(Debug, Deserialize, Default)]
pub struct InstallRequest {
    #[serde(default)]
    pub force: bool,
}

pub async fn install(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<InstallRequest>,
) -> AppResult<impl IntoResponse> {
    let (path, version) = state.tunnel.install_binary(payload.force).await?;
    Ok(ok(json!({
        "path": path,
        "version": version,
        "message": "cloudflared 已就绪",
    })))
}

pub async fn binary_info(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let (path, version) = state.tunnel.binary_info().await?;
    Ok(ok(json!({"path": path, "version": version})))
}
