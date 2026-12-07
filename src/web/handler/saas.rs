//! Cloudflare for SaaS 一键配置接口。

use std::sync::Arc;

use axum::extract::{Extension, Json, Path, Query, State};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::json;

use crate::common::error::{AppError, AppResult};
use crate::config::schema::SaasConfig;
use crate::web::middleware::auth::CurrentUser;
use crate::web::response::ok;
use crate::web::AppState;

use crate::saas::types::SaasInput;

#[derive(Debug, Deserialize)]
pub struct StatusQuery {
    #[serde(default)]
    pub hostname: Option<String>,
}

pub async fn status(
    State(state): State<Arc<AppState>>,
    Query(query): Query<StatusQuery>,
) -> AppResult<impl IntoResponse> {
    Ok(ok(state
        .saas
        .status_view_for(query.hostname.as_deref())
        .await))
}

pub async fn domains(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    Ok(ok(state.saas.list_domains().await))
}

pub async fn get_config(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    let sanitized = state.config.sanitized().await;
    let runtime = state.saas.state_snapshot().await;
    Ok(ok(json!({
        "config": sanitized.get("saas").cloned().unwrap_or(serde_json::Value::Null),
        "runtime": runtime,
    })))
}

#[derive(Debug, Deserialize)]
pub struct SaveConfigRequest {
    #[serde(flatten)]
    pub config: SaasConfig,
    #[serde(default)]
    pub saas_api_token: Option<String>,
    #[serde(default)]
    pub customer_api_token: Option<String>,
}

pub async fn save_config(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<SaveConfigRequest>,
) -> AppResult<impl IntoResponse> {
    if state.saas.is_busy() {
        return Err(AppError::conflict(
            "SaaS 任务执行中，暂不允许修改配置；请等待任务结束或取消",
        ));
    }
    let mut cfg = state.config.snapshot().await;
    let mut saas = payload.config;
    // 前端拿到的配置不含密文，空值表示保留现有 Token。
    if saas.saas_api_token_enc.trim().is_empty() {
        saas.saas_api_token_enc = cfg.saas.saas_api_token_enc.clone();
    }
    if saas.customer_api_token_enc.trim().is_empty() {
        saas.customer_api_token_enc = cfg.saas.customer_api_token_enc.clone();
    }
    // 手动改配置前先保留旧域名，避免切换 public_hostname 后旧域名从下拉框消失。
    let _ = state.saas.remember_current_profile().await;
    cfg.saas = saas;
    state.config.replace(cfg).await?;
    state
        .config
        .set_saas_tokens(
            payload.saas_api_token.as_deref(),
            payload.customer_api_token.as_deref(),
        )
        .await?;
    let _ = state.saas.remember_current_profile().await;
    state
        .logs
        .info("saas", format!("{} 保存了 SaaS 配置", user.username));
    let sanitized = state.config.sanitized().await;
    Ok(ok(json!({
        "config": sanitized.get("saas").cloned().unwrap_or(serde_json::Value::Null),
        "message": "SaaS 配置已保存",
    })))
}

/// 自动测试客户访问地址、回退源、加速入口与优选目标。
pub async fn address_test(
    State(state): State<Arc<AppState>>,
    Json(input): Json<SaasInput>,
) -> AppResult<impl IntoResponse> {
    Ok(ok(crate::saas::address::run_address_tests(
        &state.saas,
        &input,
    )
    .await?))
}

pub async fn preflight(
    State(state): State<Arc<AppState>>,
    Json(input): Json<SaasInput>,
) -> AppResult<impl IntoResponse> {
    let result = crate::saas::preflight::run_preflight(&state.saas, &input).await?;
    Ok(ok(result))
}

pub async fn plan(
    State(state): State<Arc<AppState>>,
    Json(input): Json<SaasInput>,
) -> AppResult<impl IntoResponse> {
    let result = crate::saas::preflight::run_plan(&state.saas, &input).await?;
    Ok(ok(result))
}

#[derive(Debug, Deserialize)]
pub struct ApplyRequest {
    pub plan_hash: String,
    #[serde(default)]
    pub confirm_high_risk: bool,
    pub input: SaasInput,
}

pub async fn apply(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<ApplyRequest>,
) -> AppResult<impl IntoResponse> {
    if !payload.confirm_high_risk {
        return Err(AppError::bad_request(
            "该操作会修改 Tunnel ingress 与线上 DNS，请确认风险后勾选“我已知悉风险并执行”",
        ));
    }
    let job = crate::saas::provision::apply(
        state.saas.clone(),
        payload.input,
        payload.plan_hash,
        user.username.clone(),
    )
    .await?;
    Ok(ok(json!({
        "job_id": job.id,
        "job": job,
        "message": "任务已启动，请通过任务接口轮询进度",
    })))
}

#[derive(Debug, Deserialize)]
pub struct ApplyDomainRequest {
    pub hostname: String,
    #[serde(default)]
    pub confirm_high_risk: bool,
}

/// 对下拉框中的某个域名直接生成计划并执行，用于“应用 / 重置加速”。
pub async fn apply_domain(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<ApplyDomainRequest>,
) -> AppResult<impl IntoResponse> {
    if !payload.confirm_high_risk {
        return Err(AppError::bad_request(
            "该操作会修改 Tunnel ingress 与线上 DNS，请确认风险后执行",
        ));
    }
    let hostname = crate::saas::normalize_hostname(&payload.hostname)?;
    let input = state.saas.input_for_domain(&hostname).await?;
    let plan = crate::saas::preflight::run_plan(&state.saas, &input).await?;
    if !plan.ok {
        let messages = plan
            .steps
            .iter()
            .filter(|step| step.action == "missing")
            .map(|step| step.title.clone())
            .collect::<Vec<_>>();
        return Err(AppError::bad_request(format!(
            "{hostname} 的 SaaS 配置还不完整，请先用「一键配置」补齐：{}",
            if messages.is_empty() {
                "预检未通过".to_string()
            } else {
                messages.join("；")
            }
        )));
    }
    let job = crate::saas::provision::apply(
        state.saas.clone(),
        plan.resolved_input.clone(),
        plan.plan_hash.clone(),
        user.username.clone(),
    )
    .await?;
    Ok(ok(json!({
        "job_id": job.id,
        "job": job,
        "hostname": hostname,
        "message": "已按该域名的保存配置启动应用 / 重置任务",
    })))
}

pub async fn job(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<impl IntoResponse> {
    let job = state
        .saas
        .job(&id)
        .await
        .ok_or_else(|| AppError::not_found("SaaS 任务不存在或尚未启动"))?;
    Ok(ok(job))
}

pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Path(id): Path<String>,
) -> AppResult<impl IntoResponse> {
    state.saas.cancel(&id).await?;
    state
        .logs
        .info("saas", format!("{} 请求取消 SaaS 任务 {id}", user.username));
    Ok(ok(
        json!({ "message": "取消请求已发出，将在下一个检查点停止" }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct VerifyRequest {
    #[serde(default = "default_true")]
    pub deep: bool,
}

fn default_true() -> bool {
    true
}

pub async fn verify(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<VerifyRequest>,
) -> AppResult<impl IntoResponse> {
    let verification = state.saas.verify(payload.deep).await?;
    Ok(ok(verification))
}

#[derive(Debug, Deserialize, Default)]
pub struct RefreshRequest {
    #[serde(default, rename = "force")]
    pub _force: bool,
}

pub async fn refresh(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(_payload): Json<RefreshRequest>,
) -> AppResult<impl IntoResponse> {
    let result = state.saas.refresh("manual").await?;
    state
        .logs
        .info("saas", format!("{} 手动刷新 SaaS 优选入口", user.username));
    Ok(ok(result))
}

#[derive(Debug, Deserialize)]
pub struct RollbackRequest {
    pub change_id: String,
    #[serde(default)]
    pub delete_custom_hostname: bool,
    #[serde(default)]
    pub restore_tunnel_ingress: bool,
}

pub async fn rollback(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<RollbackRequest>,
) -> AppResult<impl IntoResponse> {
    let change = crate::saas::verify::run_rollback(
        &state.saas,
        &payload.change_id,
        payload.delete_custom_hostname,
        payload.restore_tunnel_ingress,
        &user.username,
    )
    .await?;
    Ok(ok(change))
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    30
}

pub async fn history(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HistoryQuery>,
) -> AppResult<impl IntoResponse> {
    let history = state
        .saas
        .history(query.limit)
        .await
        .into_iter()
        .map(|change| change.sanitized())
        .collect::<Vec<_>>();
    Ok(ok(history))
}

pub async fn diagnostics(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    Ok(ok(state.saas.diagnostics().await?))
}
