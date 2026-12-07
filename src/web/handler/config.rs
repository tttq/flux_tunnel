//! 系统配置接口。

use std::sync::Arc;

use axum::extract::{Extension, Json, Query, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cloudflare_dns::DnsService;
use crate::common::error::AppResult;
use crate::config::loader::normalize_config;
use crate::config::schema::{
    AlertConfig, AppConfig, DnsConfig, SchedulerConfig, ServerConfig, SpeedtestConfig,
    TunnelConfig, UiConfig,
};
use crate::web::middleware::auth::CurrentUser;
use crate::web::response::ok;
use crate::web::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct ConfigPatch {
    pub server: Option<ServerConfig>,
    pub speedtest: Option<SpeedtestConfig>,
    pub dns: Option<DnsConfig>,
    pub tunnel: Option<TunnelConfig>,
    pub scheduler: Option<SchedulerConfig>,
    pub alerts: Option<AlertConfig>,
    pub ui: Option<UiConfig>,
    #[serde(default)]
    pub cloudflare_token: Option<String>,
}

pub async fn get_config(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let mut view = state.config.sanitized().await;
    if let Ok(snapshot) = state.schedule.lock() {
        view["schedule"] = json!({
            "enabled": snapshot.enabled,
            "guardian_enabled": snapshot.guardian_enabled,
            "speedtest_next": snapshot.speedtest_next,
            "dns_next": snapshot.dns_next,
            "tunnel_next": snapshot.tunnel_next,
            "saas_next": snapshot.saas_next,
        });
    }
    Ok(ok(view))
}

pub async fn update_config(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(patch): Json<ConfigPatch>,
) -> AppResult<impl IntoResponse> {
    // Token 先验证再落盘，避免保存不可用凭证。
    let cf_token = patch.cloudflare_token.clone();
    if let Some(token) = cf_token.as_deref() {
        if !token.trim().is_empty() {
            DnsService::test_token(token).await?;
        }
    }
    let before = state.config.snapshot().await;
    let mut next = before.clone();
    apply_patch(&mut next, patch);
    normalize_config(&mut next)?;
    let restart_required = tunnel_settings_changed(&before, &next);
    let was_running = state.tunnel.status().await.running;
    let tunnel_disabled = before.tunnel.enabled && !next.tunnel.enabled;
    state.config.replace(next).await?;
    if tunnel_disabled && was_running {
        state.tunnel.stop().await;
        state.logs.info(
            "tunnel",
            format!("{} 停用了隧道模块，隧道进程已停止", user.username),
        );
    }
    if let Some(token) = cf_token.as_deref() {
        if !token.trim().is_empty() {
            state.config.set_cf_token(token).await?;
            state.logs.info(
                "dns",
                format!("{} 更新了 Cloudflare API Token", user.username),
            );
        }
    }
    state
        .logs
        .info("system", format!("{} 更新了系统配置", user.username));
    Ok(ok(json!({
        "message": "配置已保存",
        "restart_required": restart_required && was_running && !tunnel_disabled,
        "config": state.config.sanitized().await,
    })))
}

fn apply_patch(next: &mut AppConfig, patch: ConfigPatch) {
    if let Some(server) = patch.server {
        next.server = server;
    }
    if let Some(speedtest) = patch.speedtest {
        next.speedtest = speedtest;
    }
    if let Some(dns) = patch.dns {
        next.dns = dns;
    }
    if let Some(mut tunnel) = patch.tunnel {
        let token_enc = next.tunnel.token_enc.clone();
        if tunnel.token_enc.trim().is_empty() {
            tunnel.token_enc = token_enc;
        }
        next.tunnel = tunnel;
    }
    if let Some(scheduler) = patch.scheduler {
        next.scheduler = scheduler;
    }
    if let Some(mut alerts) = patch.alerts {
        for channel in &mut alerts.channels {
            if channel.id.trim().is_empty() {
                channel.id = uuid::Uuid::new_v4().simple().to_string();
            }
        }
        next.alerts = alerts;
    }
    if let Some(ui) = patch.ui {
        next.ui = ui;
    }
}

fn tunnel_settings_changed(before: &AppConfig, after: &AppConfig) -> bool {
    let a = &before.tunnel;
    let b = &after.tunnel;
    a.enabled != b.enabled
        || a.protocol != b.protocol
        || a.connections != b.connections
        || a.edge_count != b.edge_count
        || a.edge_port != b.edge_port
        || a.auto_optimize != b.auto_optimize
        || a.loglevel != b.loglevel
        || a.binary_version != b.binary_version
        || a.metrics_port != b.metrics_port
        || a.switch_timeout_secs != b.switch_timeout_secs
        || a.health_timeout_ms != b.health_timeout_ms
        || a.custom_args != b.custom_args
}

#[derive(Debug, Deserialize, Default)]
pub struct BackupQuery {
    pub redacted: Option<bool>,
}

pub async fn backup(
    State(state): State<Arc<AppState>>,
    Query(query): Query<BackupQuery>,
) -> AppResult<Response> {
    let redacted = query.redacted.unwrap_or(true);
    let json_text = state.config.backup_json(redacted).await?;
    let filename = format!(
        "flux_tunnel-config-{}-{}.json",
        if redacted { "redacted" } else { "full" },
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    );
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    let disposition = format!("attachment; filename=\"{filename}\"");
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition)
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    Ok((headers, json_text).into_response())
}

pub async fn restore(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(value): Json<Value>,
) -> AppResult<impl IntoResponse> {
    state.config.restore_json(value).await?;
    if state.tunnel.status().await.running {
        state.tunnel.stop().await;
    }
    state.logs.warn(
        "system",
        format!("{} 从备份文件恢复了系统配置", user.username),
    );
    Ok(ok(
        json!({"message": "配置已恢复，隧道已停止，请确认参数后重新启动"}),
    ))
}

pub async fn reset(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> AppResult<impl IntoResponse> {
    let password = state.config.reset_to_default().await?;
    if state.tunnel.status().await.running {
        state.tunnel.stop().await;
    }
    state.sessions.write().await.clear();
    state.logs.warn(
        "system",
        format!("{} 将系统配置恢复为默认值，请重新登录", user.username),
    );
    Ok(ok(json!({
        "message": "已恢复默认配置，所有会话已失效",
        "initial_password": password,
    })))
}

pub async fn data_paths(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let cfg = state.config.snapshot().await;
    Ok(ok(json!({
        "data_dir": state.config.data_dir().display().to_string(),
        "config_path": state.config.config_path().display().to_string(),
        "server": cfg.server,
    })))
}
