//! 统一响应格式。

use axum::Json;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ApiResponse<T> {
    pub code: i32,
    pub message: String,
    pub data: Option<T>,
}

#[derive(Debug, Serialize)]
pub struct PageData<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
}

pub fn ok<T: Serialize>(data: T) -> Json<ApiResponse<T>> {
    Json(ApiResponse {
        code: 0,
        message: "success".to_string(),
        data: Some(data),
    })
}

pub fn page<T: Serialize>(
    items: Vec<T>,
    total: usize,
    page: usize,
    page_size: usize,
) -> Json<ApiResponse<PageData<T>>> {
    ok(PageData {
        items,
        total,
        page: page.max(1),
        page_size,
    })
}
