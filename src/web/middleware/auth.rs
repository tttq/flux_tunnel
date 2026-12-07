//! 登录会话、Cookie 与鉴权中间件。

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};

use crate::common::error::AppError;
use crate::common::utils::random_token;
use crate::web::AppState;

pub const COOKIE_NAME: &str = "cf_tunnel_session";

#[derive(Debug, Clone)]
pub struct Session {
    pub token: String,
    pub username: String,
    pub expires_at: DateTime<Utc>,
    pub ttl_secs: i64,
}

#[derive(Debug, Clone, Default)]
pub struct LoginAttempt {
    pub failures: u32,
    pub locked_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub username: String,
    pub token: String,
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn session_cookie(token: &str, ttl_secs: i64, secure: bool) -> String {
    let mut cookie =
        format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={ttl_secs}");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub fn clear_cookie() -> String {
    format!("{COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
}

pub async fn create_session(state: &AppState, username: &str, remember: bool) -> (String, i64) {
    let cfg = state.config.snapshot().await;
    let ttl_secs = if remember {
        (cfg.auth.remember_days.max(1) * 86_400) as i64
    } else {
        (cfg.auth.session_timeout_minutes.clamp(5, 24 * 60) * 60) as i64
    };
    let token = random_token(48);
    let now = Utc::now();
    let session = Session {
        token: token.clone(),
        username: username.to_string(),
        expires_at: now + Duration::seconds(ttl_secs),
        ttl_secs,
    };
    let mut sessions = state.sessions.write().await;
    sessions.retain(|_, s| s.expires_at > now);
    sessions.insert(token.clone(), session);
    (token, ttl_secs)
}

/// 校验会话并滑动续期。
pub async fn validate_session(state: &AppState, token: &str) -> Option<Session> {
    let now = Utc::now();
    let mut sessions = state.sessions.write().await;
    if let Some(session) = sessions.get_mut(token) {
        if session.expires_at > now {
            session.expires_at = now + Duration::seconds(session.ttl_secs);
            return Some(session.clone());
        }
        sessions.remove(token);
    }
    None
}

pub async fn destroy_session(state: &AppState, token: &str) {
    state.sessions.write().await.remove(token);
}

pub async fn revoke_other_sessions(state: &AppState, keep_token: &str) {
    let mut sessions = state.sessions.write().await;
    sessions.retain(|token, _| token == keep_token);
}

pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    // CSRF 防护：所有写操作必须携带自定义请求头（跨站表单无法伪造）。
    if matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        let header_ok = req
            .headers()
            .get("x-requested-with")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("XMLHttpRequest"))
            .unwrap_or(false);
        if !header_ok {
            return AppError::forbidden("请求缺少 X-Requested-With 校验头（CSRF 防护）")
                .into_response();
        }
    }

    let token = cookie_value(req.headers(), COOKIE_NAME);
    let session = match token {
        Some(token) => validate_session(&state, &token).await,
        None => None,
    };
    let Some(session) = session else {
        return AppError::unauthorized("登录状态已失效，请重新登录").into_response();
    };

    // 首次登录必须完成初始化引导；除会话查询、退出与 setup 接口外，
    // 完成前不允许调用业务 API，避免绕过前端向导。
    let path = req.uri().path().to_string();
    let setup_api = path.contains("/setup/");
    let auth_meta = path.ends_with("/auth/session") || path.ends_with("/auth/logout");
    let onboarding_completed = state.config.snapshot().await.auth.onboarding_completed;
    if !onboarding_completed && !setup_api && !auth_meta {
        return AppError::forbidden("请先完成首次初始化引导").into_response();
    }

    req.extensions_mut().insert(CurrentUser {
        username: session.username,
        token: session.token,
    });
    next.run(req).await
}

/// 供静态页面判断是否已登录（不续期失败即视为未登录）。
pub async fn has_valid_session(state: &AppState, headers: &HeaderMap) -> bool {
    if let Some(token) = cookie_value(headers, COOKIE_NAME) {
        validate_session(state, &token).await.is_some()
    } else {
        false
    }
}

pub fn set_cookie_header(response: &mut Response, cookie: String) {
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
}
