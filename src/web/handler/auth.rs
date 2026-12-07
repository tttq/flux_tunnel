//! 登录鉴权接口。

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Extension, Json, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use crate::common::error::AppError;
use crate::web::middleware::auth::{
    clear_cookie, create_session, destroy_session, revoke_other_sessions, session_cookie,
    validate_session, CurrentUser,
};
use crate::web::middleware::whitelist::RequestMeta;
use crate::web::response::{ok, ApiResponse};
use crate::web::AppState;

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub remember: bool,
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub old_password: String,
    pub new_password: String,
}

fn has_csrf_header(headers: &HeaderMap) -> bool {
    headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("XMLHttpRequest"))
        .unwrap_or(false)
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    Extension(meta): Extension<RequestMeta>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Response {
    if !has_csrf_header(&headers) {
        return AppError::forbidden("请求缺少 X-Requested-With 校验头（CSRF 防护）")
            .into_response();
    }
    let username = payload.username.trim().to_string();
    if username.is_empty() || payload.password.is_empty() {
        return AppError::bad_request("请输入用户名与密码").into_response();
    }

    let key = username.to_ascii_lowercase();
    let mut delay_ms = 0u64;
    {
        let mut guard = state.login_guard.lock().await;
        if guard.len() > 2_048 {
            let now = Utc::now();
            guard.retain(|_, attempt| {
                attempt.failures > 0
                    || attempt
                        .locked_until
                        .map(|until| until > now)
                        .unwrap_or(false)
            });
        }
        let attempt = guard.entry(key.clone()).or_default();
        if let Some(until) = attempt.locked_until {
            if Utc::now() < until {
                let remaining = (until - Utc::now()).num_seconds().max(1);
                return AppError::unauthorized(format!("账号已锁定，请 {} 秒后再试", remaining))
                    .into_response();
            }
            attempt.locked_until = None;
            attempt.failures = 0;
        }
        if attempt.failures > 0 {
            delay_ms = (attempt.failures as u64 * 300).min(1500);
        }
    }
    if delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }

    let cfg = state.config.snapshot().await;
    let username_ok = username == cfg.auth.username;
    let hash = cfg.auth.password_hash.clone();
    let password = payload.password.clone();
    let verified = tokio::task::spawn_blocking(move || bcrypt::verify(&password, &hash))
        .await
        .unwrap_or(Ok(false))
        .unwrap_or(false);

    if username_ok && verified {
        state.login_guard.lock().await.remove(&key);
        let (token, ttl) = create_session(&state, &cfg.auth.username, payload.remember).await;
        state.logs.info(
            "system",
            format!(
                "管理员 {} 从 {} 登录成功",
                cfg.auth.username, meta.client_ip
            ),
        );
        let body = json!({
            "username": cfg.auth.username,
            "expires_in": ttl,
        });
        let mut response = Json(ApiResponse {
            code: 0,
            message: "登录成功".to_string(),
            data: Some(body),
        })
        .into_response();
        crate::web::middleware::auth::set_cookie_header(
            &mut response,
            session_cookie(&token, ttl, meta.secure),
        );
        return response;
    }

    let mut guard = state.login_guard.lock().await;
    let attempt = guard.entry(key).or_default();
    attempt.failures += 1;
    let max_attempts = cfg.auth.max_login_attempts.max(1);
    let message = if attempt.failures >= max_attempts {
        let until = Utc::now() + chrono::Duration::minutes(cfg.auth.lock_minutes.max(1) as i64);
        attempt.locked_until = Some(until);
        attempt.failures = 0;
        format!(
            "连续 {} 次密码错误，账号已锁定 {} 分钟",
            max_attempts,
            cfg.auth.lock_minutes.max(1)
        )
    } else {
        format!(
            "用户名或密码错误，还可尝试 {} 次",
            max_attempts - attempt.failures
        )
    };
    drop(guard);
    state.logs.warn(
        "system",
        format!("登录失败：用户名 {}，来源 {}", username, meta.client_ip),
    );
    AppError::unauthorized(message).into_response()
}

pub async fn logout(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> Response {
    destroy_session(&state, &user.token).await;
    state
        .logs
        .info("system", format!("管理员 {} 退出登录", user.username));
    let mut response = ok(json!({"message": "已退出登录"})).into_response();
    crate::web::middleware::auth::set_cookie_header(&mut response, clear_cookie());
    response
}

pub async fn session_info(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
) -> impl IntoResponse {
    let session = validate_session(&state, &user.token).await;
    let cfg = state.config.snapshot().await;
    ok(json!({
        "username": user.username,
        "expires_at": session.map(|s| s.expires_at),
        "version": cfg.version,
        "theme": cfg.ui.theme,
        "onboarding_completed": cfg.auth.onboarding_completed,
    }))
}

pub async fn change_password(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<ChangePasswordRequest>,
) -> Response {
    match state
        .config
        .change_password(&payload.old_password, &payload.new_password)
        .await
    {
        Ok(()) => {
            revoke_other_sessions(&state, &user.token).await;
            state
                .logs
                .info("system", format!("管理员 {} 修改了登录密码", user.username));
            ok(json!({"message": "密码修改成功，其他会话已失效"})).into_response()
        }
        Err(err) => err.into_response(),
    }
}
