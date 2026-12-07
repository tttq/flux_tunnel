//! 隧道管理接口。

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{Extension, Json, Path, Query, State};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::json;

use crate::cloudflare_dns::DnsService;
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
            "{} 触发隧道节点优化（cloudflared 自动选择边缘，测速节点用于 DNS 优选）",
            user.username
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
    // 在保存前区分 Tunnel Token 与 API Token，避免把 API Token 误填到连接器
    // Token 后 cloudflared 无法启动。
    let claims = crate::tunnel::token::parse_tunnel_token(&payload.token)?;
    state.config.set_tunnel_token(&payload.token).await?;
    state.config.set_cf_account_id(&claims.a).await?;
    state.logs.info(
        "tunnel",
        format!(
            "{} 更新了隧道 Token（account={}，tunnel={}，已加密保存）",
            user.username, claims.a, claims.t
        ),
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
        "tunnel": state.tunnel.cloudflare_info().await,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct ApiTokenRequest {
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub account_id: String,
}

/// 保存 Cloudflare 账号 API Token / Account ID。它与 Tunnel Token 是两种凭证：
/// 前者用于读取隧道名称/状态/配置，后者用于 cloudflared 建立连接。
pub async fn save_api_token(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<ApiTokenRequest>,
) -> AppResult<impl IntoResponse> {
    let token = payload.token.trim().to_string();
    let account_id = payload.account_id.trim().to_string();
    if token.is_empty() && account_id.is_empty() {
        return Err(AppError::bad_request(
            "请输入 Cloudflare 账号 API Token 或 Account ID",
        ));
    }
    let mut token_status = None;
    if !token.is_empty() {
        let status = DnsService::test_token(&token).await?;
        state.config.set_cf_token(&token).await?;
        state.logs.info(
            "tunnel",
            format!(
                "{} 更新了 Cloudflare 账号 API Token（状态：{}，已加密保存）",
                user.username, status
            ),
        );
        token_status = Some(status);
    }
    if !account_id.is_empty() {
        state.config.set_cf_account_id(&account_id).await?;
        state.logs.info(
            "tunnel",
            format!(
                "{} 更新了 Cloudflare Account ID：{}",
                user.username, account_id
            ),
        );
    }
    Ok(ok(json!({
        "message": if token_status.is_some() { "账号 API Token 已验证并加密保存" } else { "Account ID 已保存" },
        "token_status": token_status,
        "account_id": state.config.snapshot().await.cloudflare.account_id,
        "tunnel": state.tunnel.cloudflare_info().await,
    })))
}

/// 查询 Cloudflare 账号侧隧道信息（当前 Token 所属隧道）。
pub async fn cloudflare_info(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    Ok(ok(state.tunnel.cloudflare_info().await))
}

/// 列出 Cloudflare 账号下的 Tunnel，供「内网穿透」选择。
pub async fn cloudflare_tunnels(
    State(state): State<Arc<AppState>>,
) -> AppResult<impl IntoResponse> {
    Ok(ok(state.tunnel.list_cloudflare_tunnels().await?))
}

/// 读取指定隧道的详情与 ingress（应用路由）。
pub async fn cloudflare_tunnel_detail(
    State(state): State<Arc<AppState>>,
    Path(tunnel_id): Path<String>,
) -> AppResult<impl IntoResponse> {
    Ok(ok(state
        .tunnel
        .cloudflare_tunnel_detail(&tunnel_id)
        .await?))
}

#[derive(Debug, Deserialize)]
pub struct UseTunnelRequest {
    pub tunnel_id: String,
}

#[derive(Debug, Deserialize)]
pub struct SaveRouteRequest {
    pub hostname: String,
    #[serde(default)]
    pub path: String,
    pub service: String,
    #[serde(default)]
    pub original_hostname: Option<String>,
    #[serde(default)]
    pub original_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeleteRouteRequest {
    pub hostname: String,
    #[serde(default)]
    pub path: String,
}

/// 新增或修改指定隧道的应用路由（Cloudflare 远程 ingress）。
pub async fn save_route(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Path(tunnel_id): Path<String>,
    Json(payload): Json<SaveRouteRequest>,
) -> AppResult<impl IntoResponse> {
    let detail = state
        .tunnel
        .save_cloudflare_route(
            &tunnel_id,
            &payload.hostname,
            &payload.path,
            &payload.service,
            payload.original_hostname.as_deref(),
            payload.original_path.as_deref(),
        )
        .await?;
    let (dns, dns_error) = match state
        .dns
        .ensure_tunnel_cname(&payload.hostname, &tunnel_id, &user.username)
        .await
    {
        Ok(result) => (Some(result), None),
        Err(err) => {
            let message = err.to_string();
            state.logs.warn(
                "tunnel",
                format!(
                    "应用路由 {} 已写入，但 DNS CNAME 自动配置失败：{message}",
                    payload.hostname
                ),
            );
            (None, Some(message))
        }
    };
    state.logs.info(
        "tunnel",
        format!(
            "{} 更新隧道 {} 的应用路由：{} {} → {}，DNS CNAME {}",
            user.username,
            tunnel_id,
            payload.hostname,
            if payload.path.trim().is_empty() {
                "/"
            } else {
                payload.path.trim()
            },
            payload.service,
            if dns_error.is_none() {
                "已指向 Tunnel"
            } else {
                "配置失败"
            }
        ),
    );
    Ok(ok(json!({
        "message": if dns_error.is_none() {
            "应用路由已写入 Cloudflare，DNS CNAME 已指向 Tunnel".to_string()
        } else {
            format!(
                "应用路由已写入，但 DNS CNAME 自动配置失败：{}",
                dns_error.clone().unwrap_or_default()
            )
        },
        "detail": detail,
        "dns": dns,
        "dns_error": dns_error,
    })))
}

/// 检查并修复当前 Tunnel 所有应用域名的 CNAME。
///
/// CNAME 只跟主机名有关，不区分 path；同一主机名多个路径只检查一次。
/// 这是给旧版本创建的路由补 DNS：那些路由只写了 ingress，没有写 CNAME。
pub async fn repair_route_dns(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Path(tunnel_id): Path<String>,
) -> AppResult<impl IntoResponse> {
    let detail = state.tunnel.cloudflare_tunnel_detail(&tunnel_id).await?;
    let mut checked = 0usize;
    let mut repaired = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    for route in detail.routes {
        let hostname = route.hostname.unwrap_or_default().trim().to_string();
        // CNAME 按主机名生效，和 ingress 的 path 无关；同一主机名多个路径只检查一次。
        if hostname.is_empty() || !seen.insert(hostname.to_ascii_lowercase()) {
            continue;
        }
        checked += 1;
        match state
            .dns
            .ensure_tunnel_cname(&hostname, &tunnel_id, &user.username)
            .await
        {
            Ok(result) => repaired.push(json!({
                "hostname": hostname,
                "changed": result.changed,
                "message": result.message,
            })),
            Err(err) => errors.push(format!("{hostname}: {err}")),
        }
    }
    if checked == 0 {
        return Err(AppError::bad_request("当前 Tunnel 没有可检查应用域名"));
    }
    let message = if errors.is_empty() {
        format!("已检查 {checked} 条应用域名，CNAME 全部指向当前 Tunnel")
    } else {
        format!(
            "已检查 {checked} 条应用域名，{} 条成功，{} 条失败",
            repaired.len(),
            errors.len()
        )
    };
    state.logs.info(
        "tunnel",
        format!(
            "{} 检查 Tunnel {} 应用域名 DNS：{message}",
            user.username, tunnel_id
        ),
    );
    Ok(ok(json!({
        "message": message,
        "checked": checked,
        "repaired": repaired,
        "errors": errors,
    })))
}

/// 删除指定隧道的一条应用路由。
pub async fn delete_route(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Path(tunnel_id): Path<String>,
    Json(payload): Json<DeleteRouteRequest>,
) -> AppResult<impl IntoResponse> {
    if payload.hostname.trim().is_empty() {
        return Err(AppError::bad_request("不能删除 catch-all 默认规则"));
    }
    let detail = state
        .tunnel
        .delete_cloudflare_route(&tunnel_id, &payload.hostname, &payload.path)
        .await?;
    state.logs.info(
        "tunnel",
        format!(
            "{} 删除隧道 {} 的应用路由：{} {}",
            user.username,
            tunnel_id,
            payload.hostname,
            if payload.path.trim().is_empty() {
                "/"
            } else {
                payload.path.trim()
            }
        ),
    );
    Ok(ok(json!({
        "message": "应用路由已删除",
        "detail": detail,
    })))
}

/// 使用 Cloudflare 返回的 Tunnel Token 切换当前隧道（不自动重启）。
pub async fn use_cloudflare_tunnel(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<UseTunnelRequest>,
) -> AppResult<impl IntoResponse> {
    let status = state
        .tunnel
        .use_cloudflare_tunnel(&payload.tunnel_id)
        .await?;
    state.logs.info(
        "tunnel",
        format!(
            "{} 选择了 Cloudflare 隧道 {}，Token 已加密保存",
            user.username, payload.tunnel_id
        ),
    );
    Ok(ok(json!({
        "message": "隧道 Token 已保存，请按需重启隧道生效",
        "status": status,
        "tunnel": state.tunnel.cloudflare_info().await,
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
    Ok(ok(state.tunnel.binary_info().await?))
}
