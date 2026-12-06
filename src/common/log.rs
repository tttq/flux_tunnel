//! 结构化日志缓冲与 tracing 初始化。
//!
//! 日志同时输出到：
//! 1. 标准输出（Docker / 终端）；
//! 2. `data/logs/app.log` 按天滚动文件；
//! 3. 内存环形缓冲，供 Web 日志中心快速筛选、分页与导出。

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::common::utils::local_time_string;

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub id: u64,
    pub time: DateTime<Utc>,
    pub category: String,
    pub level: String,
    pub message: String,
}

/// 进程内日志环形缓冲。
pub struct LogStore {
    inner: Mutex<VecDeque<LogEntry>>,
    next_id: AtomicU64,
    capacity: usize,
}

impl LogStore {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(VecDeque::with_capacity(capacity.min(4096))),
            next_id: AtomicU64::new(1),
            capacity,
        }
    }

    pub fn push(&self, category: &str, level: &str, message: impl Into<String>) {
        let entry = LogEntry {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            time: Utc::now(),
            category: category.to_string(),
            level: level.to_string(),
            message: message.into(),
        };
        let mut guard = self.inner.lock().expect("log buffer poisoned");
        if guard.len() >= self.capacity {
            guard.pop_front();
        }
        guard.push_back(entry);
    }

    pub fn info(&self, category: &str, message: impl Into<String>) {
        self.push(category, "info", message);
    }

    pub fn warn(&self, category: &str, message: impl Into<String>) {
        self.push(category, "warn", message);
    }

    pub fn error(&self, category: &str, message: impl Into<String>) {
        self.push(category, "error", message);
    }

    pub fn tail(&self, category: &str, limit: usize) -> Vec<LogEntry> {
        let guard = self.inner.lock().expect("log buffer poisoned");
        guard
            .iter()
            .filter(|e| e.category == category)
            .rev()
            .take(limit)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }

    pub fn query(
        &self,
        category: Option<&str>,
        min_level: Option<&str>,
        keyword: Option<&str>,
        start: Option<DateTime<Utc>>,
        end: Option<DateTime<Utc>>,
        page: usize,
        page_size: usize,
    ) -> (Vec<LogEntry>, usize) {
        let keyword = keyword
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| !k.is_empty());
        let level_rank = |l: &str| match l {
            "debug" => 0,
            "info" => 1,
            "warn" => 2,
            "error" => 3,
            _ => 9,
        };
        let min_rank = min_level.map(level_rank).unwrap_or(0);

        let guard = self.inner.lock().expect("log buffer poisoned");
        let filtered: Vec<LogEntry> = guard
            .iter()
            .rev()
            .filter(|e| {
                category
                    .filter(|c| !c.is_empty() && *c != "all")
                    .map(|c| e.category == c)
                    .unwrap_or(true)
            })
            .filter(|e| level_rank(&e.level) >= min_rank)
            .filter(|e| {
                keyword
                    .as_ref()
                    .map(|k| e.message.to_ascii_lowercase().contains(k))
                    .unwrap_or(true)
            })
            .filter(|e| start.map(|s| e.time >= s).unwrap_or(true))
            .filter(|e| end.map(|en| e.time <= en).unwrap_or(true))
            .cloned()
            .collect();

        let total = filtered.len();
        let page_size = page_size.clamp(1, 5000);
        let page = page.max(1);
        let start_idx = (page - 1) * page_size;
        let items = filtered
            .into_iter()
            .skip(start_idx)
            .take(page_size)
            .collect();
        (items, total)
    }

    pub fn export_text(
        &self,
        category: Option<&str>,
        min_level: Option<&str>,
        keyword: Option<&str>,
        start: Option<DateTime<Utc>>,
        end: Option<DateTime<Utc>>,
    ) -> String {
        let (items, _) = self.query(category, min_level, keyword, start, end, 1, 5000);
        // query 按时间倒序，导出时恢复时间正序。
        let mut items = items;
        items.reverse();
        items
            .into_iter()
            .map(|e| {
                format!(
                    "[{}] [{}] [{}] {}",
                    local_time_string(e.time),
                    e.level.to_uppercase(),
                    e.category,
                    e.message
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 初始化 tracing：stdout + 按天滚动文件。
pub fn init_tracing(
    log_dir: &Path,
    level: &str,
) -> anyhow::Result<tracing_appender::non_blocking::WorkerGuard> {
    std::fs::create_dir_all(log_dir)?;
    let file_appender = tracing_appender::rolling::daily(log_dir, "app.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("{level},tower_http=warn,hyper=warn")));

    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_target(true);
    let stdout_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stdout)
        .with_ansi(true)
        .with_target(false);

    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stdout_layer)
        .init();

    Ok(guard)
}
