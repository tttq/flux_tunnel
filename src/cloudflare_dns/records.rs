//! 解析记录更新、审计与回滚。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::cloudflare_dns::client::{CfClient, CfRecord};
use crate::cloudflare_dns::validator;
use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::common::utils::{atomic_write, ip_diff_count, short_id};
use crate::config::schema::{AppConfig, DomainConfig, ZoneConfig};
use crate::config::ConfigManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordSnapshot {
    pub id: String,
    pub name: String,
    pub content: String,
    pub proxied: bool,
    pub ttl: u32,
}

impl From<&CfRecord> for RecordSnapshot {
    fn from(record: &CfRecord) -> Self {
        Self {
            id: record.id.clone(),
            name: record.name.clone(),
            content: record.content.clone(),
            proxied: record.proxied,
            ttl: record.ttl,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsChange {
    pub id: String,
    pub domain_id: String,
    pub domain: String,
    pub zone_id: String,
    pub zone_name: String,
    pub record_name: String,
    pub fqdn: String,
    pub before: Vec<RecordSnapshot>,
    pub after: Vec<RecordSnapshot>,
    pub new_ips: Vec<String>,
    pub operator: String,
    pub trigger: String,
    pub status: String,
    pub message: String,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub rolled_back: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct DnsDomainStatus {
    pub id: String,
    pub domain: String,
    pub group: String,
    pub enabled: bool,
    pub auto_dns: bool,
    pub record_count: usize,
    pub source_domain_id: Option<String>,
    pub zone_id: Option<String>,
    pub zone_name: Option<String>,
    pub record_name: String,
    pub fqdn: String,
    pub current_ips: Vec<String>,
    pub proxied: bool,
    pub updated_at: Option<DateTime<Utc>>,
    /// ok / empty / no_zone / no_token / error
    pub status: String,
    pub message: Option<String>,
    pub last_best_ip: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsUpdateResult {
    pub change_id: String,
    pub domain: String,
    pub fqdn: String,
    pub ips: Vec<String>,
    pub changed: usize,
    pub secondary_checked: bool,
    pub message: String,
}

pub struct DnsService {
    config: ConfigManager,
    logs: Arc<LogStore>,
    http: reqwest::Client,
    history_path: PathBuf,
    changes: RwLock<Vec<DnsChange>>,
    cache: RwLock<HashMap<String, DnsDomainStatus>>,
}

impl DnsService {
    pub async fn new(config: ConfigManager, logs: Arc<LogStore>) -> Arc<Self> {
        let history_path = config.data_dir().join("dns_history.json");
        let changes = if history_path.exists() {
            tokio::fs::read_to_string(&history_path)
                .await
                .ok()
                .and_then(|text| serde_json::from_str::<Vec<DnsChange>>(&text).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let http = reqwest::Client::builder()
            .user_agent("cf-tunnel-optimizer/1.0")
            .timeout(Duration::from_secs(12))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            config,
            logs,
            http,
            history_path,
            changes: RwLock::new(changes),
            cache: RwLock::new(HashMap::new()),
        })
    }

    async fn client(&self) -> AppResult<CfClient> {
        Ok(CfClient::new(self.config.cf_token().await?))
    }

    /// 仅使用传入的 Token 做一次鉴权验证（保存前调用）。
    pub async fn test_token(token: &str) -> AppResult<String> {
        let client = CfClient::new(token.trim().to_string());
        let status = client.verify_token().await?;
        if status != "active" {
            return Err(AppError::bad_request(format!(
                "Token 状态为 {status}，请确认是否为有效的 API Token"
            )));
        }
        Ok(status)
    }

    pub async fn sync_zones(&self, operator: &str) -> AppResult<Vec<ZoneConfig>> {
        let client = self.client().await?;
        let status = client.verify_token().await?;
        if status != "active" {
            return Err(AppError::bad_request(format!(
                "Cloudflare Token 状态异常：{status}"
            )));
        }
        let zones = client.list_all_zones().await?;
        let cfg = self.config.snapshot().await;
        let existing: HashMap<String, bool> = cfg
            .cloudflare
            .zones
            .iter()
            .map(|z| (z.id.clone(), z.enabled))
            .collect();
        let now = Utc::now();
        let mapped: Vec<ZoneConfig> = zones
            .into_iter()
            .map(|z| ZoneConfig {
                enabled: existing.get(&z.id).copied().unwrap_or(true),
                id: z.id,
                name: z.name,
                status: if z.status.is_empty() {
                    "active".to_string()
                } else {
                    z.status
                },
                synced_at: Some(now),
            })
            .collect();
        let count = mapped.len();
        self.config
            .mutate(|cfg| cfg.cloudflare.zones = mapped.clone())
            .await?;
        self.logs.info(
            "dns",
            format!("{operator} 同步 Cloudflare 域名成功，共 {count} 个 Zone"),
        );
        Ok(mapped)
    }

    pub async fn status_list(&self) -> Vec<DnsDomainStatus> {
        let cfg = self.config.snapshot().await;
        let client = if cfg.cloudflare.api_token_enc.is_empty() {
            None
        } else {
            self.client().await.ok()
        };
        let cached = self.cache.read().await.clone();
        let mut out = Vec::new();

        for domain in &cfg.domains {
            let mut status = self.base_status(&cfg, domain);
            if status.zone_id.is_none() {
                status.status = "no_zone".to_string();
                status.message = Some("未匹配到 Cloudflare Zone，请先同步域名".to_string());
                out.push(status);
                continue;
            }
            let Some(client) = &client else {
                status.status = "no_token".to_string();
                status.message = Some("尚未配置 Cloudflare API Token".to_string());
                if let Some(old) = cached.get(&domain.id) {
                    status.current_ips = old.current_ips.clone();
                }
                out.push(status);
                continue;
            };
            let zone_id = status.zone_id.clone().unwrap_or_default();
            match list_records_retry(client, &zone_id, &status.fqdn, 2).await {
                Ok(records) if !records.is_empty() => {
                    status.current_ips = records.iter().map(|r| r.content.clone()).collect();
                    status.proxied = records.iter().all(|r| r.proxied);
                    status.updated_at = records.iter().filter_map(|r| r.modified_on).max();
                    if records.len() < status.record_count {
                        status.status = "partial".to_string();
                        status.message = Some(format!(
                            "仅有 {} / {} 条 A 记录，可手动更新补齐",
                            records.len(),
                            status.record_count
                        ));
                    } else {
                        status.status = "ok".to_string();
                        status.message = Some(format!("{} 条 A 记录", records.len()));
                    }
                }
                Ok(_) => {
                    status.status = "empty".to_string();
                    status.message = Some("尚无 A 记录，触发更新后将自动创建".to_string());
                }
                Err(err) => {
                    status.status = "error".to_string();
                    status.message = Some(err.to_string());
                    if let Some(old) = cached.get(&domain.id) {
                        status.current_ips = old.current_ips.clone();
                        status.updated_at = old.updated_at;
                    }
                }
            }
            out.push(status);
        }

        {
            let mut cache = self.cache.write().await;
            for status in &out {
                cache.insert(status.id.clone(), status.clone());
            }
        }
        out
    }

    fn base_status(&self, cfg: &AppConfig, domain: &DomainConfig) -> DnsDomainStatus {
        let zone = domain
            .zone_id(&cfg)
            .and_then(|id| cfg.cloudflare.zones.iter().find(|z| z.id == id).cloned());
        let record_name = domain.record_name(cfg);
        let zone_name = zone.as_ref().map(|z| z.name.clone());
        let fqdn = match (&zone_name, record_name.as_str()) {
            (Some(z), "@") => z.clone(),
            (Some(z), name) => format!("{name}.{z}"),
            (None, _) => domain.domain.clone(),
        };
        DnsDomainStatus {
            id: domain.id.clone(),
            domain: domain.domain.clone(),
            group: domain.group.clone(),
            enabled: domain.enabled,
            auto_dns: domain.auto_dns,
            record_count: domain
                .record_count
                .unwrap_or(cfg.dns.record_count)
                .clamp(1, 10),
            source_domain_id: domain
                .source_domain_id
                .clone()
                .filter(|value| !value.trim().is_empty()),
            zone_id: zone.as_ref().map(|z| z.id.clone()),
            zone_name,
            record_name,
            fqdn,
            current_ips: Vec::new(),
            proxied: false,
            updated_at: None,
            status: "unknown".to_string(),
            message: None,
            last_best_ip: domain.last_best_ip.clone(),
        }
    }

    /// 更新指定域名的 A 记录。`ips` 为按优先级排序的最优 IP。
    pub async fn update_domain(
        &self,
        domain_id: &str,
        ips: Vec<String>,
        operator: &str,
        trigger: &str,
        force: bool,
    ) -> AppResult<DnsUpdateResult> {
        let cfg = self.config.snapshot().await;
        if !cfg.dns.enabled {
            return Err(AppError::bad_request("DNS 自动更新模块已停用"));
        }
        let domain = cfg
            .find_domain(domain_id)
            .cloned()
            .ok_or_else(|| AppError::not_found("域名不存在"))?;
        if !domain.enabled {
            return Err(AppError::bad_request("域名已停用，无法更新解析"));
        }
        let zone_id = domain
            .zone_id(&cfg)
            .ok_or_else(|| AppError::bad_request("域名未匹配到 Cloudflare Zone，请先同步域名"))?;
        let zone = cfg
            .cloudflare
            .zones
            .iter()
            .find(|z| z.id == zone_id)
            .cloned()
            .ok_or_else(|| AppError::bad_request("Zone 不存在，请重新同步 Cloudflare 域名"))?;
        let record_name = domain.record_name(&cfg);
        let fqdn = if record_name == "@" {
            zone.name.clone()
        } else {
            format!("{}.{}", record_name, zone.name)
        };

        let mut targets: Vec<String> = Vec::new();
        for ip in ips {
            let trimmed = ip.trim().to_string();
            if trimmed.parse::<std::net::IpAddr>().is_err() {
                return Err(AppError::bad_request(format!("非法 IP：{trimmed}")));
            }
            if !targets.contains(&trimmed) {
                targets.push(trimmed);
            }
        }
        if targets.is_empty() {
            return Err(AppError::bad_request("没有可写入的 IP"));
        }
        let target_count = domain
            .record_count
            .unwrap_or(cfg.dns.record_count)
            .clamp(1, 10)
            .min(targets.len());
        targets.truncate(target_count);

        let client = self.client().await?;
        let retries = cfg.dns.retry_times.clamp(1, 5);
        let existing = list_records_retry(&client, &zone.id, &fqdn, retries).await?;
        let before: Vec<RecordSnapshot> = existing.iter().map(RecordSnapshot::from).collect();
        let before_ips: Vec<String> = existing.iter().map(|r| r.content.clone()).collect();
        let changed = ip_diff_count(&before_ips, &targets);

        // 大面积变更二次校验，避免测速异常导致解析错乱。
        let mut secondary_checked = false;
        if !force && changed > cfg.dns.change_threshold {
            self.logs.warn(
                "dns",
                format!(
                    "{fqdn} 本次变更 {changed} 个 IP，超过阈值 {}，开始二次连通性校验",
                    cfg.dns.change_threshold
                ),
            );
            let bad = validator::probe_ips(&targets, cfg.speedtest.probe_port).await;
            if !bad.is_empty() {
                let msg = format!(
                    "IP 变更 {changed} 个超过阈值，二次校验失败：{} 不可达。如确认无误可强制更新。",
                    bad.join(", ")
                );
                self.logs.error("dns", msg.clone());
                return Err(AppError::bad_request(msg));
            }
            secondary_checked = true;
            self.logs.info(
                "dns",
                format!("{fqdn} 二次校验通过，允许写入 {} 个 IP", targets.len()),
            );
        }

        let mut applied: Vec<RecordSnapshot> = Vec::new();
        let apply_result: AppResult<()> = async {
            for (index, ip) in targets.iter().enumerate() {
                if let Some(record) = existing.get(index) {
                    let updated = patch_retry(
                        &client,
                        &zone.id,
                        &record.id,
                        ip,
                        true,
                        cfg.dns.ttl,
                        retries,
                    )
                    .await?;
                    applied.push(RecordSnapshot::from(&updated));
                } else {
                    let created =
                        create_retry(&client, &zone.id, &fqdn, ip, true, cfg.dns.ttl, retries)
                            .await?;
                    applied.push(RecordSnapshot::from(&created));
                }
            }
            // 超出本轮记录数量的旧 A 记录必须删除，避免 DNS 轮询继续返回过期 IP。
            for record in existing.iter().skip(target_count) {
                delete_retry(&client, &zone.id, &record.id, retries).await?;
            }
            Ok(())
        }
        .await;

        if let Err(err) = apply_result {
            let _ = restore_snapshot(&client, &zone.id, &fqdn, &before, &applied).await;
            let message = format!("解析更新失败：{err}；已尝试恢复旧解析");
            self.logs.error("dns", format!("{fqdn} {message}"));
            self.push_change(DnsChange {
                id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id()),
                domain_id: domain.id.clone(),
                domain: domain.domain.clone(),
                zone_id: zone.id.clone(),
                zone_name: zone.name.clone(),
                record_name: record_name.clone(),
                fqdn: fqdn.clone(),
                before,
                after: Vec::new(),
                new_ips: targets.clone(),
                operator: operator.to_string(),
                trigger: trigger.to_string(),
                status: "failed".to_string(),
                message: message.clone(),
                created_at: Utc::now(),
                rolled_back: false,
            })
            .await;
            return Err(AppError::upstream(message));
        }

        let validation =
            match validator::verify_records(&client, &self.http, &zone.id, &fqdn, &targets).await {
                Ok(result) => result,
                Err(err) => {
                    let _ = restore_snapshot(&client, &zone.id, &fqdn, &before, &applied).await;
                    let message = format!("解析写入后回读失败：{err}；已尝试恢复旧解析");
                    self.logs.error("dns", format!("{fqdn} {message}"));
                    self.push_change(DnsChange {
                        id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id()),
                        domain_id: domain.id.clone(),
                        domain: domain.domain.clone(),
                        zone_id: zone.id.clone(),
                        zone_name: zone.name.clone(),
                        record_name: record_name.clone(),
                        fqdn: fqdn.clone(),
                        before,
                        after: Vec::new(),
                        new_ips: targets.clone(),
                        operator: operator.to_string(),
                        trigger: trigger.to_string(),
                        status: "failed".to_string(),
                        message: message.clone(),
                        created_at: Utc::now(),
                        rolled_back: false,
                    })
                    .await;
                    return Err(AppError::upstream(message));
                }
            };
        if !validation.ok {
            let _ = restore_snapshot(&client, &zone.id, &fqdn, &before, &applied).await;
            let message = format!(
                "解析回读校验未通过：{}；已尝试恢复旧解析",
                validation.message
            );
            self.logs.error("dns", format!("{fqdn} {message}"));
            self.push_change(DnsChange {
                id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id()),
                domain_id: domain.id.clone(),
                domain: domain.domain.clone(),
                zone_id: zone.id.clone(),
                zone_name: zone.name.clone(),
                record_name: record_name.clone(),
                fqdn: fqdn.clone(),
                before,
                after: Vec::new(),
                new_ips: targets.clone(),
                operator: operator.to_string(),
                trigger: trigger.to_string(),
                status: "failed".to_string(),
                message: message.clone(),
                created_at: Utc::now(),
                rolled_back: false,
            })
            .await;
            return Err(AppError::upstream(message));
        }
        let after_records = list_records_retry(&client, &zone.id, &fqdn, retries).await?;
        let after: Vec<RecordSnapshot> = after_records.iter().map(RecordSnapshot::from).collect();

        let change_id = format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id());
        let message = validation.message.clone();
        self.push_change(DnsChange {
            id: change_id.clone(),
            domain_id: domain.id.clone(),
            domain: domain.domain.clone(),
            zone_id: zone.id.clone(),
            zone_name: zone.name.clone(),
            record_name: record_name.clone(),
            fqdn: fqdn.clone(),
            before,
            after,
            new_ips: targets.clone(),
            operator: operator.to_string(),
            trigger: trigger.to_string(),
            status: "success".to_string(),
            message: message.clone(),
            created_at: Utc::now(),
            rolled_back: false,
        })
        .await;

        self.logs.info(
            "dns",
            format!(
                "{operator} 更新 {fqdn} 解析成功：{}；变更 {changed} 个 IP",
                targets.join(", ")
            ),
        );

        {
            let mut cache = self.cache.write().await;
            cache.insert(
                domain.id.clone(),
                DnsDomainStatus {
                    current_ips: targets.clone(),
                    proxied: true,
                    updated_at: Some(Utc::now()),
                    status: "ok".to_string(),
                    message: Some(message.clone()),
                    ..self.base_status(&cfg, &domain)
                },
            );
        }

        Ok(DnsUpdateResult {
            change_id,
            domain: domain.domain,
            fqdn,
            ips: targets,
            changed,
            secondary_checked,
            message,
        })
    }

    pub async fn history(&self, limit: usize) -> Vec<DnsChange> {
        self.changes
            .read()
            .await
            .iter()
            .take(limit.max(1))
            .cloned()
            .collect()
    }

    pub async fn cached_status(&self) -> Vec<DnsDomainStatus> {
        self.cache.read().await.values().cloned().collect()
    }

    async fn push_change(&self, change: DnsChange) {
        let mut changes = self.changes.write().await;
        changes.insert(0, change);
        changes.truncate(200);
        if let Ok(bytes) = serde_json::to_vec_pretty(&*changes) {
            if let Err(err) = atomic_write(&self.history_path, &bytes).await {
                self.logs
                    .error("dns", format!("DNS 变更历史保存失败：{err}"));
            }
        }
    }

    /// 回滚指定变更。
    pub async fn rollback(&self, change_id: &str, operator: &str) -> AppResult<String> {
        let change = {
            let changes = self.changes.read().await;
            changes
                .iter()
                .find(|c| c.id == change_id)
                .cloned()
                .ok_or_else(|| AppError::not_found("变更记录不存在"))?
        };
        if change.status != "success" {
            return Err(AppError::bad_request("仅能回滚成功的变更记录"));
        }
        if change.rolled_back {
            return Err(AppError::bad_request("该变更已经回滚过"));
        }

        let cfg = self.config.snapshot().await;
        let client = self.client().await?;
        let retries = cfg.dns.retry_times.clamp(1, 5);
        let current = list_records_retry(&client, &change.zone_id, &change.fqdn, retries).await?;
        let current_snapshots: Vec<RecordSnapshot> =
            current.iter().map(RecordSnapshot::from).collect();

        for before in &change.before {
            if current.iter().any(|r| r.id == before.id) {
                patch_retry(
                    &client,
                    &change.zone_id,
                    &before.id,
                    &before.content,
                    true,
                    before.ttl,
                    retries,
                )
                .await?;
            } else {
                create_retry(
                    &client,
                    &change.zone_id,
                    &change.fqdn,
                    &before.content,
                    true,
                    before.ttl,
                    retries,
                )
                .await?;
            }
        }
        // 删除本次变更新建、且回滚前仍存在的记录。
        let before_ids: HashSet<&str> = change.before.iter().map(|r| r.id.as_str()).collect();
        for after in &change.after {
            if !before_ids.contains(after.id.as_str()) && current.iter().any(|r| r.id == after.id) {
                let _ = client.delete_record(&change.zone_id, &after.id).await;
            }
        }

        let restored = list_records_retry(&client, &change.zone_id, &change.fqdn, retries).await?;
        let after: Vec<RecordSnapshot> = restored.iter().map(RecordSnapshot::from).collect();
        let expected: Vec<String> = change.before.iter().map(|r| r.content.clone()).collect();
        let validation = validator::verify_records(
            &client,
            &self.http,
            &change.zone_id,
            &change.fqdn,
            &expected,
        )
        .await?;
        if !validation.ok {
            return Err(AppError::upstream(format!(
                "回滚后校验未通过：{}",
                validation.message
            )));
        }

        {
            let mut changes = self.changes.write().await;
            if let Some(original) = changes.iter_mut().find(|c| c.id == change_id) {
                original.rolled_back = true;
                original.message = format!("{}；已于 {} 回滚", original.message, Utc::now());
            }
            let rollback_change = DnsChange {
                id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id()),
                domain_id: change.domain_id.clone(),
                domain: change.domain.clone(),
                zone_id: change.zone_id.clone(),
                zone_name: change.zone_name.clone(),
                record_name: change.record_name.clone(),
                fqdn: change.fqdn.clone(),
                before: current_snapshots,
                after,
                new_ips: expected,
                operator: operator.to_string(),
                trigger: "rollback".to_string(),
                status: "success".to_string(),
                message: format!("回滚变更 {}", change.id),
                created_at: Utc::now(),
                rolled_back: false,
            };
            changes.insert(0, rollback_change);
            changes.truncate(200);
            if let Ok(bytes) = serde_json::to_vec_pretty(&*changes) {
                let _ = atomic_write(&self.history_path, &bytes).await;
            }
        }

        self.logs.info(
            "dns",
            format!(
                "{operator} 将 {} 回滚至变更 {} 之前的解析",
                change.fqdn, change.id
            ),
        );
        Ok(format!("已回滚 {} 的解析配置", change.fqdn))
    }
}

async fn list_records_retry(
    client: &CfClient,
    zone_id: &str,
    fqdn: &str,
    retries: u32,
) -> AppResult<Vec<CfRecord>> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client.list_a_records(zone_id, fqdn).await {
            Ok(records) => return Ok(records),
            Err(err) => {
                last = Some(err);
                tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
            }
        }
    }
    Err(last.unwrap_or_else(|| AppError::upstream("Cloudflare 记录查询失败")))
}

async fn patch_retry(
    client: &CfClient,
    zone_id: &str,
    record_id: &str,
    ip: &str,
    proxied: bool,
    ttl: u32,
    retries: u32,
) -> AppResult<CfRecord> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client
            .patch_a_record(zone_id, record_id, ip, proxied, ttl)
            .await
        {
            Ok(record) => return Ok(record),
            Err(err) => {
                last = Some(err);
                tokio::time::sleep(Duration::from_millis(500 * (attempt as u64 + 1))).await;
            }
        }
    }
    Err(last.unwrap_or_else(|| AppError::upstream("Cloudflare 记录更新失败")))
}

async fn create_retry(
    client: &CfClient,
    zone_id: &str,
    fqdn: &str,
    ip: &str,
    proxied: bool,
    ttl: u32,
    retries: u32,
) -> AppResult<CfRecord> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client
            .create_a_record(zone_id, fqdn, ip, proxied, ttl)
            .await
        {
            Ok(record) => return Ok(record),
            Err(err) => {
                last = Some(err);
                tokio::time::sleep(Duration::from_millis(500 * (attempt as u64 + 1))).await;
            }
        }
    }
    Err(last.unwrap_or_else(|| AppError::upstream("Cloudflare 记录创建失败")))
}

async fn delete_retry(
    client: &CfClient,
    zone_id: &str,
    record_id: &str,
    retries: u32,
) -> AppResult<()> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client.delete_record(zone_id, record_id).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                last = Some(err);
                tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
            }
        }
    }
    Err(last.unwrap_or_else(|| AppError::upstream("Cloudflare 记录删除失败")))
}

/// 失败时尽量恢复旧记录：已有记录改回原值，已删除的旧记录重新创建，新建记录删除。
async fn restore_snapshot(
    client: &CfClient,
    zone_id: &str,
    fqdn: &str,
    before: &[RecordSnapshot],
    applied: &[RecordSnapshot],
) -> AppResult<()> {
    let current = list_records_retry(client, zone_id, fqdn, 2).await.ok();
    let before_ids: HashSet<&str> = before.iter().map(|r| r.id.as_str()).collect();
    for record in before {
        let exists = current
            .as_ref()
            .map(|records| records.iter().any(|r| r.id == record.id))
            .unwrap_or(true);
        if exists {
            let _ = patch_retry(
                client,
                zone_id,
                &record.id,
                &record.content,
                true,
                record.ttl,
                2,
            )
            .await;
        } else {
            let _ = create_retry(client, zone_id, fqdn, &record.content, true, record.ttl, 2).await;
        }
    }
    for record in applied {
        if !before_ids.contains(record.id.as_str()) {
            let _ = client.delete_record(zone_id, &record.id).await;
        }
    }
    Ok(())
}
