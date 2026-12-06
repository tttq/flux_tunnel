//! 请求日志中间件。

use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;

use crate::web::AppState;

pub async fn request_logger(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let started = Instant::now();
    let response = next.run(req).await;
    let elapsed = started.elapsed().as_millis();
    let status = response.status().as_u16();

    // 只记录写操作与失败请求，避免前端轮询与静态资源把环形日志缓冲刷满。
    // 401 是未登录访问的预期结果，不写入日志。
    if status != 401 && (method != Method::GET || status >= 400) {
        let level = if status >= 500 {
            "error"
        } else if status >= 400 {
            "warn"
        } else {
            "info"
        };
        state.logs.push(
            "system",
            level,
            format!("{method} {path} → {status} ({elapsed}ms)"),
        );
    }
    response
}
