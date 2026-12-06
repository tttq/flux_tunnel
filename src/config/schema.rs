//! 配置数据结构定义。
//!
//! 所有配置统一保存在 `data/config.json`，文件内敏感字段（Cloudflare Token、
//! 隧道 Token）以 AES-256-GCM 密文形式存储，字段名以 `_enc` 结尾。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: &str = "1.0.2";

/// 应用全量配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: String,
    pub server: ServerConfig,
    pub auth: AuthConfig,
    pub speedtest: SpeedtestConfig,
    pub dns: DnsConfig,
    pub cloudflare: CloudflareConfig,
    pub tunnel: TunnelConfig,
    pub scheduler: SchedulerConfig,
    pub alerts: AlertConfig,
    pub ui: UiConfig,
    pub domains: Vec<DomainConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION.to_string(),
            server: ServerConfig::default(),
            auth: AuthConfig::default(),
            speedtest: SpeedtestConfig::default(),
            dns: DnsConfig::default(),
            cloudflare: CloudflareConfig::default(),
            tunnel: TunnelConfig::default(),
            scheduler: SchedulerConfig::default(),
            alerts: AlertConfig::default(),
            ui: UiConfig::default(),
            domains: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn find_domain(&self, id: &str) -> Option<&DomainConfig> {
        self.domains.iter().find(|d| d.id == id)
    }

    /// 根据完整域名匹配最长的 Cloudflare Zone。
    pub fn zone_for_domain(&self, domain: &str) -> Option<&ZoneConfig> {
        let domain = domain.trim_end_matches('.').to_ascii_lowercase();
        self.cloudflare
            .zones
            .iter()
            .filter(|z| {
                let zone = z.name.trim_end_matches('.').to_ascii_lowercase();
                domain == zone || domain.ends_with(&format!(".{zone}"))
            })
            .max_by_key(|z| z.name.len())
    }

    /// 计算域名的记录名：完整域名相对 Zone 的前缀，根域名返回 `@`。
    pub fn record_name_for(&self, domain: &str) -> (Option<String>, String) {
        let fqdn = domain.trim_end_matches('.').to_ascii_lowercase();
        if let Some(zone) = self.zone_for_domain(&fqdn) {
            let zone_name = zone.name.trim_end_matches('.').to_ascii_lowercase();
            if fqdn == zone_name {
                (Some(zone.id.clone()), "@".to_string())
            } else {
                let prefix = fqdn.trim_end_matches(&format!(".{zone_name}"));
                (Some(zone.id.clone()), prefix.to_string())
            }
        } else {
            (None, "@".to_string())
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// 监听地址，默认仅监听所有网卡，访问控制由白名单负责。
    pub listen: String,
    pub port: u16,
    /// CIDR 白名单。为空时仅允许回环与局域网地址。
    pub whitelist: Vec<String>,
    /// 可信反向代理网段，命中后从 X-Forwarded-For 提取真实客户端 IP。
    pub trust_proxy: Vec<String>,
    /// 对外访问地址，用于展示与告警链接，可留空。
    pub public_url: Option<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0".to_string(),
            port: 8710,
            whitelist: Vec::new(),
            trust_proxy: vec!["127.0.0.1/32".to_string(), "::1/128".to_string()],
            public_url: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    pub username: String,
    /// bcrypt 哈希，绝不向前端或日志输出。
    pub password_hash: String,
    pub session_timeout_minutes: u64,
    pub remember_days: u64,
    pub max_login_attempts: u32,
    pub lock_minutes: u64,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            username: "admin".to_string(),
            password_hash: String::new(),
            session_timeout_minutes: 120,
            remember_days: 7,
            max_login_attempts: 5,
            lock_minutes: 10,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeedtestConfig {
    pub enabled: bool,
    /// 标准 6 段 cron（秒 分 时 日 月 周），也兼容 5 段写法。
    pub cron: String,
    pub threads: usize,
    pub ping_count: u32,
    pub timeout_ms: u64,
    /// 节点 TCP 探测端口，Cloudflare 边缘为 443。
    pub probe_port: u16,
    pub download_enabled: bool,
    pub download_duration_secs: u64,
    pub download_url: String,
    pub top_n: usize,
    /// 地区过滤，如 ["HKG", "NRT"]，为空表示不过滤。
    pub region_filter: Vec<String>,
    /// 仅测速 Cloudflare 官方 IPv4 段，避免解析到未代理源站。
    pub cf_ip_filter: bool,
    /// 是否请求 Cloudflare /meta 获取节点地区信息。
    pub meta_enabled: bool,
}

impl Default for SpeedtestConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cron: "0 30 */6 * * *".to_string(),
            threads: 16,
            ping_count: 4,
            timeout_ms: 2000,
            probe_port: 443,
            download_enabled: true,
            download_duration_secs: 4,
            download_url: "https://speed.cloudflare.com/__down?bytes=52428800".to_string(),
            top_n: 5,
            region_filter: Vec::new(),
            cf_ip_filter: true,
            meta_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DnsConfig {
    pub enabled: bool,
    /// 测速完成后是否自动写入 Cloudflare 解析。
    pub auto_update: bool,
    /// 每个域名维护的 A 记录数量。
    pub record_count: usize,
    pub ttl: u32,
    /// IP 变更数量超过该阈值时触发二次校验。
    pub change_threshold: usize,
    pub retry_times: u32,
    pub cron: String,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_update: true,
            record_count: 2,
            ttl: 300,
            change_threshold: 3,
            retry_times: 3,
            cron: "0 40 */6 * * *".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudflareConfig {
    /// AES 加密后的 API Token，格式 `enc:v1:...`。
    #[serde(rename = "api_token_enc")]
    pub api_token_enc: String,
    /// Cloudflare Account ID，用于列出账号下的 Tunnel。
    pub account_id: String,
    pub zones: Vec<ZoneConfig>,
}

impl Default for CloudflareConfig {
    fn default() -> Self {
        Self {
            api_token_enc: String::new(),
            account_id: String::new(),
            zones: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneConfig {
    pub id: String,
    pub name: String,
    pub status: String,
    pub enabled: bool,
    pub synced_at: Option<DateTime<Utc>>,
}

impl Default for ZoneConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            status: "active".to_string(),
            enabled: true,
            synced_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelConfig {
    pub enabled: bool,
    /// AES 加密后的隧道 Token。
    #[serde(rename = "token_enc")]
    pub token_enc: String,
    /// auto / http2 / quic / http3（http3 等价于 quic 传输）。
    pub protocol: String,
    pub connections: u32,
    /// 注入的最优边缘节点数量（Top 1~2）。
    pub edge_count: usize,
    pub edge_port: u16,
    pub auto_optimize: bool,
    pub auto_start: bool,
    pub auto_update: bool,
    pub loglevel: String,
    /// latest 或具体版本号，如 2025.8.0。
    pub binary_version: String,
    /// cloudflared metrics 端口，0 表示关闭。
    pub metrics_port: u16,
    pub switch_timeout_secs: u64,
    pub health_timeout_ms: u64,
    /// 追加到 cloudflared 的自定义参数。
    pub custom_args: Vec<String>,
    /// 仅使用已有测速结果做隧道节点优化的 Cron。
    pub cron: String,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            token_enc: String::new(),
            protocol: "http2".to_string(),
            connections: 8,
            edge_count: 2,
            edge_port: 7844,
            auto_optimize: true,
            auto_start: false,
            auto_update: true,
            loglevel: "info".to_string(),
            binary_version: "latest".to_string(),
            metrics_port: 47222,
            switch_timeout_secs: 20,
            health_timeout_ms: 3000,
            custom_args: Vec::new(),
            cron: "0 50 */6 * * *".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SchedulerConfig {
    pub enabled: bool,
    pub guardian_enabled: bool,
    /// 健康探测周期（秒）。
    pub health_interval_secs: u64,
    /// 全部节点失效后的指数退避分钟序列。
    pub emergency_backoff: Vec<u64>,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            guardian_enabled: true,
            health_interval_secs: 60,
            emergency_backoff: vec![1, 2, 4, 8, 16, 32, 60],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertConfig {
    pub enabled: bool,
    pub channels: Vec<AlertChannel>,
    /// node_switch / tunnel_down / update_failed / speedtest_error
    pub events: Vec<String>,
    pub silence_minutes: u64,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            channels: Vec::new(),
            events: vec![
                "node_switch".to_string(),
                "tunnel_down".to_string(),
                "update_failed".to_string(),
                "speedtest_error".to_string(),
            ],
            silence_minutes: 10,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertChannel {
    pub id: String,
    pub name: String,
    /// webhook / wecom / dingtalk / email
    pub kind: String,
    pub url: String,
    pub enabled: bool,
}

impl Default for AlertChannel {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: "webhook".to_string(),
            url: String::new(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DomainConfig {
    pub id: String,
    pub domain: String,
    pub group: String,
    pub enabled: bool,
    pub auto_dns: bool,
    /// 单域名覆盖全局 A 记录数量；为空时使用 dns.record_count。
    pub record_count: Option<usize>,
    /// 关联测速源域名 ID；为空时使用本域名自身的测速结果。
    pub source_domain_id: Option<String>,
    /// 手工指定记录名，留空则按 Zone 自动推断。
    pub record_name: Option<String>,
    pub zone_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_test_at: Option<DateTime<Utc>>,
    pub last_best_ip: Option<String>,
}

impl Default for DomainConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            domain: String::new(),
            group: "默认".to_string(),
            enabled: true,
            auto_dns: true,
            record_count: None,
            source_domain_id: None,
            record_name: None,
            zone_id: None,
            created_at: Utc::now(),
            last_test_at: None,
            last_best_ip: None,
        }
    }
}

impl DomainConfig {
    pub fn new(domain: &str, group: &str) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            domain: domain.trim().trim_end_matches('.').to_ascii_lowercase(),
            group: if group.trim().is_empty() {
                "默认".to_string()
            } else {
                group.trim().to_string()
            },
            ..Default::default()
        }
    }

    /// 用于 Cloudflare 的记录名：优先手工配置，否则按 Zone 推断。
    pub fn record_name(&self, cfg: &AppConfig) -> String {
        if let Some(name) = &self.record_name {
            if !name.trim().is_empty() {
                return name.trim().to_string();
            }
        }
        cfg.record_name_for(&self.domain).1
    }

    pub fn zone_id(&self, cfg: &AppConfig) -> Option<String> {
        self.zone_id
            .clone()
            .or_else(|| cfg.zone_for_domain(&self.domain).map(|z| z.id.clone()))
    }
}
