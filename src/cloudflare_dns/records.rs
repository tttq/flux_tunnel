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
    /// A / AAAA / CNAME / TXT；旧历史缺省时按 A 兼容。
    #[serde(default)]
    pub record_type: String,
    #[serde(default)]
    pub comment: Option<String>,
}

impl From<&CfRecord> for RecordSnapshot {
    fn from(record: &CfRecord) -> Self {
        Self {
            id: record.id.clone(),
            name: record.name.clone(),
            content: record.content.clone(),
            proxied: record.proxied,
            ttl: record.ttl,
            record_type: if record.record_type.trim().is_empty() {
                "A".to_string()
            } else {
                record.record_type.clone()
            },
            comment: record.comment.clone(),
        }
    }
}

impl RecordSnapshot {
    pub fn kind(&self) -> &str {
        if self.record_type.trim().is_empty() {
            "A"
        } else {
            self.record_type.as_str()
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

impl DnsChange {
    /// SaaS 证书验证写入的 TXT 值不在 DNS 历史接口中回传。
    pub fn sanitized(&self) -> Self {
        if !self.trigger.starts_with("saas") {
            return self.clone();
        }
        let mut out = self.clone();
        out.new_ips = out.new_ips.iter().map(|_| "***".to_string()).collect();
        for records in [&mut out.before, &mut out.after] {
            for record in records {
                if record.kind().eq_ignore_ascii_case("TXT") {
                    record.content = "***".to_string();
                }
            }
        }
        out
    }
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
    /// 主机名已被 CNAME 占用时跳过 A 记录写入：这不是失败，不需要回滚或告警。
    pub skipped: bool,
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
            .user_agent("flux_tunnel/1.0")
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

    pub(crate) async fn client(&self) -> AppResult<CfClient> {
        Ok(CfClient::new(self.config.cf_token().await?))
    }

    async fn client_with_token(&self, token: Option<&str>) -> AppResult<CfClient> {
        match token {
            Some(token) if !token.trim().is_empty() => Ok(CfClient::new(token.trim().to_string())),
            _ => self.client().await,
        }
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
            match list_typed_records_retry(client, &zone_id, None, &status.fqdn, 2).await {
                Ok(records) => {
                    // CNAME 与 A 记录互斥；主机名一旦被 CNAME 占用（例如 Tunnel
                    // 路由写入的 `<tunnel>.cfargotunnel.com`），A 记录更新必须跳过，
                    // 否则 Cloudflare 会直接拒绝创建 A 记录并返回 code 81054。
                    if let Some(cname) = records
                        .iter()
                        .find(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
                    {
                        status.proxied = cname.proxied;
                        status.updated_at = cname.modified_on;
                        status.status = "cname".to_string();
                        let target = cname.content.trim();
                        let tunnel_managed =
                            target.to_ascii_lowercase().ends_with(".cfargotunnel.com");
                        status.message = Some(if tunnel_managed {
                            format!("CNAME → {target}（Tunnel 路由托管，不参与 A 记录更新）")
                        } else {
                            format!("CNAME → {target}（与 A 记录互斥，A 记录更新已跳过）")
                        });
                        out.push(status);
                        continue;
                    }
                    let a_records: Vec<&CfRecord> = records
                        .iter()
                        .filter(|record| record.record_type.eq_ignore_ascii_case("A"))
                        .collect();
                    if !a_records.is_empty() {
                        status.current_ips = a_records.iter().map(|r| r.content.clone()).collect();
                        status.proxied = a_records.iter().all(|r| r.proxied);
                        status.updated_at = a_records.iter().filter_map(|r| r.modified_on).max();
                        if a_records.len() < status.record_count {
                            status.status = "partial".to_string();
                            status.message = Some(format!(
                                "仅有 {} / {} 条 A 记录，可手动更新补齐",
                                a_records.len(),
                                status.record_count
                            ));
                        } else {
                            status.status = "ok".to_string();
                            status.message = Some(format!("{} 条 A 记录", a_records.len()));
                        }
                    } else {
                        status.status = "empty".to_string();
                        status.message = Some("尚无 A 记录，触发更新后将自动创建".to_string());
                    }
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
        let all_records = list_typed_records_retry(&client, &zone.id, None, &fqdn, retries).await?;
        // 同一主机名上 CNAME 与 A 记录不能共存。常见场景是 Tunnel 路由已经把该
        // 主机名写成 Proxied CNAME（→ <tunnel>.cfargotunnel.com），此时再创建 A
        // 记录会被 Cloudflare 拒绝（HTTP 400 / code 81054）。这里先识别并跳过，
        // 绝不能为了写入 A 记录而删除隧道依赖的 CNAME。
        if let Some(cname) = all_records
            .iter()
            .find(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
        {
            let target = cname.content.trim().to_string();
            let tunnel_managed = target.to_ascii_lowercase().ends_with(".cfargotunnel.com");
            let message = if tunnel_managed {
                format!(
                    "{fqdn} 由 Tunnel 路由以 CNAME 托管（→ {target}），A 记录更新已跳过；如需改为 A 记录，请先在「内网穿透」删除对应路由的 DNS"
                )
            } else {
                format!(
                    "{fqdn} 已存在 CNAME 记录（→ {target}），Cloudflare 不允许同一主机名同时存在 A 记录，本次更新已跳过；请先在 Cloudflare 处理该 CNAME"
                )
            };
            self.logs.info(
                "dns",
                format!("{operator} 更新 {fqdn} 解析已跳过：{message}"),
            );
            return Ok(DnsUpdateResult {
                change_id: String::new(),
                domain: domain.domain.clone(),
                fqdn,
                ips: Vec::new(),
                changed: 0,
                secondary_checked: false,
                skipped: true,
                message,
            });
        }
        let existing: Vec<CfRecord> = all_records
            .into_iter()
            .filter(|record| record.record_type.eq_ignore_ascii_case("A"))
            .collect();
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
                        "A",
                        ip,
                        true,
                        cfg.dns.ttl,
                        retries,
                    )
                    .await?;
                    applied.push(RecordSnapshot::from(&updated));
                } else {
                    let created = create_retry(
                        &client,
                        &zone.id,
                        &fqdn,
                        "A",
                        ip,
                        true,
                        cfg.dns.ttl,
                        retries,
                    )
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
            let raw = err.to_string();
            let cname_conflict = raw.contains("81054")
                || raw.contains("A CNAME record with that host")
                || raw.contains("CNAME record with that host already exists");
            let _ = restore_snapshot(&client, &zone.id, &fqdn, &before, &applied).await;
            if cname_conflict {
                // 预检之后仍被并发写入 CNAME：同样按“跳过”处理，避免把一条可
                // 预期的 DNS 规则冲突当成上游故障反复告警。
                let target = list_typed_records_retry(&client, &zone.id, None, &fqdn, 1)
                    .await
                    .ok()
                    .and_then(|records| {
                        records
                            .into_iter()
                            .find(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
                    })
                    .map(|record| record.content);
                let message = match target {
                    Some(target) => format!(
                        "{fqdn} 已存在 CNAME 记录（→ {target}），Cloudflare 不允许同一主机名同时存在 A 记录，本次写入已回滚"
                    ),
                    None => format!(
                        "{fqdn} 存在同名 CNAME 记录，Cloudflare 不允许同一主机名同时存在 A 记录，本次写入已回滚"
                    ),
                };
                self.logs.warn("dns", message.clone());
                return Ok(DnsUpdateResult {
                    change_id: String::new(),
                    domain: domain.domain.clone(),
                    fqdn,
                    ips: Vec::new(),
                    changed: 0,
                    secondary_checked: false,
                    skipped: true,
                    message,
                });
            }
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
            skipped: false,
            message,
        })
    }

    /// 读取某主机名下的全部记录（用于 SaaS 预检 / 快照）。
    pub async fn list_record_snapshots(
        &self,
        token: Option<&str>,
        zone_id: &str,
        fqdn: &str,
    ) -> AppResult<Vec<RecordSnapshot>> {
        let client = self.client_with_token(token).await?;
        let records = list_typed_records_retry(&client, zone_id, None, fqdn, 2).await?;
        Ok(records.iter().map(RecordSnapshot::from).collect())
    }

    /// 确保一组记录精确等于目标值，供 SaaS 回退源 / 加速入口 / 访问域名使用。
    ///
    /// - A / AAAA：按顺序 patch、create、delete，结果与 `values` 完全一致；
    /// - CNAME：只保留一条，并清理同名 A / AAAA（Cloudflare 不允许共存）；
    /// - TXT：只确保目标值存在，不删除同名其他 TXT，避免破坏其他验证。
    #[allow(dead_code)]
    pub async fn ensure_records(
        &self,
        zone_id: &str,
        fqdn: &str,
        record_type: &str,
        values: &[String],
        proxied: bool,
        ttl: u32,
        allow_cf_ip_content: bool,
        operator: &str,
        trigger: &str,
    ) -> AppResult<DnsUpdateResult> {
        self.ensure_records_with_token(
            None,
            zone_id,
            fqdn,
            record_type,
            values,
            proxied,
            ttl,
            allow_cf_ip_content,
            operator,
            trigger,
        )
        .await
    }

    /// 为一跳 Tunnel 公网主机名确保 Proxied CNAME → `<tunnel_id>.cfargotunnel.com`。
    ///
    /// 新增应用路由时必须同步写入这条记录，否则 ingress 虽然存在，公网 DNS 仍然
    /// 指向旧地址或根本没有记录，表现为“路由已添加但穿透不生效”。
    pub async fn ensure_tunnel_cname(
        &self,
        hostname: &str,
        tunnel_id: &str,
        operator: &str,
    ) -> AppResult<DnsUpdateResult> {
        let raw = hostname.trim().trim_end_matches('.');
        let (wildcard, base) = match raw.strip_prefix("*.") {
            Some(base) => (true, base),
            None => (false, raw),
        };
        let base = crate::common::utils::normalize_domain(base)?;
        let hostname = if wildcard {
            format!("*.{base}")
        } else {
            base.clone()
        };
        let tunnel_id = tunnel_id.trim();
        if tunnel_id.is_empty() {
            return Err(AppError::bad_request("Tunnel ID 为空，无法写入 CNAME"));
        }
        let mut cfg = self.config.snapshot().await;
        let mut zone = cfg.zone_for_domain(&base).cloned();
        if zone.is_none() {
            // 域名可能刚在 Cloudflare 新增，但本地 Zone 列表尚未同步；这里自动刷新一次。
            let _ = self.sync_zones(operator).await?;
            cfg = self.config.snapshot().await;
            zone = cfg.zone_for_domain(&base).cloned();
        }
        let zone = zone.ok_or_else(|| {
            AppError::bad_request(format!(
                "无法为 {hostname} 找到 Cloudflare Zone。请先到 DNS 页面同步域名，或确认 API Token 有 Zone:Read 权限"
            ))
        })?;
        let target = format!("{tunnel_id}.cfargotunnel.com");
        self.ensure_records(
            &zone.id,
            &hostname,
            "CNAME",
            std::slice::from_ref(&target),
            true,
            1,
            false,
            operator,
            "tunnel-route",
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn ensure_records_with_token(
        &self,
        token: Option<&str>,
        zone_id: &str,
        fqdn: &str,
        record_type: &str,
        values: &[String],
        proxied: bool,
        ttl: u32,
        allow_cf_ip_content: bool,
        operator: &str,
        trigger: &str,
    ) -> AppResult<DnsUpdateResult> {
        let cfg = self.config.snapshot().await;
        let record_type = record_type.trim().to_ascii_uppercase();
        if !matches!(record_type.as_str(), "A" | "AAAA" | "CNAME" | "TXT") {
            return Err(AppError::bad_request(format!(
                "不支持的记录类型：{record_type}"
            )));
        }
        let mut targets: Vec<String> = Vec::new();
        for value in values {
            let value = value.trim().to_string();
            if value.is_empty() || targets.contains(&value) {
                continue;
            }
            targets.push(value);
        }
        if targets.is_empty() {
            return Err(AppError::bad_request("没有可写入的记录值"));
        }
        match record_type.as_str() {
            "A" | "AAAA" => {
                for value in &targets {
                    let ip = value.parse::<std::net::IpAddr>().map_err(|_| {
                        AppError::bad_request(format!("{record_type} 记录值不是合法 IP：{value}"))
                    })?;
                    if record_type == "A" && !ip.is_ipv4() {
                        return Err(AppError::bad_request(format!("A 记录只接受 IPv4：{value}")));
                    }
                    if record_type == "AAAA" && !ip.is_ipv6() {
                        return Err(AppError::bad_request(format!(
                            "AAAA 记录只接受 IPv6：{value}"
                        )));
                    }
                    if !allow_cf_ip_content && crate::speedtest::resolver::is_cloudflare_ip(&ip) {
                        return Err(AppError::bad_request(format!(
                            "检测到 Cloudflare 边缘 IP {value}：普通 A 记录不允许写入该地址，只有 SaaS 加速入口可显式允许"
                        )));
                    }
                }
            }
            "CNAME" => {
                if targets.len() != 1 {
                    return Err(AppError::bad_request("CNAME 只能有一个目标"));
                }
                validate_cname_target(&targets[0])?;
            }
            _ => {}
        }

        let client = self.client_with_token(token).await?;
        let retries = cfg.dns.retry_times.clamp(1, 5);
        let existing_all = list_typed_records_retry(&client, zone_id, None, fqdn, retries).await?;
        let before: Vec<RecordSnapshot> = existing_all.iter().map(RecordSnapshot::from).collect();
        let same_type: Vec<CfRecord> = existing_all
            .iter()
            .filter(|record| record.record_type.eq_ignore_ascii_case(&record_type))
            .cloned()
            .collect();
        let changed = if record_type == "TXT" {
            targets
                .iter()
                .filter(|value| !same_type.iter().any(|record| &record.content == *value))
                .count()
        } else {
            let before_values: Vec<String> = same_type.iter().map(|r| r.content.clone()).collect();
            crate::common::utils::ip_diff_count(&before_values, &targets)
        };

        let mut applied: Vec<RecordSnapshot> = Vec::new();
        let apply_result: AppResult<()> = async {
            match record_type.as_str() {
                "TXT" => {
                    for value in &targets {
                        if same_type.iter().any(|record| &record.content == value) {
                            continue;
                        }
                        let created = create_typed_retry(
                            &client,
                            zone_id,
                            &record_type,
                            fqdn,
                            value,
                            false,
                            300,
                            retries,
                        )
                        .await?;
                        applied.push(RecordSnapshot::from(&created));
                    }
                }
                "CNAME" => {
                    // CNAME 与同名其他类型不能共存；MX/TXT 等不自动删除，直接阻止。
                    if let Some(conflict) = existing_all.iter().find(|record| {
                        !matches!(
                            record.record_type.to_ascii_uppercase().as_str(),
                            "A" | "AAAA" | "CNAME"
                        )
                    }) {
                        return Err(AppError::bad_request(format!(
                            "{fqdn} 存在 {} 记录，CNAME 无法与其共存，请先手工处理",
                            conflict.record_type
                        )));
                    }
                    for record in existing_all.iter().filter(|record| {
                        matches!(
                            record.record_type.to_ascii_uppercase().as_str(),
                            "A" | "AAAA"
                        )
                    }) {
                        delete_retry(&client, zone_id, &record.id, retries).await?;
                    }
                    if let Some(first) = same_type.first() {
                        if first.content == targets[0] && first.proxied == proxied {
                            applied.push(RecordSnapshot::from(first));
                        } else {
                            let updated = patch_typed_retry(
                                &client,
                                zone_id,
                                &first.id,
                                &record_type,
                                &targets[0],
                                proxied,
                                ttl,
                                retries,
                            )
                            .await?;
                            applied.push(RecordSnapshot::from(&updated));
                        }
                        for extra in same_type.iter().skip(1) {
                            delete_retry(&client, zone_id, &extra.id, retries).await?;
                        }
                    } else {
                        let created = create_typed_retry(
                            &client,
                            zone_id,
                            &record_type,
                            fqdn,
                            &targets[0],
                            proxied,
                            ttl,
                            retries,
                        )
                        .await?;
                        applied.push(RecordSnapshot::from(&created));
                    }
                }
                _ => {
                    // A / AAAA 与 CNAME 不能共存：切换到 A 模式时先删除旧 CNAME，
                    // 失败会由外层统一恢复快照。
                    for record in existing_all
                        .iter()
                        .filter(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
                    {
                        delete_retry(&client, zone_id, &record.id, retries).await?;
                    }
                    for (index, value) in targets.iter().enumerate() {
                        if let Some(record) = same_type.get(index) {
                            if record.content == *value && record.proxied == proxied {
                                applied.push(RecordSnapshot::from(record));
                            } else {
                                let updated = patch_typed_retry(
                                    &client,
                                    zone_id,
                                    &record.id,
                                    &record_type,
                                    value,
                                    proxied,
                                    ttl,
                                    retries,
                                )
                                .await?;
                                applied.push(RecordSnapshot::from(&updated));
                            }
                        } else {
                            let created = create_typed_retry(
                                &client,
                                zone_id,
                                &record_type,
                                fqdn,
                                value,
                                proxied,
                                ttl,
                                retries,
                            )
                            .await?;
                            applied.push(RecordSnapshot::from(&created));
                        }
                    }
                    for extra in same_type.iter().skip(targets.len()) {
                        delete_retry(&client, zone_id, &extra.id, retries).await?;
                    }
                }
            }
            Ok(())
        }
        .await;

        if let Err(err) = apply_result {
            let _ = self
                .restore_records_with_token(token, zone_id, fqdn, &before)
                .await;
            let message = format!("记录写入失败：{err}；已尝试恢复原记录");
            self.logs.error("dns", format!("{fqdn} {message}"));
            self.push_change(DnsChange {
                id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id()),
                domain_id: fqdn.to_string(),
                domain: fqdn.to_string(),
                zone_id: zone_id.to_string(),
                zone_name: zone_name_for(&cfg, zone_id),
                record_name: record_name_for(fqdn),
                fqdn: fqdn.to_string(),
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

        let after_records = list_typed_records_retry(&client, zone_id, None, fqdn, retries).await?;
        let after: Vec<RecordSnapshot> = after_records.iter().map(RecordSnapshot::from).collect();
        let verified = after_records
            .iter()
            .filter(|record| record.record_type.eq_ignore_ascii_case(&record_type))
            .map(|record| {
                (
                    record.content.clone(),
                    record.proxied,
                    record.record_type.clone(),
                )
            })
            .collect::<Vec<_>>();
        let ok = if record_type == "TXT" {
            targets
                .iter()
                .all(|value| verified.iter().any(|(content, _, _)| content == value))
        } else {
            targets.iter().all(|value| {
                verified.iter().any(|(content, record_proxied, _)| {
                    content == value && *record_proxied == proxied
                })
            })
        };
        if !ok {
            let _ = self
                .restore_records_with_token(token, zone_id, fqdn, &before)
                .await;
            let message = format!("{fqdn} 写入后回读校验未通过，已恢复原记录");
            self.logs.error("dns", message.clone());
            return Err(AppError::upstream(message));
        }

        let change_id = format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_id());
        let display_values = if record_type == "TXT" {
            "***（验证值已脱敏）".to_string()
        } else {
            targets.join(", ")
        };
        let message = format!(
            "{} 记录已确保为 {} 条目标值（{}）",
            record_type,
            targets.len(),
            if record_type == "TXT" {
                "TXT ensure 语义".to_string()
            } else {
                format!("proxied={proxied}")
            }
        );
        self.push_change(DnsChange {
            id: change_id.clone(),
            domain_id: fqdn.to_string(),
            domain: fqdn.to_string(),
            zone_id: zone_id.to_string(),
            zone_name: zone_name_for(&cfg, zone_id),
            record_name: record_name_for(fqdn),
            fqdn: fqdn.to_string(),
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
                "{operator} 写入 {fqdn} {} 记录：{}（{trigger}）",
                record_type, display_values
            ),
        );
        Ok(DnsUpdateResult {
            change_id,
            domain: fqdn.to_string(),
            fqdn: fqdn.to_string(),
            ips: targets,
            changed,
            secondary_checked: false,
            skipped: false,
            message,
        })
    }

    /// 将某主机名恢复为快照状态：存在的记录改回原值，缺失的重新创建，多余记录删除。
    pub async fn restore_records(
        &self,
        token: Option<&str>,
        zone_id: &str,
        fqdn: &str,
        snapshots: &[RecordSnapshot],
    ) -> AppResult<()> {
        self.restore_records_with_token(token, zone_id, fqdn, snapshots)
            .await
    }

    async fn restore_records_with_token(
        &self,
        token: Option<&str>,
        zone_id: &str,
        fqdn: &str,
        snapshots: &[RecordSnapshot],
    ) -> AppResult<()> {
        let client = self.client_with_token(token).await?;
        let current = list_typed_records_retry(&client, zone_id, None, fqdn, 2).await?;
        let mut keep: HashSet<String> = HashSet::new();
        for snapshot in snapshots {
            let record_type = snapshot.kind().to_ascii_uppercase();
            if let Some(record) = current.iter().find(|record| {
                record.id == snapshot.id
                    || (record.record_type.eq_ignore_ascii_case(&record_type)
                        && record.content == snapshot.content)
            }) {
                keep.insert(record.id.clone());
            }
        }

        // 先删除快照外的记录，再恢复目标记录。否则 CNAME 与 A/AAAA/TXT
        // 并存时，Cloudflare 会拒绝创建目标 CNAME，旧实现会静默留下半恢复状态。
        for record in &current {
            let kind = record.record_type.to_ascii_uppercase();
            if matches!(kind.as_str(), "A" | "AAAA" | "CNAME" | "TXT") && !keep.contains(&record.id)
            {
                if let Err(err) = delete_retry(&client, zone_id, &record.id, 2).await {
                    if !err.to_string().contains("HTTP 404") {
                        return Err(AppError::upstream(format!(
                            "恢复 {fqdn} 时删除多余 {} 记录失败：{err}",
                            record.record_type
                        )));
                    }
                }
            }
        }

        let mut live: Vec<CfRecord> = current
            .into_iter()
            .filter(|record| keep.contains(&record.id))
            .collect();
        for snapshot in snapshots {
            let record_type = snapshot.kind().to_ascii_uppercase();
            let existing_index = live.iter().position(|record| {
                record.id == snapshot.id
                    || (record.record_type.eq_ignore_ascii_case(&record_type)
                        && record.content == snapshot.content)
            });
            if let Some(index) = existing_index {
                let record = &live[index];
                let needs_patch = record.content != snapshot.content
                    || (record_type != "TXT" && record.proxied != snapshot.proxied);
                if needs_patch {
                    let updated = patch_typed_retry(
                        &client,
                        zone_id,
                        &record.id,
                        &record_type,
                        &snapshot.content,
                        snapshot.proxied,
                        snapshot.ttl,
                        2,
                    )
                    .await?;
                    live[index] = updated;
                }
            } else {
                let created = create_typed_retry(
                    &client,
                    zone_id,
                    &record_type,
                    fqdn,
                    &snapshot.content,
                    snapshot.proxied,
                    snapshot.ttl,
                    2,
                )
                .await?;
                live.push(created);
            }
        }

        // 回读确认目标记录确实存在，避免把“API 报错但被忽略”当成回滚成功。
        let final_records = list_typed_records_retry(&client, zone_id, None, fqdn, 2).await?;
        for snapshot in snapshots {
            let record_type = snapshot.kind().to_ascii_uppercase();
            let found = final_records.iter().any(|record| {
                record.record_type.eq_ignore_ascii_case(&record_type)
                    && record.content == snapshot.content
                    && (record_type == "TXT" || record.proxied == snapshot.proxied)
            });
            if !found {
                return Err(AppError::upstream(format!(
                    "恢复 {fqdn} 后回读缺少 {} 记录 {}",
                    record_type, snapshot.content
                )));
            }
        }
        Ok(())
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
        let current =
            list_typed_records_retry(&client, &change.zone_id, None, &change.fqdn, retries).await?;
        let current_snapshots: Vec<RecordSnapshot> =
            current.iter().map(RecordSnapshot::from).collect();

        for before in &change.before {
            if current.iter().any(|r| r.id == before.id) {
                patch_retry(
                    &client,
                    &change.zone_id,
                    &before.id,
                    before.kind(),
                    &before.content,
                    before.proxied,
                    before.ttl,
                    retries,
                )
                .await?;
            } else {
                create_retry(
                    &client,
                    &change.zone_id,
                    &change.fqdn,
                    before.kind(),
                    &before.content,
                    before.proxied,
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

        let restored =
            list_typed_records_retry(&client, &change.zone_id, None, &change.fqdn, retries).await?;
        let after: Vec<RecordSnapshot> = restored.iter().map(RecordSnapshot::from).collect();
        let expected: Vec<String> = change.before.iter().map(|r| r.content.clone()).collect();
        if change.before.iter().all(|record| record.kind() == "A")
            && change.after.iter().all(|record| record.kind() == "A")
        {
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

async fn list_typed_records_retry(
    client: &CfClient,
    zone_id: &str,
    record_type: Option<&str>,
    fqdn: &str,
    retries: u32,
) -> AppResult<Vec<CfRecord>> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client.list_records(zone_id, record_type, Some(fqdn)).await {
            Ok(records) => return Ok(records),
            Err(err) => {
                last = Some(err);
                tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
            }
        }
    }
    Err(last.unwrap_or_else(|| AppError::upstream("Cloudflare 记录查询失败")))
}

#[allow(clippy::too_many_arguments)]
async fn create_typed_retry(
    client: &CfClient,
    zone_id: &str,
    record_type: &str,
    fqdn: &str,
    content: &str,
    proxied: bool,
    ttl: u32,
    retries: u32,
) -> AppResult<CfRecord> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client
            .create_record(
                zone_id,
                record_type,
                fqdn,
                content,
                proxied,
                ttl,
                Some("managed by flux_tunnel"),
            )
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

#[allow(clippy::too_many_arguments)]
async fn patch_typed_retry(
    client: &CfClient,
    zone_id: &str,
    record_id: &str,
    record_type: &str,
    content: &str,
    proxied: bool,
    ttl: u32,
    retries: u32,
) -> AppResult<CfRecord> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client
            .patch_record(zone_id, record_id, record_type, content, proxied, ttl)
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

fn validate_cname_target(value: &str) -> AppResult<()> {
    let target = value.trim().trim_end_matches('.');
    if target.is_empty()
        || target.len() > 253
        || !target.contains('.')
        || target.contains('*')
        || target
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        || target.starts_with('-')
        || target.ends_with('-')
    {
        return Err(AppError::bad_request(format!(
            "CNAME 目标不是合法域名：{value}"
        )));
    }
    Ok(())
}

fn zone_name_for(cfg: &AppConfig, zone_id: &str) -> String {
    cfg.cloudflare
        .zones
        .iter()
        .find(|zone| zone.id == zone_id)
        .map(|zone| zone.name.clone())
        .unwrap_or_default()
}

fn record_name_for(fqdn: &str) -> String {
    fqdn.split('.').next().unwrap_or(fqdn).to_string()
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
    record_type: &str,
    ip: &str,
    proxied: bool,
    ttl: u32,
    retries: u32,
) -> AppResult<CfRecord> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client
            .patch_record(zone_id, record_id, record_type, ip, proxied, ttl)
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
    record_type: &str,
    ip: &str,
    proxied: bool,
    ttl: u32,
    retries: u32,
) -> AppResult<CfRecord> {
    let mut last = None;
    for attempt in 0..retries.max(1) {
        match client
            .create_record(zone_id, record_type, fqdn, ip, proxied, ttl, None)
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
    // 按全部类型读取：若写入过程中出现了同名 CNAME，只查 A 记录会误判“记录已
    // 消失”，从而重复创建 A 记录并再次触发 81054。
    let current = list_typed_records_retry(client, zone_id, None, fqdn, 2)
        .await
        .ok();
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
                record.kind(),
                &record.content,
                record.proxied,
                record.ttl,
                2,
            )
            .await;
        } else {
            let _ = create_retry(
                client,
                zone_id,
                fqdn,
                record.kind(),
                &record.content,
                record.proxied,
                record.ttl,
                2,
            )
            .await;
        }
    }
    for record in applied {
        if !before_ids.contains(record.id.as_str()) {
            let _ = client.delete_record(zone_id, &record.id).await;
        }
    }
    Ok(())
}
