//! 静态资源托管：登录页公开，主控制台需登录。

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::web::middleware::auth::has_valid_session;
use crate::web::AppState;

async fn read_page(state: &AppState, file: &str) -> Response {
    match tokio::fs::read_to_string(state.static_dir.join(file)).await {
        Ok(html) => {
            let mut response = Html(html).into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            response
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("前端资源缺失：{file}（{err}）。请确认 static 目录完整。"),
        )
            .into_response(),
    }
}

pub async fn index(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if has_valid_session(&state, &headers).await {
        read_page(&state, "index.html").await
    } else {
        Redirect::to("/login.html").into_response()
    }
}

pub async fn login(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if has_valid_session(&state, &headers).await {
        return Redirect::to("/").into_response();
    }
    read_page(&state, "login.html").await
}

pub async fn favicon() -> Response {
    Redirect::permanent("/assets/favicon.svg").into_response()
}

/// 未知路径：带扩展名的返回 404，其余回首页（前端使用 hash 路由）。
pub async fn spa_fallback(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    if path.starts_with("api/") {
        return (StatusCode::NOT_FOUND, "接口不存在").into_response();
    }
    if path.contains('.') {
        return (StatusCode::NOT_FOUND, "资源不存在").into_response();
    }
    index(State(state), req.headers().clone()).await
}
