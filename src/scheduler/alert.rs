//! 告警通知分发（Webhook / 企业微信 / 钉钉机器人）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::json;

use crate::common::log::LogStore;
use crate::config::ConfigManager;

pub struct AlertDispatcher {
    config: ConfigManager,
    logs: Arc<LogStore>,
    http: reqwest::Client,
    last_sent: Mutex<HashMap<String, Instant>>,
}

impl AlertDispatcher {
    pub fn new(config: ConfigManager, logs: Arc<LogStore>) -> Arc<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            config,
            logs,
            http,
            last_sent: Mutex::new(HashMap::new()),
        })
    }

    /// 发送告警；受总开关、事件订阅与静默期约束。
    pub async fn dispatch(&self, kind: &str, message: impl Into<String>) {
        let cfg = self.config.snapshot().await;
        if !cfg.alerts.enabled {
            return;
        }
        if !cfg.alerts.events.is_empty() && !cfg.alerts.events.iter().any(|e| e == kind) {
            return;
        }
        let message = message.into();
        {
            let mut sent = self.last_sent.lock().expect("alert state poisoned");
            if let Some(last) = sent.get(kind) {
                if last.elapsed() < Duration::from_secs(cfg.alerts.silence_minutes * 60) {
                    return;
                }
            }
            sent.insert(kind.to_string(), Instant::now());
        }

        let text = format!("【CF 隧道加速工具】{message}");
        let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "cf-tunnel-optimizer".to_string());
        let mut delivered = 0usize;
        for channel in cfg.alerts.channels.iter().filter(|c| c.enabled) {
            let url = channel.url.trim();
            if url.is_empty() {
                continue;
            }
            let result = match channel.kind.as_str() {
                "wecom" => {
                    self.http
                        .post(url)
                        .json(&json!({"msgtype": "text", "text": {"content": text}}))
                        .send()
                        .await
                }
                "dingtalk" => {
                    self.http
                        .post(url)
                        .json(&json!({"msgtype": "text", "text": {"content": text}}))
                        .send()
                        .await
                }
                "email" => {
                    self.logs.warn(
                        "system",
                        format!(
                            "告警通道 {} 为邮件类型，当前版本未内置 SMTP，已跳过",
                            channel.name
                        ),
                    );
                    continue;
                }
                _ => {
                    self.http
                        .post(url)
                        .json(&json!({
                            "event": kind,
                            "message": message,
                            "text": text,
                            "host": host,
                            "time": Utc::now(),
                        }))
                        .send()
                        .await
                }
            };
            match result {
                Ok(resp) if resp.status().is_success() => {
                    delivered += 1;
                }
                Ok(resp) => {
                    self.logs.warn(
                        "system",
                        format!("告警通道 {} 返回 HTTP {}", channel.name, resp.status()),
                    );
                }
                Err(err) => {
                    self.logs.warn(
                        "system",
                        format!("告警通道 {} 发送失败：{err}", channel.name),
                    );
                }
            }
        }
        if delivered > 0 {
            self.logs
                .info("system", format!("已发送告警（{kind}）：{message}"));
        }
    }
}
