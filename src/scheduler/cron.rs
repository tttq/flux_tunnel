//! cron 定时任务封装。Cron 按服务所在系统时区解释，前端统一转换成本地时间展示。

use std::str::FromStr;

use chrono::{DateTime, Duration, Local, Utc};
use cron::Schedule;

use crate::common::error::{AppError, AppResult};
use crate::common::utils::normalize_cron;

pub struct CronJob {
    pub expr: String,
    schedule: Schedule,
    next: DateTime<Local>,
}

impl CronJob {
    pub fn new(expr: &str) -> AppResult<Self> {
        let normalized = normalize_cron(expr)?;
        let schedule = Schedule::from_str(&normalized)
            .map_err(|e| AppError::bad_request(format!("cron 表达式无效：{e}")))?;
        let next = schedule
            .after(&Local::now())
            .next()
            .unwrap_or_else(|| Local::now() + Duration::hours(1));
        Ok(Self {
            expr: expr.to_string(),
            schedule,
            next,
        })
    }

    pub fn next_at(&self) -> DateTime<Utc> {
        self.next.with_timezone(&Utc)
    }

    /// 到点返回 true，并推进到下一次执行时间。
    pub fn due(&mut self, now: DateTime<Utc>) -> bool {
        let now = now.with_timezone(&Local);
        if now < self.next {
            return false;
        }
        self.next = self
            .schedule
            .after(&now)
            .next()
            .unwrap_or_else(|| now + Duration::hours(1));
        true
    }

    pub fn reload_if_changed(&mut self, expr: &str) -> AppResult<bool> {
        if self.expr == expr {
            return Ok(false);
        }
        let next = Self::new(expr)?;
        *self = next;
        Ok(true)
    }
}
