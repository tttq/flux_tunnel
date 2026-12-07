//! 配置加载、校验、原子持久化与脱敏输出。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::common::error::{AppError, AppResult};
use crate::common::utils::{atomic_write, mask_secret, random_password};
use crate::config::crypto::SecretCrypto;
use crate::config::schema::{AppConfig, ZoneConfig, CONFIG_VERSION};

#[derive(Clone)]
pub struct ConfigManager {
    inner: Arc<RwLock<AppConfig>>,
    cipher: Arc<SecretCrypto>,
    path: PathBuf,
    data_dir: PathBuf,
}

impl ConfigManager {
    /// 初始化配置。首次启动时生成随机管理员密码并通过返回值告知调用方。
    pub async fn init(data_dir: PathBuf) -> AppResult<(Self, Option<String>)> {
        for sub in ["", "logs", "history", "history/speedtest", "bin"] {
            tokio::fs::create_dir_all(data_dir.join(sub)).await?;
        }
        let cipher = Arc::new(SecretCrypto::init(&data_dir)?);
        let path = data_dir.join("config.json");

        let mut cfg = if path.exists() {
            let text = tokio::fs::read_to_string(&path).await?;
            serde_json::from_str::<AppConfig>(&text).map_err(|e| {
                AppError::internal(format!(
                    "配置文件 {} 解析失败：{e}。请修复或从备份恢复。",
                    path.display()
                ))
            })?
        } else {
            AppConfig::default()
        };

        apply_env_overrides(&mut cfg)?;
        normalize_config(&mut cfg)?;
        // 兼容旧版本手工写入的明文凭证：加载时立即迁移为 AES-GCM 密文。
        if !cfg.cloudflare.api_token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&cfg.cloudflare.api_token_enc)
        {
            cfg.cloudflare.api_token_enc = cipher.encrypt(cfg.cloudflare.api_token_enc.trim())?;
        }
        if !cfg.tunnel.token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&cfg.tunnel.token_enc)
        {
            cfg.tunnel.token_enc = cipher.encrypt(cfg.tunnel.token_enc.trim())?;
        }
        if !cfg.saas.saas_api_token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&cfg.saas.saas_api_token_enc)
        {
            cfg.saas.saas_api_token_enc = cipher.encrypt(cfg.saas.saas_api_token_enc.trim())?;
        }
        if !cfg.saas.customer_api_token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&cfg.saas.customer_api_token_enc)
        {
            cfg.saas.customer_api_token_enc =
                cipher.encrypt(cfg.saas.customer_api_token_enc.trim())?;
        }

        // 旧版本没有 onboarding 标记：已有密码且至少配置过一种 Cloudflare
        // 凭证的实例视为已完成初始化，避免升级后重复弹出向导。全新实例保持 false。
        if !cfg.auth.onboarding_completed
            && !cfg.auth.password_hash.trim().is_empty()
            && (!cfg.tunnel.token_enc.trim().is_empty()
                || !cfg.cloudflare.api_token_enc.trim().is_empty())
        {
            cfg.auth.onboarding_completed = true;
        }

        let mut generated_password = None;
        if cfg.auth.password_hash.trim().is_empty() {
            let password = std::env::var("CFT_ADMIN_PASSWORD")
                .ok()
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| random_password(16));
            validate_password(&password)?;
            cfg.auth.password_hash = bcrypt::hash(&password, bcrypt::DEFAULT_COST)
                .map_err(|e| AppError::internal(format!("密码哈希失败：{e}")))?;
            generated_password = Some(password);
        }
        cfg.version = CONFIG_VERSION.to_string();

        let manager = Self {
            inner: Arc::new(RwLock::new(cfg.clone())),
            cipher,
            path,
            data_dir,
        };
        manager.persist(&cfg).await?;
        Ok((manager, generated_password))
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn config_path(&self) -> &Path {
        &self.path
    }

    pub async fn snapshot(&self) -> AppConfig {
        self.inner.read().await.clone()
    }

    async fn persist(&self, cfg: &AppConfig) -> AppResult<()> {
        let contents = serde_json::to_vec_pretty(cfg)?;
        atomic_write(&self.path, &contents).await
    }

    /// 在写锁内完成修改并立即落盘，避免并发覆盖。
    pub async fn mutate<F, T>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut AppConfig) -> T,
    {
        let (result, cfg) = {
            let mut guard = self.inner.write().await;
            let result = f(&mut guard);
            guard.version = CONFIG_VERSION.to_string();
            (result, guard.clone())
        };
        self.persist(&cfg).await?;
        Ok(result)
    }

    /// 整体替换配置（用于导入 / 恢复默认）。
    pub async fn replace(&self, cfg: AppConfig) -> AppResult<()> {
        {
            let mut guard = self.inner.write().await;
            *guard = cfg.clone();
        }
        self.persist(&cfg).await
    }

    pub async fn set_cf_token(&self, plaintext: &str) -> AppResult<()> {
        if plaintext.trim().is_empty() {
            return Err(AppError::bad_request("Cloudflare API Token 不能为空"));
        }
        let encrypted = self.cipher.encrypt(plaintext.trim())?;
        self.mutate(|cfg| cfg.cloudflare.api_token_enc = encrypted)
            .await?;
        Ok(())
    }

    pub async fn set_cf_account_id(&self, account_id: &str) -> AppResult<()> {
        let account_id = account_id.trim();
        if account_id.is_empty() {
            return Err(AppError::bad_request("Cloudflare Account ID 不能为空"));
        }
        if account_id.len() > 64
            || !account_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(AppError::bad_request(
                "Cloudflare Account ID 格式不正确，应为控制台账号 ID（32 位十六进制）",
            ));
        }
        let value = account_id.to_string();
        self.mutate(|cfg| cfg.cloudflare.account_id = value).await?;
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn clear_cf_token(&self) -> AppResult<()> {
        self.mutate(|cfg| cfg.cloudflare.api_token_enc.clear())
            .await?;
        Ok(())
    }

    pub async fn set_tunnel_token(&self, plaintext: &str) -> AppResult<()> {
        if plaintext.trim().is_empty() {
            return Err(AppError::bad_request("隧道 Token 不能为空"));
        }
        let encrypted = self.cipher.encrypt(plaintext.trim())?;
        self.mutate(|cfg| cfg.tunnel.token_enc = encrypted).await?;
        Ok(())
    }

    pub async fn cf_token(&self) -> AppResult<String> {
        let cfg = self.snapshot().await;
        let token = self.cipher.decrypt(&cfg.cloudflare.api_token_enc)?;
        if token.trim().is_empty() {
            return Err(AppError::bad_request(
                "尚未配置 Cloudflare API Token，请先在 DNS 更新页完成配置",
            ));
        }
        Ok(token)
    }

    pub async fn tunnel_token(&self) -> AppResult<String> {
        let cfg = self.snapshot().await;
        let token = self.cipher.decrypt(&cfg.tunnel.token_enc)?;
        if token.trim().is_empty() {
            return Err(AppError::bad_request(
                "尚未配置隧道 Token，请先在内网穿透页完成配置",
            ));
        }
        Ok(token)
    }

    /// 解密 SaaS Zone 的独立 Token；未配置时返回 None（调用方回退全局 Token）。
    pub async fn saas_api_token(&self) -> AppResult<Option<String>> {
        let cfg = self.snapshot().await;
        if cfg.saas.saas_api_token_enc.trim().is_empty() {
            return Ok(None);
        }
        let token = self.cipher.decrypt(&cfg.saas.saas_api_token_enc)?;
        Ok(Some(token).filter(|value| !value.trim().is_empty()))
    }

    /// 解密客户 Zone 的独立 Token；未配置时返回 None（调用方回退全局 Token）。
    pub async fn customer_api_token(&self) -> AppResult<Option<String>> {
        let cfg = self.snapshot().await;
        if cfg.saas.customer_api_token_enc.trim().is_empty() {
            return Ok(None);
        }
        let token = self.cipher.decrypt(&cfg.saas.customer_api_token_enc)?;
        Ok(Some(token).filter(|value| !value.trim().is_empty()))
    }

    /// 保存 SaaS / 客户 Zone 的独立 Token；传空字符串表示清除。
    pub async fn set_saas_tokens(
        &self,
        saas_token: Option<&str>,
        customer_token: Option<&str>,
    ) -> AppResult<()> {
        let saas_enc = match saas_token {
            Some(value) if !value.trim().is_empty() => Some(self.cipher.encrypt(value.trim())?),
            Some(_) => Some(String::new()),
            None => None,
        };
        let customer_enc = match customer_token {
            Some(value) if !value.trim().is_empty() => Some(self.cipher.encrypt(value.trim())?),
            Some(_) => Some(String::new()),
            None => None,
        };
        self.mutate(|cfg| {
            if let Some(value) = saas_enc {
                cfg.saas.saas_api_token_enc = value;
            }
            if let Some(value) = customer_enc {
                cfg.saas.customer_api_token_enc = value;
            }
        })
        .await?;
        Ok(())
    }

    pub async fn change_password(&self, old: &str, new: &str) -> AppResult<()> {
        validate_password(new)?;
        let cfg = self.snapshot().await;
        let ok = bcrypt::verify(old, &cfg.auth.password_hash)
            .map_err(|e| AppError::internal(format!("密码校验失败：{e}")))?;
        if !ok {
            return Err(AppError::bad_request("当前密码不正确"));
        }
        let hash = bcrypt::hash(new, bcrypt::DEFAULT_COST)
            .map_err(|e| AppError::internal(format!("密码哈希失败：{e}")))?;
        self.mutate(|cfg| cfg.auth.password_hash = hash).await?;
        Ok(())
    }

    /// 管理员重置密码，返回新的明文密码（仅返回一次）。
    #[allow(dead_code)]
    pub async fn reset_admin_password(&self) -> AppResult<String> {
        let password = random_password(16);
        let hash = bcrypt::hash(&password, bcrypt::DEFAULT_COST)
            .map_err(|e| AppError::internal(format!("密码哈希失败：{e}")))?;
        self.mutate(|cfg| cfg.auth.password_hash = hash).await?;
        Ok(password)
    }

    /// 脱敏配置视图，用于 GET /api/config 与前端表单回填。
    pub async fn sanitized(&self) -> Value {
        let cfg = self.snapshot().await;
        let cf_plain = self.cipher.decrypt(&cfg.cloudflare.api_token_enc).ok();
        let tunnel_plain = self.cipher.decrypt(&cfg.tunnel.token_enc).ok();
        json!({
            "version": cfg.version,
            "server": cfg.server,
            "auth": {
                "username": cfg.auth.username,
                "session_timeout_minutes": cfg.auth.session_timeout_minutes,
                "remember_days": cfg.auth.remember_days,
                "max_login_attempts": cfg.auth.max_login_attempts,
                "lock_minutes": cfg.auth.lock_minutes,
                "onboarding_completed": cfg.auth.onboarding_completed,
            },
            "speedtest": cfg.speedtest,
            "dns": cfg.dns,
            "cloudflare": {
                "token_set": !cfg.cloudflare.api_token_enc.is_empty(),
                "token_preview": cf_plain.as_deref().map(mask_secret).unwrap_or_default(),
                "account_id": cfg.cloudflare.account_id,
                "zones": cfg.cloudflare.zones,
            },
            "tunnel": {
                "enabled": cfg.tunnel.enabled,
                "token_set": !cfg.tunnel.token_enc.is_empty(),
                "token_preview": tunnel_plain.as_deref().map(mask_secret).unwrap_or_default(),
                "protocol": cfg.tunnel.protocol,
                "connections": cfg.tunnel.connections,
                "edge_count": cfg.tunnel.edge_count,
                "edge_port": cfg.tunnel.edge_port,
                "auto_optimize": cfg.tunnel.auto_optimize,
                "auto_start": cfg.tunnel.auto_start,
                "auto_update": cfg.tunnel.auto_update,
                "loglevel": cfg.tunnel.loglevel,
                "binary_version": cfg.tunnel.binary_version,
                "metrics_port": cfg.tunnel.metrics_port,
                "switch_timeout_secs": cfg.tunnel.switch_timeout_secs,
                "health_timeout_ms": cfg.tunnel.health_timeout_ms,
                "custom_args": cfg.tunnel.custom_args,
                "cron": cfg.tunnel.cron,
            },
            "scheduler": cfg.scheduler,
            "alerts": cfg.alerts,
            "ui": cfg.ui,
            "runtime": cfg.runtime,
            "saas": {
                "enabled": cfg.saas.enabled,
                "saas_zone_id": cfg.saas.saas_zone_id,
                "saas_zone_name": cfg.saas.saas_zone_name,
                "customer_zone_id": cfg.saas.customer_zone_id,
                "customer_zone_name": cfg.saas.customer_zone_name,
                "tunnel_id": cfg.saas.tunnel_id,
                "tunnel_name": cfg.saas.tunnel_name,
                "public_hostname": cfg.saas.public_hostname,
                "fallback_origin": cfg.saas.fallback_origin,
                "acceleration_hostname": cfg.saas.acceleration_hostname,
                "acceleration_mode": cfg.saas.acceleration_mode,
                "preferred_target": cfg.saas.preferred_target,
                "preferred_ips": cfg.saas.preferred_ips,
                "source_domain_id": cfg.saas.source_domain_id,
                "record_count": cfg.saas.record_count,
                "ttl": cfg.saas.ttl,
                "ssl_method": cfg.saas.ssl_method,
                "allow_ingress_write": cfg.saas.allow_ingress_write,
                "ingress_service": cfg.saas.ingress_service,
                "verify_path": cfg.saas.verify_path,
                "verify_expect_status": cfg.saas.verify_expect_status,
                "verify_body_contains": cfg.saas.verify_body_contains,
                "activation_timeout_secs": cfg.saas.activation_timeout_secs,
                "auto_refresh": cfg.saas.auto_refresh,
                "refresh_cron": cfg.saas.refresh_cron,
                "rollback_on_failure": cfg.saas.rollback_on_failure,
                "saas_api_token_set": !cfg.saas.saas_api_token_enc.trim().is_empty(),
                "customer_api_token_set": !cfg.saas.customer_api_token_enc.trim().is_empty(),
                "last_state": cfg.saas.last_state,
                "last_verified_at": cfg.saas.last_verified_at,
                "last_refresh_at": cfg.saas.last_refresh_at,
            },
            "domains": cfg.domains,
        })
    }

    /// 导出备份 JSON。redacted=true 时移除 Token 与密码哈希。
    pub async fn backup_json(&self, redacted: bool) -> AppResult<String> {
        let mut cfg = self.snapshot().await;
        if redacted {
            cfg.cloudflare.api_token_enc.clear();
            cfg.tunnel.token_enc.clear();
            cfg.saas.saas_api_token_enc.clear();
            cfg.saas.customer_api_token_enc.clear();
            cfg.auth.password_hash.clear();
        }
        Ok(serde_json::to_string_pretty(&cfg)?)
    }

    /// 从备份 JSON 恢复配置。
    pub async fn restore_json(&self, value: Value) -> AppResult<()> {
        let mut incoming: AppConfig = serde_json::from_value(value)
            .map_err(|e| AppError::bad_request(format!("备份文件格式不正确：{e}")))?;
        let current = self.snapshot().await;
        // 脱敏备份不包含密码与 Token，恢复时保留现有值。
        if incoming.auth.password_hash.trim().is_empty() {
            incoming.auth.password_hash = current.auth.password_hash.clone();
        }
        if incoming.auth.username.trim().is_empty() {
            incoming.auth.username = current.auth.username.clone();
        }
        if incoming.cloudflare.api_token_enc.trim().is_empty() {
            incoming.cloudflare.api_token_enc = current.cloudflare.api_token_enc.clone();
        }
        if incoming.tunnel.token_enc.trim().is_empty() {
            incoming.tunnel.token_enc = current.tunnel.token_enc.clone();
        }
        if incoming.saas.saas_api_token_enc.trim().is_empty() {
            incoming.saas.saas_api_token_enc = current.saas.saas_api_token_enc.clone();
        }
        if incoming.saas.customer_api_token_enc.trim().is_empty() {
            incoming.saas.customer_api_token_enc = current.saas.customer_api_token_enc.clone();
        }
        if !incoming.cloudflare.api_token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&incoming.cloudflare.api_token_enc)
        {
            incoming.cloudflare.api_token_enc = self
                .cipher
                .encrypt(incoming.cloudflare.api_token_enc.trim())?;
        }
        if !incoming.tunnel.token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&incoming.tunnel.token_enc)
        {
            incoming.tunnel.token_enc = self.cipher.encrypt(incoming.tunnel.token_enc.trim())?;
        }
        if !incoming.saas.saas_api_token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&incoming.saas.saas_api_token_enc)
        {
            incoming.saas.saas_api_token_enc = self
                .cipher
                .encrypt(incoming.saas.saas_api_token_enc.trim())?;
        }
        if !incoming.saas.customer_api_token_enc.trim().is_empty()
            && !SecretCrypto::is_encrypted(&incoming.saas.customer_api_token_enc)
        {
            incoming.saas.customer_api_token_enc = self
                .cipher
                .encrypt(incoming.saas.customer_api_token_enc.trim())?;
        }
        if !incoming.cloudflare.api_token_enc.trim().is_empty() {
            self.cipher
                .decrypt(&incoming.cloudflare.api_token_enc)
                .map_err(|_| AppError::bad_request("备份中的 Cloudflare Token 无法使用当前主密钥解密，请先配置 data/secret.key 或重新填写 Token"))?;
        }
        if !incoming.tunnel.token_enc.trim().is_empty() {
            self.cipher
                .decrypt(&incoming.tunnel.token_enc)
                .map_err(|_| AppError::bad_request("备份中的隧道 Token 无法使用当前主密钥解密，请先配置 data/secret.key 或重新填写 Token"))?;
        }
        if !incoming.saas.saas_api_token_enc.trim().is_empty() {
            self.cipher
                .decrypt(&incoming.saas.saas_api_token_enc)
                .map_err(|_| {
                    AppError::bad_request("备份中的 SaaS Token 无法使用当前主密钥解密，请重新填写")
                })?;
        }
        if !incoming.saas.customer_api_token_enc.trim().is_empty() {
            self.cipher
                .decrypt(&incoming.saas.customer_api_token_enc)
                .map_err(|_| {
                    AppError::bad_request(
                        "备份中的客户 Zone Token 无法使用当前主密钥解密，请重新填写",
                    )
                })?;
        }
        normalize_config(&mut incoming)?;
        self.replace(incoming).await
    }

    /// 首次初始化：一次性写入管理员账号、密码、Tunnel Token、API Token 与
    /// Account ID，并同步 Zone 列表。任何一步失败都不会部分落盘。
    pub async fn complete_onboarding(
        &self,
        username: &str,
        password: &str,
        tunnel_token: &str,
        cf_token: &str,
        account_id: &str,
        zones: Vec<ZoneConfig>,
    ) -> AppResult<()> {
        if self.snapshot().await.auth.onboarding_completed {
            return Err(AppError::bad_request("初始化已完成，不能重复提交"));
        }
        let username = username.trim();
        if username.is_empty() || username.chars().count() > 64 {
            return Err(AppError::bad_request("管理员用户名需为 1-64 个字符"));
        }
        validate_password(password)?;
        if tunnel_token.trim().is_empty() {
            return Err(AppError::bad_request("Tunnel Token 不能为空"));
        }
        if cf_token.trim().is_empty() {
            return Err(AppError::bad_request("Cloudflare API Token 不能为空"));
        }
        if account_id.trim().is_empty() {
            return Err(AppError::bad_request("Cloudflare Account ID 不能为空"));
        }

        let password_hash = bcrypt::hash(password, bcrypt::DEFAULT_COST)
            .map_err(|e| AppError::internal(format!("密码哈希失败：{e}")))?;
        let tunnel_enc = self.cipher.encrypt(tunnel_token.trim())?;
        let cf_enc = self.cipher.encrypt(cf_token.trim())?;
        let username = username.to_string();
        let account_id = account_id.trim().to_string();
        self.mutate(|cfg| {
            cfg.auth.username = username;
            cfg.auth.password_hash = password_hash;
            cfg.auth.onboarding_completed = true;
            cfg.tunnel.token_enc = tunnel_enc;
            cfg.cloudflare.api_token_enc = cf_enc;
            cfg.cloudflare.account_id = account_id;
            cfg.cloudflare.zones = zones;
        })
        .await?;

        let completed = self.snapshot().await.auth.onboarding_completed;
        if !completed {
            return Err(AppError::bad_request("初始化已完成，请刷新页面"));
        }
        Ok(())
    }

    /// 恢复默认配置：保留当前用户名，重置密码并返回新密码。
    pub async fn reset_to_default(&self) -> AppResult<String> {
        let current = self.snapshot().await;
        let mut cfg = AppConfig::default();
        cfg.auth.username = current.auth.username.clone();
        let password = random_password(16);
        cfg.auth.password_hash = bcrypt::hash(&password, bcrypt::DEFAULT_COST)
            .map_err(|e| AppError::internal(format!("密码哈希失败：{e}")))?;
        self.replace(cfg).await?;
        Ok(password)
    }
}

fn apply_env_overrides(cfg: &mut AppConfig) -> AppResult<()> {
    if let Ok(port) = std::env::var("CFT_PORT") {
        if !port.trim().is_empty() {
            cfg.server.port = port
                .trim()
                .parse()
                .map_err(|_| AppError::bad_request("环境变量 CFT_PORT 不是合法端口"))?;
        }
    }
    if let Ok(listen) = std::env::var("CFT_LISTEN") {
        if !listen.trim().is_empty() {
            cfg.server.listen = listen.trim().to_string();
        }
    }
    if let Ok(username) = std::env::var("CFT_USERNAME") {
        if !username.trim().is_empty() {
            cfg.auth.username = username.trim().to_string();
        }
    }
    if let Ok(whitelist) = std::env::var("CFT_WHITELIST") {
        if !whitelist.trim().is_empty() {
            cfg.server.whitelist = whitelist
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    Ok(())
}

pub fn validate_password(password: &str) -> AppResult<()> {
    if password.chars().count() < 8 {
        return Err(AppError::bad_request("密码长度至少 8 位"));
    }
    let has_letter = password.chars().any(|c| c.is_ascii_alphabetic());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    if !has_letter || !has_digit {
        return Err(AppError::bad_request("密码需同时包含字母与数字"));
    }
    Ok(())
}

pub fn normalize_config(cfg: &mut AppConfig) -> AppResult<()> {
    cfg.version = CONFIG_VERSION.to_string();
    if cfg.server.port == 0 {
        return Err(AppError::bad_request("监听端口不能为 0"));
    }
    if cfg.server.listen.trim().is_empty() {
        cfg.server.listen = "0.0.0.0".to_string();
    }
    let listen_host = cfg
        .server
        .listen
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if listen_host.parse::<std::net::IpAddr>().is_err() {
        return Err(AppError::bad_request(
            "监听地址必须是合法的 IPv4 或 IPv6 地址",
        ));
    }
    cfg.server.listen = listen_host.to_string();
    if let Some(public_url) = &cfg.server.public_url {
        let public_url = public_url.trim();
        if !public_url.is_empty()
            && !public_url.starts_with("http://")
            && !public_url.starts_with("https://")
        {
            return Err(AppError::bad_request(
                "对外访问地址必须以 http:// 或 https:// 开头",
            ));
        }
    }
    if cfg.auth.username.trim().is_empty() {
        cfg.auth.username = "admin".to_string();
    }
    cfg.auth.username = cfg.auth.username.trim().to_string();
    if cfg.auth.username.chars().count() > 64 {
        return Err(AppError::bad_request("管理员用户名不能超过 64 个字符"));
    }
    cfg.auth.session_timeout_minutes = cfg.auth.session_timeout_minutes.clamp(5, 43_200);
    cfg.auth.remember_days = cfg.auth.remember_days.clamp(1, 3_650);
    cfg.auth.max_login_attempts = cfg.auth.max_login_attempts.clamp(1, 100);
    cfg.auth.lock_minutes = cfg.auth.lock_minutes.clamp(1, 1_440);
    cfg.alerts.silence_minutes = cfg.alerts.silence_minutes.clamp(1, 1_440);
    cfg.speedtest.threads = cfg.speedtest.threads.clamp(1, 128);
    cfg.speedtest.ping_count = cfg.speedtest.ping_count.clamp(1, 10);
    cfg.speedtest.timeout_ms = cfg.speedtest.timeout_ms.clamp(200, 10_000);
    cfg.speedtest.top_n = cfg.speedtest.top_n.clamp(1, 20);
    cfg.speedtest.download_duration_secs = cfg.speedtest.download_duration_secs.clamp(1, 30);
    if !cfg.speedtest.download_url.starts_with("http://")
        && !cfg.speedtest.download_url.starts_with("https://")
    {
        return Err(AppError::bad_request("下载测速地址必须是 http(s) URL"));
    }
    cfg.dns.record_count = cfg.dns.record_count.clamp(1, 10);
    cfg.dns.ttl = cfg.dns.ttl.clamp(60, 86_400);
    cfg.dns.change_threshold = cfg.dns.change_threshold.clamp(1, 20);
    cfg.dns.retry_times = cfg.dns.retry_times.clamp(1, 5);
    cfg.tunnel.connections = cfg.tunnel.connections.clamp(1, 16);
    cfg.tunnel.edge_count = cfg.tunnel.edge_count.clamp(1, 4);
    cfg.tunnel.edge_port = if cfg.tunnel.edge_port == 0 {
        7844
    } else {
        cfg.tunnel.edge_port
    };
    cfg.tunnel.switch_timeout_secs = cfg.tunnel.switch_timeout_secs.clamp(5, 300);
    cfg.tunnel.health_timeout_ms = cfg.tunnel.health_timeout_ms.clamp(500, 30_000);
    if cfg.tunnel.metrics_port != 0 && cfg.tunnel.metrics_port < 1024 {
        cfg.tunnel.metrics_port = 47_222;
    }
    if !matches!(
        cfg.tunnel.loglevel.as_str(),
        "debug" | "info" | "warn" | "error" | "fatal"
    ) {
        cfg.tunnel.loglevel = "info".to_string();
    }
    let version = cfg.tunnel.binary_version.trim().trim_start_matches('v');
    if version != "latest"
        && (version.is_empty()
            || !version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_'))
    {
        return Err(AppError::bad_request(
            "cloudflared 版本号只能为 latest 或类似 2025.8.0 的版本号",
        ));
    }
    cfg.tunnel.binary_version = if version.is_empty() {
        "latest".to_string()
    } else {
        version.to_string()
    };
    if cfg.tunnel.custom_args.len() > 20 {
        cfg.tunnel.custom_args.truncate(20);
    }
    for arg in &mut cfg.tunnel.custom_args {
        let trimmed = arg.trim();
        if trimmed.chars().count() > 200 {
            *arg = trimmed.chars().take(200).collect();
        } else {
            *arg = trimmed.to_string();
        }
    }
    cfg.tunnel.custom_args.retain(|arg| !arg.is_empty());
    cfg.scheduler.health_interval_secs = cfg.scheduler.health_interval_secs.clamp(10, 3600);
    if cfg.scheduler.emergency_backoff.is_empty() {
        cfg.scheduler.emergency_backoff = vec![1, 2, 4, 8, 16, 32, 60];
    }
    cfg.scheduler.emergency_backoff = cfg
        .scheduler
        .emergency_backoff
        .iter()
        .map(|m| (*m).clamp(1, 1440))
        .collect();
    if !matches!(
        cfg.tunnel.protocol.as_str(),
        "auto" | "http2" | "quic" | "http3"
    ) {
        cfg.tunnel.protocol = "http2".to_string();
    }
    cfg.speedtest.cron = crate::common::utils::normalize_cron(&cfg.speedtest.cron)?;
    cfg.dns.cron = crate::common::utils::normalize_cron(&cfg.dns.cron)?;
    cfg.tunnel.cron = crate::common::utils::normalize_cron(&cfg.tunnel.cron)?;
    use std::str::FromStr;
    if cron::Schedule::from_str(&cfg.speedtest.cron).is_err() {
        return Err(AppError::bad_request(format!(
            "测速 cron 表达式无效：{}",
            cfg.speedtest.cron
        )));
    }
    if cron::Schedule::from_str(&cfg.dns.cron).is_err() {
        return Err(AppError::bad_request(format!(
            "DNS cron 表达式无效：{}",
            cfg.dns.cron
        )));
    }
    if cron::Schedule::from_str(&cfg.tunnel.cron).is_err() {
        return Err(AppError::bad_request(format!(
            "隧道优化 cron 表达式无效：{}",
            cfg.tunnel.cron
        )));
    }
    // 白名单与可信上游必须是合法 CIDR。
    for cidr in &cfg.server.whitelist {
        if cidr.parse::<ipnet::IpNet>().is_err() {
            return Err(AppError::bad_request(format!("白名单 CIDR 不合法：{cidr}")));
        }
    }
    for cidr in &cfg.server.trust_proxy {
        if cidr.parse::<ipnet::IpNet>().is_err() {
            return Err(AppError::bad_request(format!(
                "反代信任网段 CIDR 不合法：{cidr}"
            )));
        }
    }

    // SaaS 配置：字段可留空（未配置），一旦填写则做格式归一化。
    {
        let zones = cfg.cloudflare.zones.clone();
        let saas = &mut cfg.saas;
        saas.acceleration_mode = saas.acceleration_mode.trim().to_ascii_lowercase();
        if !matches!(saas.acceleration_mode.as_str(), "cname" | "a") {
            saas.acceleration_mode = "cname".to_string();
        }
        saas.ssl_method = saas.ssl_method.trim().to_ascii_lowercase();
        if !matches!(saas.ssl_method.as_str(), "txt" | "http") {
            saas.ssl_method = "txt".to_string();
        }
        saas.record_count = saas.record_count.clamp(1, 10);
        saas.ttl = saas.ttl.clamp(60, 86_400);
        saas.activation_timeout_secs = saas.activation_timeout_secs.clamp(60, 1_800);
        if saas.verify_expect_status < 100 || saas.verify_expect_status > 599 {
            saas.verify_expect_status = 200;
        }
        let path = saas.verify_path.trim();
        if !path.starts_with('/') || path.contains("..") || path.contains("://") {
            saas.verify_path = "/".to_string();
        } else {
            saas.verify_path = path.to_string();
        }
        if saas.ingress_service.trim().is_empty() {
            saas.ingress_service = "http://127.0.0.1:8080".to_string();
        } else {
            saas.ingress_service = saas.ingress_service.trim().to_string();
        }
        for (id, name) in [
            (&mut saas.saas_zone_id, &mut saas.saas_zone_name),
            (&mut saas.customer_zone_id, &mut saas.customer_zone_name),
        ] {
            *id = id.trim().to_string();
            *name = name.trim().trim_end_matches('.').to_ascii_lowercase();
            if let Some(zone) = zones.iter().find(|zone| zone.id == *id) {
                *name = zone.name.clone();
            }
        }
        for host in [
            &mut saas.public_hostname,
            &mut saas.fallback_origin,
            &mut saas.acceleration_hostname,
        ] {
            if !host.trim().is_empty() {
                *host = crate::common::utils::normalize_domain(host)?;
            }
        }
        if !saas.preferred_target.trim().is_empty() {
            saas.preferred_target = crate::common::utils::normalize_domain(&saas.preferred_target)?;
        }
        saas.preferred_ips = saas
            .preferred_ips
            .iter()
            .map(|ip| ip.trim().to_string())
            .filter(|ip| !ip.is_empty())
            .collect();
        if let Some(source) = &saas.source_domain_id {
            let source = source.trim();
            if source.is_empty() {
                saas.source_domain_id = None;
            } else {
                saas.source_domain_id = Some(source.to_string());
            }
        }
        if !saas.refresh_cron.trim().is_empty() {
            saas.refresh_cron = crate::common::utils::normalize_cron(&saas.refresh_cron)?;
            if std::str::FromStr::from_str(&saas.refresh_cron)
                .map(|_: cron::Schedule| ())
                .is_err()
            {
                return Err(AppError::bad_request(format!(
                    "SaaS 刷新 cron 表达式无效：{}",
                    saas.refresh_cron
                )));
            }
        } else {
            saas.refresh_cron = "0 55 */6 * * *".to_string();
        }
        if saas.last_state.trim().is_empty() {
            saas.last_state = "draft".to_string();
        }
    }

    let mut seen_domains = std::collections::HashSet::new();
    let mut domains = Vec::new();
    for mut domain in std::mem::take(&mut cfg.domains) {
        let name = crate::common::utils::normalize_domain(&domain.domain)?;
        if !seen_domains.insert(name.clone()) {
            continue;
        }
        domain.domain = name;
        if domain.id.trim().is_empty() {
            domain.id = uuid::Uuid::new_v4().simple().to_string();
        }
        if domain.group.trim().is_empty() {
            domain.group = "默认".to_string();
        }
        if let Some(record_name) = &domain.record_name {
            if record_name.trim().is_empty() {
                domain.record_name = None;
            } else {
                domain.record_name = Some(record_name.trim().to_string());
            }
        }
        domains.push(domain);
        if domains.len() >= 2_000 {
            break;
        }
    }
    cfg.domains = domains;
    let domain_ids: std::collections::HashSet<String> =
        cfg.domains.iter().map(|d| d.id.clone()).collect();
    for domain in &mut cfg.domains {
        domain.record_count = domain.record_count.map(|count| count.clamp(1, 10));
        if let Some(source) = &domain.source_domain_id {
            let source = source.trim();
            if source.is_empty() || source == domain.id || !domain_ids.contains(source) {
                domain.source_domain_id = None;
            } else {
                domain.source_domain_id = Some(source.to_string());
            }
        }
    }

    let mut seen_zones = std::collections::HashSet::new();
    cfg.cloudflare.zones.retain_mut(|zone| {
        let id = zone.id.trim().to_string();
        let name = zone.name.trim().trim_end_matches('.').to_ascii_lowercase();
        if id.is_empty() || name.is_empty() || !seen_zones.insert(id.clone()) {
            return false;
        }
        zone.id = id;
        zone.name = name;
        true
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[tokio::test]
    async fn onboarding_persists_encrypted_credentials_and_flag() {
        let dir = std::env::temp_dir().join(format!("cft-onboarding-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let (manager, generated) = ConfigManager::init(dir.clone()).await.unwrap();
        assert!(generated.is_some());
        assert!(!manager.snapshot().await.auth.onboarding_completed);

        let zone = ZoneConfig {
            id: "zone-id".to_string(),
            name: "example.com".to_string(),
            status: "active".to_string(),
            enabled: true,
            synced_at: Some(Utc::now()),
        };
        manager
            .complete_onboarding(
                "newadmin",
                "NewPass123",
                "tunnel-secret",
                "api-secret",
                "account-id",
                vec![zone],
            )
            .await
            .unwrap();

        let cfg = manager.snapshot().await;
        assert!(cfg.auth.onboarding_completed);
        assert_eq!(cfg.auth.username, "newadmin");
        assert!(bcrypt::verify("NewPass123", &cfg.auth.password_hash).unwrap());
        assert!(cfg.tunnel.token_enc.starts_with("enc:v1:"));
        assert!(cfg.cloudflare.api_token_enc.starts_with("enc:v1:"));
        assert!(!cfg.tunnel.token_enc.contains("tunnel-secret"));
        assert_eq!(cfg.cloudflare.account_id, "account-id");
        assert_eq!(cfg.cloudflare.zones.len(), 1);
        assert!(manager
            .complete_onboarding(
                "again",
                "NewPass123",
                "tunnel-secret",
                "api-secret",
                "account-id",
                Vec::new(),
            )
            .await
            .is_err());

        let raw = tokio::fs::read_to_string(dir.join("config.json"))
            .await
            .unwrap();
        assert!(!raw.contains("tunnel-secret"));
        assert!(!raw.contains("api-secret"));
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
}
