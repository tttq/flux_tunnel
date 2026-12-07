//! Cloudflare for SaaS 回源 + 优选入口一键配置。
//!
//! 设计要点：
//! - 先验证后加速：访问域名先 CNAME 到 SaaS 回退源，等 Custom Hostname 与
//!   证书激活后再切到优选入口，避免 O2O 预验证限制；
//! - 回退源必须 Proxied 并指向 `<tunnel_id>.cfargotunnel.com`；
//! - 加速入口与访问域名必须 DNS only，否则优选不生效；
//! - 所有写操作先快照、可审计、可回滚，单任务互斥。

pub mod address;
pub mod preflight;
pub mod provision;
pub mod types;
pub mod verify;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::sync::{Mutex as AsyncMutex, RwLock};

use crate::cloudflare_dns::client::CfClient;
use crate::cloudflare_dns::DnsService;
use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::common::utils::{atomic_write, normalize_domain};
use crate::config::schema::{AppConfig, SaasConfig, ZoneConfig};
use crate::config::ConfigManager;
use crate::scheduler::alert::AlertDispatcher;
use crate::speedtest::SpeedtestService;
use crate::tunnel::TunnelManager;

use types::{
    SaasChange, SaasDomainProfile, SaasHealth, SaasInput, SaasJob, SaasRefreshResult,
    SaasRuntimeState, SaasStep, SaasStepResult, SaasVerification,
};

pub const STATE_FILE: &str = "saas_state.json";
pub const HISTORY_FILE: &str = "saas_history.json";
pub const PROFILES_FILE: &str = "saas_domains.json";

pub struct SaasService {
    pub(crate) config: ConfigManager,
    pub(crate) logs: Arc<LogStore>,
    pub(crate) dns: Arc<DnsService>,
    pub(crate) speedtest: Arc<SpeedtestService>,
    pub(crate) tunnel: Arc<TunnelManager>,
    pub(crate) alerts: Arc<AlertDispatcher>,
    pub(crate) http: reqwest::Client,
    pub(crate) state_path: PathBuf,
    pub(crate) history_path: PathBuf,
    pub(crate) profiles_path: PathBuf,
    pub(crate) state: RwLock<SaasRuntimeState>,
    pub(crate) history: RwLock<VecDeque<SaasChange>>,
    pub(crate) profiles: RwLock<Vec<SaasDomainProfile>>,
    pub(crate) job: RwLock<Option<SaasJob>>,
    pub(crate) last_plan: RwLock<Option<(String, SaasInput)>>,
    pub(crate) lock: AsyncMutex<()>,
    pub(crate) cancel: AtomicBool,
    pub(crate) running: AtomicBool,
}

#[derive(Debug, Clone, Default)]
struct DomainListItem {
    hostname: String,
    source: String,
    custom_hostname_id: Option<String>,
    status: String,
    ssl_status: Option<String>,
    ssl_method: Option<String>,
    customer_zone_id: Option<String>,
    customer_zone_name: Option<String>,
    current: bool,
}

impl DomainListItem {
    fn to_json(&self) -> Value {
        json!({
            "hostname": self.hostname,
            "source": self.source,
            "custom_hostname_id": self.custom_hostname_id,
            "status": self.status,
            "ssl_status": self.ssl_status,
            "ssl_method": self.ssl_method,
            "customer_zone_id": self.customer_zone_id,
            "customer_zone_name": self.customer_zone_name,
            "current": self.current,
            "editable": self.source != "cloudflare",
        })
    }
}

fn source_rank(source: &str) -> u8 {
    match source {
        "local" => 0,
        "profile" => 1,
        "dns" => 2,
        "tunnel" => 2,
        _ => 3,
    }
}

fn add_domain_item(items: &mut Vec<DomainListItem>, incoming: DomainListItem) {
    if incoming.hostname.trim().is_empty() {
        return;
    }
    if let Some(existing) = items
        .iter_mut()
        .find(|item| item.hostname.eq_ignore_ascii_case(&incoming.hostname))
    {
        if source_rank(&incoming.source) < source_rank(&existing.source) {
            existing.source = incoming.source;
        }
        if incoming.custom_hostname_id.is_some() {
            existing.custom_hostname_id = incoming.custom_hostname_id;
            existing.status = incoming.status;
            existing.ssl_status = incoming.ssl_status;
            existing.ssl_method = incoming.ssl_method;
        }
        existing.current |= incoming.current;
        if existing.customer_zone_id.is_none() {
            existing.customer_zone_id = incoming.customer_zone_id;
        }
        if existing.customer_zone_name.is_none() {
            existing.customer_zone_name = incoming.customer_zone_name;
        }
        return;
    }
    items.push(incoming);
}

impl SaasService {
    pub async fn new(
        config: ConfigManager,
        logs: Arc<LogStore>,
        dns: Arc<DnsService>,
        speedtest: Arc<SpeedtestService>,
        tunnel: Arc<TunnelManager>,
        alerts: Arc<AlertDispatcher>,
    ) -> Arc<Self> {
        let data_dir = config.data_dir().to_path_buf();
        let cfg = config.snapshot().await;
        let state_path = data_dir.join(STATE_FILE);
        let history_path = data_dir.join(HISTORY_FILE);
        let mut state: SaasRuntimeState = if state_path.exists() {
            tokio::fs::read_to_string(&state_path)
                .await
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default()
        } else {
            SaasRuntimeState::default()
        };
        // 状态文件丢失但配置已启用时，以配置中的 last_state 兜底，避免重启后把
        // active 链路误判为 draft 而让验证/守护期待回退源。
        if state.phase == "draft" && cfg.saas.enabled {
            state.phase = if cfg.saas.last_state.trim().is_empty() {
                "active".to_string()
            } else {
                cfg.saas.last_state.clone()
            };
        }
        // 进程重启时不允许静默续跑高风险阶段；标记中断，由用户选择继续或回滚。
        if matches!(
            state.phase.as_str(),
            "applying" | "waiting_activation" | "cutover" | "verifying" | "rolling_back"
        ) {
            state.interrupted = true;
            state.phase = "interrupted".to_string();
        }
        let history: Vec<SaasChange> = if history_path.exists() {
            tokio::fs::read_to_string(&history_path)
                .await
                .ok()
                .and_then(|text| serde_json::from_str::<Vec<SaasChange>>(&text).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let profiles_path = data_dir.join(PROFILES_FILE);
        let profiles: Vec<SaasDomainProfile> = if profiles_path.exists() {
            tokio::fs::read_to_string(&profiles_path)
                .await
                .ok()
                .and_then(|text| serde_json::from_str::<Vec<SaasDomainProfile>>(&text).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let http = reqwest::Client::builder()
            .user_agent("flux_tunnel/1.1")
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let service = Arc::new(Self {
            config,
            logs,
            dns,
            speedtest,
            tunnel,
            alerts,
            http,
            state_path,
            history_path,
            profiles_path,
            state: RwLock::new(state.clone()),
            history: RwLock::new(history.into()),
            profiles: RwLock::new(profiles),
            job: RwLock::new(None),
            last_plan: RwLock::new(None),
            lock: AsyncMutex::new(()),
            cancel: AtomicBool::new(false),
            running: AtomicBool::new(false),
        });
        if service.state.read().await.interrupted {
            let _ = service.persist_state().await;
            service.logs.warn(
                "saas",
                "检测到上次 SaaS 任务未完成，已标记 interrupted，等待用户继续或回滚",
            );
        }
        if service.profiles.read().await.is_empty() && !cfg.saas.public_hostname.trim().is_empty() {
            let _ = service.remember_current_profile().await;
        }
        service
    }

    pub async fn state_snapshot(&self) -> SaasRuntimeState {
        self.state.read().await.clone()
    }

    pub(crate) async fn persist_state(&self) -> AppResult<()> {
        let state = self.state.read().await.clone();
        let bytes = serde_json::to_vec_pretty(&state)?;
        atomic_write(&self.state_path, &bytes).await
    }

    async fn persist_profiles(&self) -> AppResult<()> {
        let profiles = self.profiles.read().await.clone();
        let bytes = serde_json::to_vec_pretty(&profiles)?;
        atomic_write(&self.profiles_path, &bytes).await
    }

    pub(crate) async fn profile_for(&self, hostname: &str) -> Option<SaasDomainProfile> {
        let hostname = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
        self.profiles
            .read()
            .await
            .iter()
            .find(|profile| profile.hostname.eq_ignore_ascii_case(&hostname))
            .cloned()
    }

    pub(crate) async fn profile_config(
        &self,
        cfg: &AppConfig,
        profile: &SaasDomainProfile,
    ) -> SaasConfig {
        let mut saas = cfg.saas.clone();
        profile.input.merge_into(&mut saas);
        saas.enabled = profile.enabled;
        saas.saas_zone_name = profile.saas_zone_name.clone();
        saas.customer_zone_name = profile.customer_zone_name.clone();
        saas.tunnel_name = if profile.tunnel_name.is_empty()
            && cfg
                .saas
                .tunnel_id
                .eq_ignore_ascii_case(&profile.input.tunnel_id)
        {
            cfg.saas.tunnel_name.clone()
        } else {
            profile.tunnel_name.clone()
        };
        saas.last_state = profile.last_state.clone();
        saas.last_verified_at = profile.last_verified_at;
        saas.last_refresh_at = profile.last_refresh_at;
        if saas.acceleration_mode == "cname" && saas.preferred_target.trim().is_empty() {
            saas.preferred_target = cfg.saas.preferred_target.clone();
        }
        if saas.acceleration_mode == "a" && saas.preferred_ips.is_empty() {
            saas.preferred_ips = cfg.saas.preferred_ips.clone();
        }
        saas
    }

    /// 保存某个域名的配置快照。应用成功后再把 enabled 置为 true。
    pub(crate) async fn remember_profile(&self, input: &SaasInput, enabled: bool) -> AppResult<()> {
        let hostname = input
            .public_hostname
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if hostname.is_empty() {
            return Ok(());
        }
        let cfg = self.config.snapshot().await;
        let same_current = cfg.saas.public_hostname.eq_ignore_ascii_case(&hostname);
        let profile = SaasDomainProfile {
            hostname: hostname.clone(),
            input: input.clone(),
            saas_zone_name: Self::zone_name(&cfg, &input.saas_zone_id),
            customer_zone_name: Self::zone_name(&cfg, &input.customer_zone_id),
            tunnel_name: if same_current {
                cfg.saas.tunnel_name.clone()
            } else {
                String::new()
            },
            enabled,
            last_state: if same_current {
                cfg.saas.last_state.clone()
            } else if enabled {
                "active".to_string()
            } else {
                "draft".to_string()
            },
            last_verified_at: if same_current {
                cfg.saas.last_verified_at
            } else {
                None
            },
            last_refresh_at: if same_current {
                cfg.saas.last_refresh_at
            } else {
                None
            },
            updated_at: Some(Utc::now()),
        };
        {
            let mut profiles = self.profiles.write().await;
            if let Some(existing) = profiles
                .iter_mut()
                .find(|item| item.hostname.eq_ignore_ascii_case(&hostname))
            {
                *existing = profile;
            } else {
                profiles.push(profile);
            }
            profiles.sort_by(|a, b| a.hostname.cmp(&b.hostname));
        }
        if let Err(err) = self.persist_profiles().await {
            self.logs
                .warn("saas", format!("保存域名配置 {hostname} 失败：{err}"));
        }
        Ok(())
    }

    /// 在切换到另一个域名之前，把当前生效配置保存下来。
    pub(crate) async fn remember_current_profile(&self) -> AppResult<()> {
        let cfg = self.config.snapshot().await;
        if cfg.saas.public_hostname.trim().is_empty() {
            return Ok(());
        }
        let input = SaasInput::from_config(&cfg.saas);
        self.remember_profile(&input, cfg.saas.enabled).await
    }

    /// 选择一个域名用于预检和一键应用。优先本地保存的配置，其次读取 Cloudflare 现有配置。
    pub async fn input_for_domain(&self, hostname: &str) -> AppResult<SaasInput> {
        let hostname = normalize_hostname(hostname)?;
        let cfg = self.config.snapshot().await;
        if cfg.saas.public_hostname.eq_ignore_ascii_case(&hostname) {
            return Ok(SaasInput::from_config(&cfg.saas));
        }
        if let Some(profile) = self.profile_for(&hostname).await {
            let saas = self.profile_config(&cfg, &profile).await;
            return Ok(SaasInput::from_config(&saas));
        }
        let synced = self.synced_domain_config(&cfg, &hostname).await;
        if synced.saas_zone_id.trim().is_empty() {
            return Err(AppError::bad_request(format!(
                "无法确定 {hostname} 所属的 SaaS Zone，请先用「一键配置」选择域名和 Zone"
            )));
        }
        if synced.tunnel_id.trim().is_empty() {
            return Err(AppError::bad_request(format!(
                "无法从 {hostname} 的现有 DNS 记录识别 Tunnel，请先用「一键配置」选择 Tunnel"
            )));
        }
        Ok(SaasInput::from_config(&synced))
    }

    pub(crate) async fn set_phase(&self, phase: &str) {
        {
            let mut state = self.state.write().await;
            state.phase = phase.to_string();
        }
        self.with_job(|job| job.phase = phase.to_string()).await;
        let _ = self
            .config
            .mutate(|cfg| cfg.saas.last_state = phase.to_string())
            .await;
        let _ = self.persist_state().await;
    }

    pub(crate) async fn with_job<F>(&self, f: F)
    where
        F: FnOnce(&mut SaasJob),
    {
        let mut guard = self.job.write().await;
        if let Some(job) = guard.as_mut() {
            f(job);
        }
    }

    pub(crate) async fn create_job(&self, kind: &str, steps: Vec<SaasStep>) -> String {
        let id = format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_suffix());
        let job = SaasJob {
            id: id.clone(),
            kind: kind.to_string(),
            status: "queued".to_string(),
            phase: "queued".to_string(),
            progress: 0,
            steps,
            error: None,
            started_at: Utc::now(),
            finished_at: None,
        };
        *self.job.write().await = Some(job);
        {
            let mut state = self.state.write().await;
            state.job_id = id.clone();
            state.interrupted = false;
            state.last_error = None;
        }
        self.cancel.store(false, Ordering::SeqCst);
        id
    }

    pub(crate) async fn start_job(&self) {
        self.with_job(|job| {
            job.status = "running".to_string();
            job.phase = "starting".to_string();
        })
        .await;
    }

    pub(crate) async fn finish_job(&self, status: &str, error: Option<String>) {
        self.with_job(|job| {
            job.status = status.to_string();
            job.progress = if status == "success" {
                100
            } else {
                job.progress
            };
            job.error = error.clone();
            job.finished_at = Some(Utc::now());
        })
        .await;
        {
            let mut state = self.state.write().await;
            if status != "success" {
                state.last_error = error;
            }
        }
        let _ = self.persist_state().await;
    }

    #[allow(dead_code)]
    pub(crate) async fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn is_busy(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub(crate) async fn check_cancel(&self, job_id: &str) -> AppResult<()> {
        if self.cancel.load(Ordering::SeqCst) {
            self.finish_job("cancelled", Some("任务已被用户取消".to_string()))
                .await;
            self.set_phase("cancelled").await;
            return Err(AppError::conflict(format!("任务 {job_id} 已取消")));
        }
        Ok(())
    }

    pub async fn job(&self, id: &str) -> Option<SaasJob> {
        self.job
            .read()
            .await
            .as_ref()
            .filter(|job| job.id == id)
            .cloned()
    }

    pub async fn cancel(&self, id: &str) -> AppResult<()> {
        let current = self.job.read().await.clone();
        let Some(job) = current else {
            return Err(AppError::not_found("没有正在执行的任务"));
        };
        if job.id != id {
            return Err(AppError::not_found("任务不存在"));
        }
        if !matches!(job.status.as_str(), "queued" | "running") {
            return Err(AppError::bad_request("任务已结束，无法取消"));
        }
        self.cancel.store(true, Ordering::SeqCst);
        self.with_job(|job| {
            job.phase = "cancelling".to_string();
        })
        .await;
        Ok(())
    }

    pub async fn history(&self, limit: usize) -> Vec<SaasChange> {
        self.history
            .read()
            .await
            .iter()
            .take(limit.clamp(1, 100))
            .cloned()
            .collect()
    }

    pub(crate) async fn push_history(&self, change: SaasChange) {
        {
            let mut history = self.history.write().await;
            history.push_front(change);
            while history.len() > 100 {
                history.pop_back();
            }
            if let Ok(bytes) =
                serde_json::to_vec_pretty(history.iter().collect::<Vec<_>>().as_slice())
            {
                if let Err(err) = atomic_write(&self.history_path, &bytes).await {
                    self.logs
                        .error("saas", format!("SaaS 审计历史保存失败：{err}"));
                }
            }
        }
    }

    pub(crate) async fn account_id(&self) -> AppResult<String> {
        self.tunnel.cloudflare_account_id().await
    }

    pub(crate) async fn token_for_zone(
        &self,
        input: &SaasInput,
        zone_id: &str,
    ) -> AppResult<String> {
        if zone_id == input.saas_zone_id {
            if let Some(token) = self.config.saas_api_token().await? {
                return Ok(token);
            }
        }
        if zone_id == input.customer_zone_id {
            if let Some(token) = self.config.customer_api_token().await? {
                return Ok(token);
            }
        }
        self.config.cf_token().await
    }

    pub(crate) async fn client_for_zone(
        &self,
        input: &SaasInput,
        zone_id: &str,
    ) -> AppResult<CfClient> {
        Ok(CfClient::new(self.token_for_zone(input, zone_id).await?))
    }

    pub(crate) async fn token_for_saved_zone(&self, zone_id: &str) -> AppResult<String> {
        let cfg = self.config.snapshot().await;
        let input = SaasInput::from_config(&cfg.saas);
        self.token_for_zone(&input, zone_id).await
    }

    pub(crate) async fn client_for_saved_zone(&self, zone_id: &str) -> AppResult<CfClient> {
        Ok(CfClient::new(self.token_for_saved_zone(zone_id).await?))
    }

    pub(crate) fn zone<'a>(cfg: &'a AppConfig, id: &str) -> Option<&'a ZoneConfig> {
        cfg.cloudflare.zones.iter().find(|zone| zone.id == id)
    }

    pub(crate) fn zone_name(cfg: &AppConfig, id: &str) -> String {
        Self::zone(cfg, id)
            .map(|zone| zone.name.clone())
            .unwrap_or_default()
    }

    /// 根据主机名匹配最长后缀的本地 Zone。
    #[allow(dead_code)]
    pub(crate) fn zone_for_hostname<'a>(
        cfg: &'a AppConfig,
        hostname: &str,
    ) -> Option<&'a ZoneConfig> {
        cfg.zone_for_domain(hostname)
    }

    pub(crate) fn next_refresh_at(cron_expr: &str) -> Option<DateTime<Utc>> {
        cron::Schedule::from_str(cron_expr)
            .ok()
            .and_then(|schedule| schedule.after(&Utc::now()).next())
    }

    /// 仪表盘 / 页面顶部使用的轻量摘要，不访问 Cloudflare。
    pub async fn quick_summary(&self) -> Value {
        let cfg = self.config.snapshot().await;
        let state = self.state.read().await.clone();
        let acceleration = if cfg.saas.acceleration_mode == "a" {
            format!(
                "{} → {} 个优选 IP",
                cfg.saas.acceleration_hostname,
                cfg.saas.preferred_ips.len()
            )
        } else {
            format!(
                "{} → {}",
                cfg.saas.acceleration_hostname, cfg.saas.preferred_target
            )
        };
        json!({
            "enabled": cfg.saas.enabled,
            "phase": state.phase,
            "public_hostname": cfg.saas.public_hostname,
            "acceleration": acceleration,
            "custom_hostname_status": state.resources.custom_hostname_id.as_ref().map(|_| {
                state.verification.as_ref()
                    .and_then(|v| v.cloudflare.custom_hostname_status.clone())
                    .unwrap_or_else(|| "unknown".to_string())
            }),
            "ssl_status": state.verification.as_ref().and_then(|v| v.cloudflare.ssl_status.clone()),
            "last_verified_at": cfg.saas.last_verified_at.or(state.last_verified_at),
            "next_refresh_at": if cfg.saas.enabled && cfg.saas.auto_refresh {
                Self::next_refresh_at(&cfg.saas.refresh_cron)
            } else {
                None
            },
        })
    }

    /// Guardian 使用的轻量健康检查：只做 DNS 与本地隧道状态，不写资源。
    pub async fn guardian_check(&self) -> SaasHealth {
        let cfg = self.config.snapshot().await;
        let mut health = SaasHealth {
            ok: false,
            dns_ok: false,
            custom_hostname_ok: false,
            tunnel_ok: false,
            messages: Vec::new(),
        };
        if !cfg.saas.enabled || cfg.saas.public_hostname.trim().is_empty() {
            health.ok = true;
            health.dns_ok = true;
            health.custom_hostname_ok = true;
            health.tunnel_ok = true;
            return health;
        }
        let chain =
            crate::speedtest::resolver::resolve_cname_chain(&self.http, &cfg.saas.public_hostname)
                .await;
        {
            let target = cfg.saas.acceleration_hostname.to_ascii_lowercase();
            let fallback = cfg.saas.fallback_origin.to_ascii_lowercase();
            let expect = if matches!(state_phase(self).await.as_str(), "active" | "verifying") {
                target
            } else {
                fallback
            };
            health.dns_ok = chain.iter().any(|item| item == &expect);
            if !health.dns_ok {
                health.messages.push(format!(
                    "{} 的 CNAME 链未指向 {}（当前：{}）",
                    cfg.saas.public_hostname,
                    expect,
                    if chain.is_empty() {
                        "无 CNAME".to_string()
                    } else {
                        chain.join(" → ")
                    }
                ));
            }
        }
        let tunnel = self.tunnel.status().await;
        health.tunnel_ok = tunnel.running && tunnel.healthy;
        if !health.tunnel_ok {
            health
                .messages
                .push("Tunnel 未运行或未健康，SaaS 回源不可用".to_string());
        }
        // Custom Hostname / SSL 只读取缓存中的最近验证结果，避免守护周期触发 API 限流。
        health.custom_hostname_ok = self
            .state
            .read()
            .await
            .verification
            .as_ref()
            .map(|verification| verification.cloudflare.ok)
            .unwrap_or(true);
        health.ok = health.dns_ok && health.tunnel_ok && health.custom_hostname_ok;
        health
    }

    /// Guardian 连续失败后把访问域名退回回退源，保留 Custom Hostname。
    pub async fn auto_fallback(&self, reason: &str) -> AppResult<()> {
        if self.running.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(AppError::conflict("SaaS 正在执行变更，暂不自动回退"));
        }
        if state_phase(self).await.as_str() != "active" {
            return Err(AppError::conflict(
                "SaaS 当前不在 active 阶段，无需自动回退",
            ));
        }
        let cfg = self.config.snapshot().await;
        if !cfg.saas.rollback_on_failure {
            return Err(AppError::conflict("未开启失败自动回退，跳过 guardian 回退"));
        }
        if cfg.saas.public_hostname.trim().is_empty() || cfg.saas.fallback_origin.trim().is_empty()
        {
            return Ok(());
        }
        if cfg.saas.tunnel_id.trim().is_empty() {
            return Err(AppError::bad_request("SaaS 未配置 Tunnel，无法自动回退"));
        }
        let input = SaasInput::from_config(&cfg.saas);
        let zone_id = cfg.saas.customer_zone_id.clone();
        let before = provision::snapshot_resources(self, &input)
            .await
            .unwrap_or_default();
        // 回退源必须保持 Proxied CNAME → cfargotunnel；缺失时先补，再切访问域名。
        let saas_zone_id = cfg.saas.saas_zone_id.clone();
        let tunnel_target = format!("{}.cfargotunnel.com", cfg.saas.tunnel_id);
        self.dns
            .ensure_records_with_token(
                Some(&self.token_for_zone(&input, &saas_zone_id).await?),
                &saas_zone_id,
                &cfg.saas.fallback_origin,
                "CNAME",
                &[tunnel_target],
                true,
                1,
                false,
                "guardian",
                "saas-auto-fallback",
            )
            .await?;
        self.dns
            .ensure_records_with_token(
                Some(&self.token_for_zone(&input, &zone_id).await?),
                &zone_id,
                &cfg.saas.public_hostname,
                "CNAME",
                std::slice::from_ref(&cfg.saas.fallback_origin),
                false,
                cfg.saas.ttl,
                false,
                "guardian",
                "saas-auto-fallback",
            )
            .await?;
        self.set_phase("degraded").await;
        // 配置里的 last_state 是状态文件丢失后的兜底，必须同步，避免重启后误判为 active。
        let _ = self
            .config
            .mutate(|cfg| cfg.saas.last_state = "degraded".to_string())
            .await;
        let fallback_verification = verify::run_verify(self, false).await;
        let (fallback_status, fallback_note) = match &fallback_verification {
            Ok(verification) if verification.ok => (
                "success".to_string(),
                "自动回退后回退源链路验证通过".to_string(),
            ),
            Ok(verification) => (
                "warning".to_string(),
                format!(
                    "自动回退后链路验证未通过：{}",
                    verification.errors.join("；")
                ),
            ),
            Err(err) => (
                "warning".to_string(),
                format!("自动回退后链路验证失败：{err}"),
            ),
        };
        let change = SaasChange {
            id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_suffix()),
            action: "auto_fallback".to_string(),
            status: "success".to_string(),
            phase: "degraded".to_string(),
            operator: "guardian".to_string(),
            trigger: "guardian".to_string(),
            plan_hash: None,
            before,
            after: provision::snapshot_resources(self, &input)
                .await
                .unwrap_or_default(),
            steps: vec![SaasStepResult {
                id: "fallback_verify".to_string(),
                title: "回退源链路验证".to_string(),
                status: fallback_status,
                message: fallback_note,
                elapsed_ms: 0,
            }],
            message: format!(
                "连续验证失败，自动回退到 {}：{reason}",
                cfg.saas.fallback_origin
            ),
            created_at: Utc::now(),
            finished_at: Some(Utc::now()),
            rolled_back: false,
            can_delete_custom_hostname: false,
        };
        self.push_history(change).await;
        self.alerts
            .dispatch(
                "saas_verify_failed",
                format!(
                    "{} 连续验证失败，已自动回退到回退源 {}：{}",
                    cfg.saas.public_hostname, cfg.saas.fallback_origin, reason
                ),
            )
            .await;
        self.logs.warn(
            "saas",
            format!(
                "{} 连续验证失败，已自动回退到回退源 {}（{}）",
                cfg.saas.public_hostname, cfg.saas.fallback_origin, reason
            ),
        );
        Ok(())
    }

    /// 供 API 使用的手动验证入口。
    pub async fn verify(&self, deep: bool) -> AppResult<SaasVerification> {
        if self.is_busy() {
            return Err(AppError::conflict(
                "SaaS 任务执行中，请等待任务结束后再验证",
            ));
        }
        verify::run_verify(self, deep).await
    }

    /// 指定域名时实时读取 Cloudflare 的现有 SaaS 配置，返回只读切换视图。
    pub async fn status_view_for(&self, hostname: Option<&str>) -> Value {
        let cfg = self.config.snapshot().await;
        let requested = hostname
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.trim_end_matches('.').to_ascii_lowercase());
        let is_current = requested.as_deref().map_or(true, |value| {
            value.eq_ignore_ascii_case(&cfg.saas.public_hostname)
        });
        let profile = if is_current {
            None
        } else {
            self.profile_for(requested.as_deref().unwrap_or_default())
                .await
        };
        let saas = if is_current {
            cfg.saas.clone()
        } else if let Some(profile) = profile.as_ref() {
            self.profile_config(&cfg, profile).await
        } else {
            self.synced_domain_config(&cfg, requested.as_deref().unwrap_or_default())
                .await
        };
        let state = self.state.read().await.clone();
        let job = self.job.read().await.clone();
        let input = SaasInput::from_config(&saas);
        let mut cloudflare = json!({
            "custom_hostname": Value::Null,
            "fallback_origin": Value::Null,
            "records": [],
            "record_groups": {
                "fallback": [],
                "customer": [],
                "acceleration": [],
            },
            "error": Value::Null,
        });
        if !saas.public_hostname.trim().is_empty() && !saas.saas_zone_id.trim().is_empty() {
            match self.client_for_saved_zone(&saas.saas_zone_id).await {
                Ok(client) => {
                    let ch = client
                        .list_custom_hostnames(&saas.saas_zone_id, Some(&saas.public_hostname))
                        .await
                        .ok()
                        .and_then(|items| {
                            items.into_iter().find(|item| {
                                item.hostname.eq_ignore_ascii_case(&saas.public_hostname)
                            })
                        });
                    let fallback = client
                        .get_fallback_origin(&saas.saas_zone_id)
                        .await
                        .ok()
                        .flatten();
                    let fallback_records = client
                        .list_records(&saas.saas_zone_id, None, Some(&saas.fallback_origin))
                        .await
                        .unwrap_or_default();
                    let acceleration_records = client
                        .list_records(&saas.saas_zone_id, None, Some(&saas.acceleration_hostname))
                        .await
                        .unwrap_or_default();
                    let customer_records = match self
                        .client_for_saved_zone(&saas.customer_zone_id)
                        .await
                    {
                        Ok(customer) => customer
                            .list_records(&saas.customer_zone_id, None, Some(&saas.public_hostname))
                            .await
                            .unwrap_or_default(),
                        Err(_) => Vec::new(),
                    };
                    let fallback_records_json = Self::records_json(&fallback_records, "fallback");
                    let customer_records_json = Self::records_json(&customer_records, "customer");
                    let acceleration_records_json =
                        Self::records_json(&acceleration_records, "acceleration");
                    let records_flat: Vec<Value> = fallback_records_json
                        .iter()
                        .chain(customer_records_json.iter())
                        .chain(acceleration_records_json.iter())
                        .cloned()
                        .collect();
                    cloudflare = json!({
                        "custom_hostname": ch.as_ref().map(|ch| json!({
                            "id": ch.id,
                            "hostname": ch.hostname,
                            "status": ch.status,
                            "ssl_status": ch.ssl.as_ref().map(|ssl| ssl.status.clone()),
                            "ssl_method": ch.ssl.as_ref().map(|ssl| ssl.method.clone()),
                            "method": ch.ssl.as_ref().map(|ssl| ssl.method.clone()),
                            "expires_on": ch.ssl.as_ref().and_then(|ssl| ssl.expires_on),
                            "validation_errors": ch.ssl.as_ref().map(|ssl| ssl.validation_errors.iter().map(|e| e.message.clone()).collect::<Vec<_>>()).unwrap_or_default(),
                        })),
                        "fallback_origin": fallback.as_ref().map(|origin| json!({
                            "origin": origin.origin,
                            "status": origin.status,
                            "errors": origin.errors,
                        })),
                        "records": records_flat,
                        "record_groups": {
                            "fallback": fallback_records_json,
                            "customer": customer_records_json,
                            "acceleration": acceleration_records_json,
                        },
                        "error": Value::Null,
                    });
                }
                Err(err) => {
                    cloudflare["error"] = json!(err.to_string());
                }
            }
        }
        let chain = if saas.public_hostname.is_empty() {
            Vec::new()
        } else {
            crate::speedtest::resolver::resolve_cname_chain(&self.http, &saas.public_hostname).await
        };
        let tunnel = self.tunnel.status().await;
        let domain_source = if is_current {
            "local"
        } else if profile.is_some() {
            "profile"
        } else if cloudflare
            .get("custom_hostname")
            .map(Value::is_object)
            .unwrap_or(false)
        {
            "cloudflare"
        } else {
            "discovered"
        };
        let phase = if is_current {
            state.phase.clone()
        } else {
            match cloudflare
                .pointer("/custom_hostname/status")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "active" => "active",
                "pending" | "pending_validation" => "waiting_activation",
                "blocked" | "moved" | "deleted" | "error" => "failed",
                _ => "draft",
            }
            .to_string()
        };
        let verification = if is_current {
            state.verification.clone()
        } else {
            None
        };
        json!({
            "enabled": if is_current {
                saas.enabled
            } else {
                saas.enabled
                    || cloudflare
                        .get("custom_hostname")
                        .map(Value::is_object)
                        .unwrap_or(false)
            },
            "current": is_current,
            "domain_source": domain_source,
            "synced_at": Utc::now(),
            "phase": phase,
            "interrupted": is_current && state.interrupted,
            "config": input,
            "zones": {
                "saas": { "id": saas.saas_zone_id, "name": saas.saas_zone_name },
                "customer": { "id": saas.customer_zone_id, "name": saas.customer_zone_name },
            },
            "chain": {
                "public_hostname": saas.public_hostname,
                "fallback_origin": saas.fallback_origin,
                "acceleration_hostname": saas.acceleration_hostname,
                "acceleration_mode": saas.acceleration_mode,
                "preferred_target": saas.preferred_target,
                "preferred_ips": saas.preferred_ips,
                "tunnel_id": saas.tunnel_id,
                "tunnel_name": saas.tunnel_name,
                "public_cname_chain": chain,
            },
            "tunnel": {
                "running": tunnel.running,
                "healthy": tunnel.healthy,
                "connections": tunnel.connections,
                "last_error": tunnel.last_error,
            },
            "cloudflare": cloudflare,
            "verification": verification,
            "verification_summary": verification.as_ref().map(|verification| json!({
                "ok": verification.ok,
                "dns_ok": verification.dns.ok,
                "tls_ok": verification.tls.ok,
                "http_ok": verification.http.ok,
                "tunnel_ok": verification.tunnel.ok,
                "cloudflare_ok": verification.cloudflare.ok,
                "http_status": verification.http.status,
                "latency_ms": verification.http.latency_ms,
                "checked_at": verification.checked_at,
            })),
            "last_verified_at": if is_current {
                saas.last_verified_at.or(state.last_verified_at)
            } else {
                saas.last_verified_at
            },
            "last_refresh_at": if is_current {
                saas.last_refresh_at.or(state.last_refresh_at)
            } else {
                saas.last_refresh_at
            },
            "next_refresh_at": if is_current && saas.enabled && saas.auto_refresh {
                Self::next_refresh_at(&saas.refresh_cron)
            } else {
                None
            },
            "refresh_failures": if is_current { state.refresh_failures } else { 0 },
            "last_error": if is_current { state.last_error } else { None },
            "job": if is_current { job } else { None },
            "resources": if is_current { json!(state.resources) } else { json!({}) },
        })
    }

    /// 列出本地已知域名和 Cloudflare 现有域名，供页面切换查看。
    pub async fn list_domains(&self) -> Value {
        let cfg = self.config.snapshot().await;
        let current = cfg
            .saas
            .public_hostname
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let mut items: Vec<DomainListItem> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        if !current.is_empty() {
            let customer = cfg.zone_for_domain(&current);
            add_domain_item(
                &mut items,
                DomainListItem {
                    hostname: current.clone(),
                    source: "local".to_string(),
                    status: if cfg.saas.enabled {
                        "configured".to_string()
                    } else {
                        "disabled".to_string()
                    },
                    ssl_method: Some(cfg.saas.ssl_method.clone()),
                    customer_zone_id: customer.map(|zone| zone.id.clone()),
                    customer_zone_name: customer.map(|zone| zone.name.clone()),
                    current: true,
                    ..Default::default()
                },
            );
        }

        for profile in self.profiles.read().await.iter() {
            let hostname = profile
                .hostname
                .trim()
                .trim_end_matches('.')
                .to_ascii_lowercase();
            if hostname.is_empty() {
                continue;
            }
            let customer = cfg.zone_for_domain(&hostname);
            add_domain_item(
                &mut items,
                DomainListItem {
                    hostname,
                    source: "profile".to_string(),
                    status: if profile.enabled {
                        "configured".to_string()
                    } else {
                        "saved".to_string()
                    },
                    ssl_method: Some(profile.input.ssl_method.clone()),
                    customer_zone_id: customer.map(|zone| zone.id.clone()),
                    customer_zone_name: if profile.customer_zone_name.is_empty() {
                        customer.map(|zone| zone.name.clone())
                    } else {
                        Some(profile.customer_zone_name.clone())
                    },
                    ..Default::default()
                },
            );
        }

        for domain in cfg.domains.iter() {
            if let Some(hostname) = Self::domain_fqdn(&cfg, domain) {
                let customer = cfg.zone_for_domain(&hostname);
                add_domain_item(
                    &mut items,
                    DomainListItem {
                        hostname,
                        source: "dns".to_string(),
                        status: "dns_only".to_string(),
                        customer_zone_id: customer.map(|zone| zone.id.clone()),
                        customer_zone_name: customer.map(|zone| zone.name.clone()),
                        ..Default::default()
                    },
                );
            }
        }

        let token_ready = !cfg.cloudflare.api_token_enc.trim().is_empty()
            || !cfg.saas.saas_api_token_enc.trim().is_empty()
            || !cfg.saas.customer_api_token_enc.trim().is_empty();
        if token_ready {
            // 不依赖 DNS 页面是否保存过域名：Tunnel ingress 里的根路径 hostname 也纳入列表。
            let tunnel_info = self.tunnel.cloudflare_info().await;
            if let Some(tunnel_id) = tunnel_info.tunnel_id.as_deref() {
                if let Ok(detail) = self.tunnel.cloudflare_tunnel_detail(tunnel_id).await {
                    for route in detail.routes {
                        let hostname = route
                            .hostname
                            .as_deref()
                            .unwrap_or_default()
                            .trim()
                            .trim_end_matches('.')
                            .to_ascii_lowercase();
                        let path = route.path.as_deref().unwrap_or("");
                        if hostname.is_empty() || (!path.is_empty() && path != "/") {
                            continue;
                        }
                        let customer = cfg.zone_for_domain(&hostname);
                        add_domain_item(
                            &mut items,
                            DomainListItem {
                                hostname,
                                source: "tunnel".to_string(),
                                status: "route_only".to_string(),
                                customer_zone_id: customer.map(|zone| zone.id.clone()),
                                customer_zone_name: customer.map(|zone| zone.name.clone()),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            let mut candidates: Vec<(String, String)> = Vec::new();
            if !cfg.saas.saas_zone_id.trim().is_empty() {
                candidates.push((
                    cfg.saas.saas_zone_id.clone(),
                    cfg.saas.saas_zone_name.clone(),
                ));
            }
            for zone in cfg
                .cloudflare
                .zones
                .iter()
                .filter(|zone| zone.enabled)
                .take(20)
            {
                if !candidates.iter().any(|(id, _)| id == &zone.id) {
                    candidates.push((zone.id.clone(), zone.name.clone()));
                }
            }
            for (zone_id, _zone_name) in candidates {
                let client = match self.client_for_saved_zone(&zone_id).await {
                    Ok(client) => client,
                    Err(err) => {
                        errors.push(err.to_string());
                        continue;
                    }
                };
                match client.list_custom_hostnames(&zone_id, None).await {
                    Ok(hostnames) => {
                        for ch in hostnames {
                            let hostname = ch
                                .hostname
                                .trim()
                                .trim_end_matches('.')
                                .to_ascii_lowercase();
                            if hostname.is_empty() {
                                continue;
                            }
                            let customer = cfg.zone_for_domain(&hostname);
                            add_domain_item(
                                &mut items,
                                DomainListItem {
                                    hostname: hostname.clone(),
                                    source: "cloudflare".to_string(),
                                    custom_hostname_id: Some(ch.id),
                                    status: ch.status,
                                    ssl_status: ch.ssl.as_ref().map(|ssl| ssl.status.clone()),
                                    ssl_method: ch.ssl.as_ref().map(|ssl| ssl.method.clone()),
                                    customer_zone_id: customer.map(|zone| zone.id.clone()),
                                    customer_zone_name: customer.map(|zone| zone.name.clone()),
                                    current: hostname.eq_ignore_ascii_case(&current),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                    Err(_) => {
                        // 普通 Zone 未启用 Cloudflare for SaaS 时会返回错误，属于扫描预期；
                        // 不把它当成整个域名列表读取失败。
                    }
                }
            }
        } else if items.is_empty() {
            errors.push("尚未配置 Cloudflare API Token，无法读取现有 SaaS 域名".to_string());
        }

        items.sort_by(|left, right| {
            right
                .current
                .cmp(&left.current)
                .then_with(|| source_rank(&left.source).cmp(&source_rank(&right.source)))
                .then_with(|| left.hostname.cmp(&right.hostname))
        });
        let domains: Vec<Value> = items.iter().map(DomainListItem::to_json).collect();
        let detected = if !cfg.saas.saas_zone_id.trim().is_empty() {
            (
                cfg.saas.saas_zone_id.clone(),
                cfg.saas.saas_zone_name.clone(),
            )
        } else {
            cfg.cloudflare
                .zones
                .iter()
                .find(|zone| zone.enabled)
                .map(|zone| (zone.id.clone(), zone.name.clone()))
                .unwrap_or_default()
        };
        errors.sort();
        errors.dedup();
        json!({
            "saas_zone": { "id": detected.0, "name": detected.1 },
            "current": current,
            "domains": domains,
            "error": if errors.is_empty() { Value::Null } else { json!(errors.join("；")) },
            "synced_at": Utc::now(),
        })
    }

    fn domain_fqdn(
        cfg: &AppConfig,
        domain: &crate::config::schema::DomainConfig,
    ) -> Option<String> {
        let raw = domain
            .domain
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if raw.is_empty() {
            return None;
        }
        let Some(zone) = domain
            .zone_id(cfg)
            .and_then(|id| cfg.cloudflare.zones.iter().find(|zone| zone.id == id))
            .or_else(|| cfg.zone_for_domain(&raw))
        else {
            return Some(raw);
        };
        let zone_name = zone.name.trim_end_matches('.').to_ascii_lowercase();
        let record = domain.record_name(cfg);
        if record.is_empty() || record == "@" {
            Some(zone_name)
        } else if record.ends_with(&format!(".{zone_name}")) {
            Some(record)
        } else {
            Some(format!("{record}.{zone_name}"))
        }
    }
    /// 在未保存 SaaS Zone 时，从 Cloudflare 现有 Custom Hostname 反查所属 Zone。
    async fn find_saas_zone_for_hostname(
        &self,
        cfg: &AppConfig,
        hostname: &str,
        customer_zone_id: &str,
    ) -> Option<(String, String)> {
        for zone in cfg
            .cloudflare
            .zones
            .iter()
            .filter(|zone| zone.enabled && zone.id != customer_zone_id)
            .take(20)
        {
            let Ok(client) = self.client_for_saved_zone(&zone.id).await else {
                continue;
            };
            let Ok(items) = client.list_custom_hostnames(&zone.id, Some(hostname)).await else {
                continue;
            };
            if items
                .iter()
                .any(|item| item.hostname.eq_ignore_ascii_case(hostname))
            {
                return Some((zone.id.clone(), zone.name.clone()));
            }
        }
        None
    }

    /// 从 Cloudflare 现有资源反推一个域名的 SaaS 配置，供只读状态视图使用。
    async fn synced_domain_config(&self, cfg: &AppConfig, hostname: &str) -> SaasConfig {
        let hostname = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
        let mut saas = cfg.saas.clone();
        saas.public_hostname = hostname.clone();
        saas.enabled = false;
        if let Some(customer) = cfg.zone_for_domain(&hostname) {
            saas.customer_zone_id = customer.id.clone();
            saas.customer_zone_name = customer.name.clone();
        }
        if saas.saas_zone_id.trim().is_empty() {
            if let Some((zone_id, zone_name)) = self
                .find_saas_zone_for_hostname(cfg, &hostname, &saas.customer_zone_id)
                .await
            {
                saas.saas_zone_id = zone_id;
                saas.saas_zone_name = zone_name;
            } else if let Some(zone) = cfg
                .cloudflare
                .zones
                .iter()
                .find(|zone| zone.id != saas.customer_zone_id)
                .or_else(|| cfg.cloudflare.zones.first())
            {
                saas.saas_zone_id = zone.id.clone();
                saas.saas_zone_name = zone.name.clone();
            }
        }
        if saas.saas_zone_name.trim().is_empty() {
            saas.saas_zone_name = Self::zone_name(cfg, &saas.saas_zone_id);
        }
        if saas.saas_zone_id.trim().is_empty() {
            return saas;
        }
        let mut saas_client = match self.client_for_saved_zone(&saas.saas_zone_id).await {
            Ok(client) => client,
            Err(_) => return saas,
        };
        let mut custom_hostname = saas_client
            .list_custom_hostnames(&saas.saas_zone_id, Some(&hostname))
            .await
            .ok()
            .and_then(|items| {
                items
                    .into_iter()
                    .find(|item| item.hostname.eq_ignore_ascii_case(&hostname))
            });
        // 当前生效域名的 SaaS Zone 不一定承载第二个域名的 Custom Hostname；
        // 如果当前 Zone 找不到，再按 hostname 反查其他已同步 Zone。
        if custom_hostname.is_none() {
            if let Some((zone_id, zone_name)) = self
                .find_saas_zone_for_hostname(cfg, &hostname, &saas.customer_zone_id)
                .await
            {
                if zone_id != saas.saas_zone_id {
                    // 第二个域名可能属于另一个 SaaS Zone，旧的回退源/加速入口不能继续沿用。
                    let zone_suffix = format!(".{zone_name}");
                    if !saas
                        .fallback_origin
                        .to_ascii_lowercase()
                        .ends_with(&zone_suffix)
                    {
                        saas.fallback_origin.clear();
                    }
                    if !saas
                        .acceleration_hostname
                        .to_ascii_lowercase()
                        .ends_with(&zone_suffix)
                    {
                        saas.acceleration_hostname.clear();
                    }
                    saas.saas_zone_id = zone_id;
                    saas.saas_zone_name = zone_name;
                    if let Ok(client) = self.client_for_saved_zone(&saas.saas_zone_id).await {
                        saas_client = client;
                        custom_hostname = saas_client
                            .list_custom_hostnames(&saas.saas_zone_id, Some(&hostname))
                            .await
                            .ok()
                            .and_then(|items| {
                                items
                                    .into_iter()
                                    .find(|item| item.hostname.eq_ignore_ascii_case(&hostname))
                            });
                    }
                }
            }
        }
        if let Some(ch) = custom_hostname.as_ref() {
            saas.enabled = true;
            if let Some(method) = ch.ssl.as_ref().map(|ssl| ssl.method.clone()) {
                if method == "txt" || method == "http" {
                    saas.ssl_method = method;
                }
            }
        }
        if let Ok(Some(fallback)) = saas_client.get_fallback_origin(&saas.saas_zone_id).await {
            if !fallback.origin.trim().is_empty() {
                saas.fallback_origin = fallback.origin;
            }
        }
        if saas.fallback_origin.trim().is_empty() {
            let prefix = hostname.split('.').next().unwrap_or("app");
            saas.fallback_origin = format!("{prefix}.{}", saas.saas_zone_name);
        }
        if let Ok(records) = saas_client
            .list_records(&saas.saas_zone_id, None, Some(&saas.fallback_origin))
            .await
        {
            if let Some(record) = records
                .iter()
                .find(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
            {
                let target = record.content.trim_end_matches('.').to_ascii_lowercase();
                if let Some(tunnel_id) = target.strip_suffix(".cfargotunnel.com") {
                    if !tunnel_id.trim().is_empty() {
                        saas.tunnel_id = tunnel_id.trim().to_string();
                        saas.tunnel_name =
                            if cfg.saas.tunnel_id.eq_ignore_ascii_case(&saas.tunnel_id) {
                                cfg.saas.tunnel_name.clone()
                            } else {
                                String::new()
                            };
                    }
                }
            }
        }
        let customer_records = match self.client_for_saved_zone(&saas.customer_zone_id).await {
            Ok(client) => client
                .list_records(&saas.customer_zone_id, None, Some(&hostname))
                .await
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        if !customer_records.is_empty() {
            saas.enabled = true;
        }
        if let Some(record) = customer_records
            .iter()
            .find(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
        {
            let target = record.content.trim_end_matches('.').to_ascii_lowercase();
            if !saas.saas_zone_name.is_empty()
                && (target == saas.saas_zone_name
                    || target.ends_with(&format!(".{}", saas.saas_zone_name)))
            {
                saas.acceleration_hostname = target;
            }
        }
        if saas.acceleration_hostname.trim().is_empty()
            || saas
                .acceleration_hostname
                .eq_ignore_ascii_case(&saas.fallback_origin)
        {
            saas.acceleration_hostname = format!("js.{}", saas.saas_zone_name);
        }
        if let Ok(records) = saas_client
            .list_records(&saas.saas_zone_id, None, Some(&saas.acceleration_hostname))
            .await
        {
            if let Some(record) = records
                .iter()
                .find(|record| record.record_type.eq_ignore_ascii_case("CNAME"))
            {
                saas.acceleration_mode = "cname".to_string();
                saas.preferred_target = record.content.trim_end_matches('.').to_ascii_lowercase();
            } else {
                let ips: Vec<String> = records
                    .iter()
                    .filter(|record| record.record_type.eq_ignore_ascii_case("A"))
                    .map(|record| record.content.clone())
                    .collect();
                if !ips.is_empty() {
                    saas.acceleration_mode = "a".to_string();
                    saas.preferred_ips = ips;
                }
            }
        }
        saas
    }

    fn records_json(records: &[crate::cloudflare_dns::client::CfRecord], role: &str) -> Vec<Value> {
        records
            .iter()
            .map(|record| {
                json!({
                    "role": role,
                    "id": record.id,
                    "type": record.record_type,
                    "name": record.name,
                    "content": if record.record_type.eq_ignore_ascii_case("TXT") {
                        "***"
                    } else {
                        record.content.as_str()
                    },
                    "proxied": record.proxied,
                    "ttl": record.ttl,
                })
            })
            .collect()
    }

    pub async fn refresh(&self, trigger: &str) -> AppResult<SaasRefreshResult> {
        verify::run_refresh(self, trigger).await
    }

    pub async fn diagnostics(&self) -> AppResult<Value> {
        let cfg = self.config.snapshot().await;
        let sanitized = self.config.sanitized().await;
        let state = self.state.read().await.clone();
        let job = self.job.read().await.clone();
        let history: Vec<_> = self
            .history(20)
            .await
            .into_iter()
            .map(|change| change.sanitized())
            .collect();
        let logs: Vec<_> = self.logs.tail("saas", 50).into_iter().collect::<Vec<_>>();
        Ok(json!({
            "generated_at": Utc::now(),
            "config": sanitized.get("saas").cloned().unwrap_or(Value::Null),
            "version": cfg.version,
            "runtime": state,
            "job": job,
            "last_plan": self.last_plan.read().await.clone(),
            "history": history,
            "logs": logs,
            "tunnel": self.tunnel.status().await,
            "hint": "Token、TXT 完整值与 Cookie 已脱敏；将本 JSON 提供给管理员排查",
        }))
    }
}

async fn state_phase(service: &SaasService) -> String {
    service.state.read().await.phase.clone()
}

fn short_suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..6].to_string()
}

/// 校验并归一化向导输入。返回的副本用于后续所有阶段，避免执行中值被改动。
pub(crate) fn sanitize_input(cfg: &AppConfig, input: &SaasInput) -> AppResult<SaasInput> {
    let mut out = input.clone();
    out.saas_zone_id = out.saas_zone_id.trim().to_string();
    out.customer_zone_id = out.customer_zone_id.trim().to_string();
    out.tunnel_id = out.tunnel_id.trim().to_string();
    out.acceleration_mode = out.acceleration_mode.trim().to_ascii_lowercase();
    out.ssl_method = out.ssl_method.trim().to_ascii_lowercase();
    out.ingress_service = out.ingress_service.trim().to_string();
    out.source_domain_id = out
        .source_domain_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    out.verify_path = out.verify_path.trim().to_string();
    out.preferred_target = out
        .preferred_target
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    out.public_hostname = normalize_hostname(&out.public_hostname)?;
    out.fallback_origin = normalize_hostname(&out.fallback_origin)?;
    out.acceleration_hostname = normalize_hostname(&out.acceleration_hostname)?;
    out.record_count = out.record_count.clamp(1, 10);
    out.ttl = out.ttl.clamp(60, 86_400);
    out.preferred_ips = out
        .preferred_ips
        .iter()
        .map(|ip| ip.trim().to_string())
        .filter(|ip| !ip.is_empty())
        .collect::<Vec<_>>();
    out.preferred_ips.sort();
    out.preferred_ips.dedup();
    out.preferred_ips.truncate(out.record_count);
    if out.tunnel_id.is_empty() {
        return Err(AppError::bad_request("请选择要复用的 Cloudflare Tunnel"));
    }

    validate_zone_id(&out.saas_zone_id, "SaaS Zone ID")?;
    validate_zone_id(&out.customer_zone_id, "客户 Zone ID")?;
    if out.saas_zone_id == out.customer_zone_id {
        return Err(AppError::bad_request("SaaS Zone 与客户 Zone 不能相同"));
    }
    let saas_zone = SaasService::zone(cfg, &out.saas_zone_id).ok_or_else(|| {
        AppError::bad_request("SaaS Zone 不在本地已同步列表，请先到「DNS 更新」页同步 Zone")
    })?;
    let customer_zone = SaasService::zone(cfg, &out.customer_zone_id).ok_or_else(|| {
        AppError::bad_request("客户 Zone 不在本地已同步列表，请先到「DNS 更新」页同步 Zone")
    })?;
    if !saas_zone.enabled {
        return Err(AppError::bad_request("SaaS Zone 已停用"));
    }
    if !customer_zone.enabled {
        return Err(AppError::bad_request("客户 Zone 已停用"));
    }

    let saas_name = saas_zone.name.to_ascii_lowercase();
    let customer_name = customer_zone.name.to_ascii_lowercase();
    if out.fallback_origin == saas_name || out.acceleration_hostname == saas_name {
        return Err(AppError::bad_request(
            "回退源 / 加速入口不能是 SaaS Zone 根域，Custom Hostname 不允许与 SaaS Zone 同名",
        ));
    }
    if out.public_hostname == customer_name {
        return Err(AppError::bad_request("访问主机名不能是客户 Zone 根域"));
    }
    ensure_subdomain(&out.public_hostname, &customer_name, "访问主机名")?;
    ensure_subdomain(&out.fallback_origin, &saas_name, "回退源")?;
    ensure_subdomain(&out.acceleration_hostname, &saas_name, "加速入口")?;
    if out.public_hostname == out.fallback_origin
        || out.public_hostname == out.acceleration_hostname
        || out.fallback_origin == out.acceleration_hostname
    {
        return Err(AppError::bad_request(
            "访问主机名、回退源、加速入口三者不能相同",
        ));
    }
    if !matches!(out.acceleration_mode.as_str(), "cname" | "a") {
        return Err(AppError::bad_request("加速方式只能是 cname 或 a"));
    }
    if !matches!(out.ssl_method.as_str(), "txt" | "http") {
        return Err(AppError::bad_request("证书验证方式只能是 txt 或 http"));
    }
    if out.acceleration_mode == "cname" {
        if out.preferred_target.is_empty() {
            return Err(AppError::bad_request("CNAME 模式需要填写优选域名"));
        }
        if out.preferred_target.parse::<std::net::IpAddr>().is_ok() {
            return Err(AppError::bad_request(
                "CNAME 模式的优选目标必须是域名，不能是 IP",
            ));
        }
        validate_hostname(&out.preferred_target)?;
        if out
            .preferred_target
            .eq_ignore_ascii_case(&out.acceleration_hostname)
            || out
                .preferred_target
                .eq_ignore_ascii_case(&out.public_hostname)
            || out
                .preferred_target
                .eq_ignore_ascii_case(&out.fallback_origin)
        {
            return Err(AppError::bad_request(
                "优选域名不能与访问域名、回退源或加速入口相同",
            ));
        }
    } else {
        if out.preferred_ips.is_empty() && out.source_domain_id.is_none() {
            return Err(AppError::bad_request(
                "A 模式需要填写优选 IP，或选择一个已测速的源域名",
            ));
        }
        for ip in &out.preferred_ips {
            let parsed = ip
                .parse::<std::net::IpAddr>()
                .map_err(|_| AppError::bad_request(format!("优选 IP 格式不正确：{ip}")))?;
            if !parsed.is_ipv4() {
                return Err(AppError::bad_request(format!("优选 IP 仅支持 IPv4：{ip}")));
            }
        }
        if let Some(source) = &out.source_domain_id {
            if cfg.find_domain(source).is_none() {
                return Err(AppError::bad_request("关联的测速源域名不存在"));
            }
        }
    }
    if !out.tunnel_id.is_empty() && uuid::Uuid::parse_str(&out.tunnel_id).is_err() {
        return Err(AppError::bad_request("Tunnel ID 必须是 UUID"));
    }
    if out.verify_path.is_empty() {
        out.verify_path = "/".to_string();
    }
    if !out.verify_path.starts_with('/')
        || out.verify_path.contains("..")
        || out.verify_path.contains("://")
        || out.verify_path.contains(['\n', '\r'])
    {
        return Err(AppError::bad_request(
            "验证路径必须以 / 开头，且不能包含 .. 或协议头",
        ));
    }
    if out.verify_expect_status < 100 || out.verify_expect_status > 599 {
        return Err(AppError::bad_request("期望状态码必须在 100～599 之间"));
    }
    if out.allow_ingress_write {
        if out.ingress_service.is_empty() {
            return Err(AppError::bad_request(
                "开启自动补全 ingress 时必须填写源站服务地址",
            ));
        }
        let lower = out.ingress_service.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("tcp://")
            || lower.starts_with("ssh://")
            || lower.starts_with("unix:")
            || lower.starts_with("http_status:"))
        {
            return Err(AppError::bad_request(
                "源站服务地址需以 http://、https://、tcp://、ssh://、unix: 或 http_status: 开头",
            ));
        }
    }
    Ok(out)
}

pub(crate) fn normalize_hostname(input: &str) -> AppResult<String> {
    let value = input.trim().trim_end_matches('.').to_ascii_lowercase();
    validate_hostname(&value)?;
    Ok(value)
}

pub(crate) fn validate_hostname(value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > 253 || !value.contains('.') {
        return Err(AppError::bad_request(format!("主机名格式不正确：{value}")));
    }
    if value.contains('*')
        || value.contains(' ')
        || value.contains('/')
        || value.contains("..")
        || value.starts_with('.')
        || value.ends_with('.')
    {
        return Err(AppError::bad_request(format!(
            "主机名不允许包含通配符、空格或路径：{value}"
        )));
    }
    for label in value.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(AppError::bad_request(format!("主机名标签不合法：{value}")));
        }
    }
    let _ = normalize_domain(value)?;
    Ok(())
}

fn validate_zone_id(value: &str, label: &str) -> AppResult<()> {
    if value.len() != 32 || !value.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::bad_request(format!(
            "{label} 应为 32 位十六进制字符串"
        )));
    }
    Ok(())
}

fn ensure_subdomain(hostname: &str, zone: &str, label: &str) -> AppResult<()> {
    if hostname == zone || hostname.ends_with(&format!(".{zone}")) {
        Ok(())
    } else {
        Err(AppError::bad_request(format!(
            "{label} {hostname} 不属于 Zone {zone}"
        )))
    }
}

/// 生成默认回退源 / 加速入口主机名。
#[allow(dead_code)]
pub fn default_hostnames(public_hostname: &str, saas_zone: &str) -> (String, String) {
    let prefix = public_hostname.split('.').next().unwrap_or("app");
    (format!("{prefix}.{saas_zone}"), format!("js.{saas_zone}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::ZoneConfig;

    fn zone(id: char, name: &str) -> ZoneConfig {
        ZoneConfig {
            id: id.to_string().repeat(32),
            name: name.to_string(),
            status: "active".to_string(),
            enabled: true,
            synced_at: None,
        }
    }

    fn base_config() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.cloudflare.zones = vec![zone('a', "saas.test"), zone('b', "customer.test")];
        cfg
    }

    fn valid_input() -> SaasInput {
        SaasInput {
            saas_zone_id: "a".repeat(32),
            customer_zone_id: "b".repeat(32),
            tunnel_id: "6ff42ae2-765d-4adf-8112-31c55c1551ef".to_string(),
            public_hostname: "oes.customer.test".to_string(),
            fallback_origin: "oes.saas.test".to_string(),
            acceleration_hostname: "js.saas.test".to_string(),
            acceleration_mode: "cname".to_string(),
            preferred_target: "www.visa.cn".to_string(),
            preferred_ips: Vec::new(),
            source_domain_id: None,
            record_count: 2,
            ttl: 300,
            ssl_method: "txt".to_string(),
            allow_ingress_write: false,
            ingress_service: "http://127.0.0.1:8080".to_string(),
            verify_path: "/".to_string(),
            verify_expect_status: 200,
            verify_body_contains: Some("ok".to_string()),
        }
    }

    #[test]
    fn sanitize_accepts_cross_zone_cname_setup() {
        let cfg = base_config();
        let input = valid_input();
        let out = sanitize_input(&cfg, &input).expect("valid SaaS input");
        assert_eq!(out.public_hostname, "oes.customer.test");
        assert_eq!(out.fallback_origin, "oes.saas.test");
        assert_eq!(out.acceleration_hostname, "js.saas.test");
        assert_eq!(out.verify_path, "/");
    }

    #[test]
    fn sanitize_rejects_same_zone_and_wrong_suffix() {
        let cfg = base_config();
        let mut input = valid_input();
        input.customer_zone_id = input.saas_zone_id.clone();
        assert!(sanitize_input(&cfg, &input).is_err());

        let mut input = valid_input();
        input.public_hostname = "oes.saas.test".to_string();
        assert!(sanitize_input(&cfg, &input).is_err());

        let mut input = valid_input();
        input.fallback_origin = "oes.customer.test".to_string();
        assert!(sanitize_input(&cfg, &input).is_err());
    }

    #[test]
    fn sanitize_rejects_public_ip_for_cname_preferred_target() {
        let cfg = base_config();
        let mut input = valid_input();
        input.preferred_target = "104.16.0.1".to_string();
        assert!(sanitize_input(&cfg, &input).is_err());
    }

    #[test]
    fn sanitize_accepts_ipv4_values_for_a_mode() {
        let cfg = base_config();
        let mut input = valid_input();
        input.acceleration_mode = "a".to_string();
        input.preferred_target.clear();
        input.preferred_ips = vec!["1.1.1.1".to_string()];
        let out = sanitize_input(&cfg, &input).expect("1.1.1.1 is syntactically valid");
        assert_eq!(out.preferred_ips, vec!["1.1.1.1"]);
    }

    #[test]
    fn domain_list_merges_cloudflare_status_without_losing_source() {
        let mut items = Vec::new();
        add_domain_item(
            &mut items,
            DomainListItem {
                hostname: "app.customer.test".to_string(),
                source: "local".to_string(),
                status: "configured".to_string(),
                current: true,
                ..Default::default()
            },
        );
        add_domain_item(
            &mut items,
            DomainListItem {
                hostname: "app.customer.test".to_string(),
                source: "cloudflare".to_string(),
                custom_hostname_id: Some("ch_1".to_string()),
                status: "active".to_string(),
                ssl_status: Some("active".to_string()),
                ..Default::default()
            },
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, "local");
        assert!(items[0].current);
        assert_eq!(items[0].status, "active");
        assert_eq!(items[0].custom_hostname_id.as_deref(), Some("ch_1"));
    }

    #[test]
    fn domain_fqdn_uses_zone_and_record_name() {
        let cfg = base_config();
        let domain = crate::config::schema::DomainConfig::new("app.customer.test", "默认");
        assert_eq!(
            SaasService::domain_fqdn(&cfg, &domain).as_deref(),
            Some("app.customer.test")
        );
    }

    #[test]
    fn sanitize_truncates_preferred_ips_to_record_count() {
        let cfg = base_config();
        let mut input = valid_input();
        input.acceleration_mode = "a".to_string();
        input.preferred_target.clear();
        input.record_count = 2;
        input.preferred_ips = vec![
            "1.1.1.1".to_string(),
            "1.0.0.1".to_string(),
            "104.16.0.1".to_string(),
        ];
        let out = sanitize_input(&cfg, &input).expect("valid A mode input");
        assert_eq!(out.preferred_ips.len(), 2);
    }

    #[test]
    fn default_hostnames_follow_public_prefix() {
        let (fallback, acceleration) = default_hostnames("oes.customer.test", "saas.test");
        assert_eq!(fallback, "oes.saas.test");
        assert_eq!(acceleration, "js.saas.test");
    }
}
