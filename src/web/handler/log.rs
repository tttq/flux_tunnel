//! 日志查询接口。

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use serde::Deserialize;

use crate::common::error::AppResult;
use crate::web::response::page;
use crate::web::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct LogQuery {
    pub category: Option<String>,
    pub level: Option<String>,
    pub keyword: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub page: Option<usize>,
    pub page_size: Option<usize>,
}

fn naive_to_utc(naive: NaiveDateTime) -> Option<DateTime<Utc>> {
    naive
        .and_local_timezone(Local)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
        .or_else(|| {
            NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
                .ok()
                .and_then(naive_to_utc)
        })
        .or_else(|| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .and_then(naive_to_utc)
        })
}

fn parse_end_time(value: &str) -> Option<DateTime<Utc>> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(23, 59, 59))
        .and_then(naive_to_utc)
        .or_else(|| parse_time(value))
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LogQuery>,
) -> AppResult<impl IntoResponse> {
    let page_no = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(30).clamp(1, 200);
    let start = query.start.as_deref().and_then(parse_time);
    let end = query.end.as_deref().and_then(parse_end_time);
    let (items, total) = state.logs.query(
        query.category.as_deref(),
        query.level.as_deref(),
        query.keyword.as_deref(),
        start,
        end,
        page_no,
        page_size,
    );
    Ok(page(items, total, page_no, page_size))
}

pub async fn export(
    State(state): State<Arc<AppState>>,
    Query(query): Query<LogQuery>,
) -> AppResult<Response> {
    let start = query.start.as_deref().and_then(parse_time);
    let end = query.end.as_deref().and_then(parse_end_time);
    let text = state.logs.export_text(
        query.category.as_deref(),
        query.level.as_deref(),
        query.keyword.as_deref(),
        start,
        end,
    );
    let category = query.category.unwrap_or_else(|| "all".to_string());
    let filename = format!(
        "logs_{}_{}.txt",
        category,
        chrono::Local::now().format("%Y%m%d_%H%M%S")
    );
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    let disposition = format!("attachment; filename=\"{filename}\"");
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition)
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    let body = format!("\u{feff}{text}");
    Ok((headers, body).into_response())
}
