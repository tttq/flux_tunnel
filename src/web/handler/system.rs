//! 后台驻留与开机自启设置接口。

use std::sync::Arc;

use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use axum::Json;

use crate::common::error::AppResult;
use crate::runtime::ApplyRuntimeRequest;
use crate::web::middleware::auth::CurrentUser;
use crate::web::response::ok;
use crate::web::AppState;

pub async fn status(State(state): State<Arc<AppState>>) -> AppResult<impl IntoResponse> {
    Ok(ok(state.runtime.status().await))
}

pub async fn update(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<CurrentUser>,
    Json(payload): Json<ApplyRuntimeRequest>,
) -> AppResult<impl IntoResponse> {
    let result = state.runtime.apply(payload).await?;
    state.logs.info(
        "system",
        format!("{} 更新了后台运行 / 开机自启设置", user.username),
    );
    Ok(ok(result))
}
