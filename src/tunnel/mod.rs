//! 内置 Cloudflare Tunnel 管控模块。

pub mod binary;
pub mod config;
pub mod health;
pub mod process;
pub mod switch;
pub mod token;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, RwLock};

use crate::cloudflare_dns::client::{CfClient, CfTunnel};
use crate::common::error::{AppError, AppResult};
use crate::common::log::{LogEntry, LogStore};
use crate::common::utils::{atomic_write, short_id};
use crate::config::ConfigManager;
use crate::speedtest::history::NodeResult;

use process::{ProcessStatus, TunnelProcess};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelOp {
    pub id: String,
    pub time: DateTime<Utc>,
    pub action: String,
    pub detail: String,
    pub result: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TunnelStatus {
    pub enabled: bool,
    pub running: bool,
    pub healthy: bool,
    pub desired_running: bool,
    pub token_set: bool,
    pub process_id: Option<String>,
    pub pid: Option<u32>,
    pub started_at: Option<DateTime<Utc>>,
    pub uptime_secs: u64,
    pub edges: Vec<String>,
    pub connected_edges: Vec<String>,
    pub connections: usize,
    pub protocol: String,
    pub metrics_port: u16,
    pub loglevel: String,
    pub configured_connections: u32,
    pub configured_edges: usize,
    pub requests_total: Option<u64>,
    pub restarts: u32,
    pub last_error: Option<String>,
    pub binary_path: Option<String>,
    pub binary_version: Option<String>,
    pub binary_source: Option<String>,
    pub auto_optimize: bool,
}

/// Cloudflare 账号侧隧道信息。Tunnel Token 足以启动连接，但要读取隧道名称、
/// 状态与配置，必须额外配置具备 Cloudflare Tunnel:Read 权限的 API Token。
#[derive(Debug, Clone, Serialize)]
pub struct TunnelCloudflareInfo {
    pub tunnel_token_set: bool,
    pub api_token_set: bool,
    pub account_id: Option<String>,
    pub tunnel_id: Option<String>,
    pub tunnel_name: Option<String>,
    pub tunnel_status: Option<String>,
    pub connections: usize,
    pub configuration_loaded: bool,
    pub ingress_rules: usize,
    pub error: Option<String>,
}

/// Cloudflare 账号下的隧道摘要，用于「内网穿透」列表。
#[derive(Debug, Clone, Serialize)]
pub struct CloudflareTunnelSummary {
    pub id: String,
    pub name: String,
    pub status: String,
    pub created_at: Option<DateTime<Utc>>,
    pub connections: usize,
    pub config_src: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudflareTunnelList {
    pub account_id: String,
    pub current_tunnel_id: Option<String>,
    pub tunnels: Vec<CloudflareTunnelSummary>,
}

/// Cloudflare 隧道的一条 ingress（应用路由）。
#[derive(Debug, Clone, Serialize)]
pub struct CloudflareIngressRule {
    pub hostname: Option<String>,
    pub path: Option<String>,
    pub service: String,
    pub origin_request: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudflareTunnelDetail {
    pub account_id: String,
    pub tunnel: CloudflareTunnelSummary,
    pub routes: Vec<CloudflareIngressRule>,
    pub config_loaded: bool,
    pub token_available: bool,
    pub error: Option<String>,
}

fn summarize_tunnel(tunnel: CfTunnel, current_id: Option<&str>) -> CloudflareTunnelSummary {
    let config_src = if tunnel.config_src.trim().is_empty() {
        "unknown".to_string()
    } else {
        tunnel.config_src
    };
    CloudflareTunnelSummary {
        is_current: current_id.is_some_and(|id| id == tunnel.id.as_str()),
        id: tunnel.id,
        name: tunnel.name,
        status: tunnel.status,
        created_at: tunnel.created_at,
        connections: tunnel.connections.len(),
        config_src,
    }
}

fn normalize_ingress_path(input: &str) -> AppResult<String> {
    let value = input.trim();
    if value.is_empty() || value == "/" {
        return Ok(String::new());
    }
    if !value.starts_with('/') {
        return Err(AppError::bad_request("路径必须以 / 开头，例如 /api/*"));
    }
    if value.len() > 256
        || value.chars().any(|ch| ch.is_whitespace())
        || value.contains('?')
        || value.contains('#')
    {
        return Err(AppError::bad_request(
            "路径不合法：不能包含空格、? 或 #，长度不超过 256",
        ));
    }
    Ok(value.to_string())
}

fn validate_ingress_service(input: &str) -> AppResult<String> {
    let value = input.trim();
    if value.is_empty() {
        return Err(AppError::bad_request("本地服务地址不能为空"));
    }
    if value.len() > 512
        || value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(AppError::bad_request("本地服务地址不合法"));
    }
    if let Some(code) = value.strip_prefix("http_status:") {
        let code = code.trim();
        if code.len() != 3
            || code
                .parse::<u16>()
                .map(|n| !(100..=599).contains(&n))
                .unwrap_or(true)
        {
            return Err(AppError::bad_request(
                "http_status 必须是 100–599 的三位状态码，例如 http_status:404",
            ));
        }
        return Ok(value.to_string());
    }
    if let Some(path) = value.strip_prefix("unix:") {
        if path.trim().is_empty() {
            return Err(AppError::bad_request("unix: 后需要填写本地 socket 路径"));
        }
        return Ok(value.to_string());
    }
    let scheme = value
        .split_once("://")
        .map(|(scheme, _)| scheme.to_ascii_lowercase());
    let Some(scheme) = scheme else {
        return Err(AppError::bad_request(
            "服务地址需要包含协议，例如 http://127.0.0.1:8080、https://...、ssh://...",
        ));
    };
    if !matches!(
        scheme.as_str(),
        "http" | "https" | "tcp" | "ssh" | "rdp" | "smb"
    ) {
        return Err(AppError::bad_request(format!(
            "不支持的服务协议 {scheme}；支持 http/https/tcp/ssh/rdp/smb/unix/http_status"
        )));
    }
    let parsed = reqwest::Url::parse(value)
        .map_err(|err| AppError::bad_request(format!("服务地址解析失败：{err}")))?;
    if parsed.host_str().is_none() {
        return Err(AppError::bad_request("服务地址缺少主机名或 IP"));
    }
    if !matches!(scheme.as_str(), "http" | "https") && parsed.port().is_none() {
        return Err(AppError::bad_request(format!(
            "{scheme}:// 服务地址需要显式端口，例如 {scheme}://127.0.0.1:22"
        )));
    }
    Ok(value.to_string())
}

fn extract_tunnel_config(value: &Value) -> AppResult<Value> {
    let candidate = match value.get("config") {
        Some(Value::Object(_)) => value
            .get("config")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
        Some(Value::String(raw)) => {
            let raw = raw.trim();
            if raw.is_empty() {
                serde_json::json!({ "ingress": [] })
            } else {
                serde_json::from_str::<Value>(raw).map_err(|err| {
                    AppError::upstream(format!(
                        "Cloudflare 返回的隧道配置是 JSON 字符串但无法解析：{err}"
                    ))
                })?
            }
        }
        Some(Value::Null) => {
            if value.get("ingress").is_some() {
                value.clone()
            } else {
                // 隧道尚未配置 ingress 时 API 可能返回 config:null；从空配置开始，
                // 而不是把 account_id/config 等元数据当成配置写回。
                serde_json::json!({ "ingress": [] })
            }
        }
        Some(other) => {
            return Err(AppError::upstream(format!(
                "Cloudflare 返回的隧道配置类型异常（{}），已拒绝覆盖以免损坏配置",
                json_type_name(other)
            )))
        }
        None if value.is_string() => {
            let raw = value.as_str().unwrap_or_default().trim();
            serde_json::from_str::<Value>(raw).map_err(|err| {
                AppError::upstream(format!(
                    "Cloudflare 返回的隧道配置是 JSON 字符串但无法解析：{err}"
                ))
            })?
        }
        None => value.clone(),
    };
    if candidate.as_object().is_none() {
        return Err(AppError::upstream(
            "Cloudflare 返回的隧道配置不是对象，已拒绝覆盖以免损坏配置",
        ));
    }
    let mut candidate = candidate;
    if candidate.get("ingress").is_none() {
        if let Some(object) = candidate.as_object_mut() {
            object.insert("ingress".to_string(), Value::Array(Vec::new()));
        }
    }
    Ok(candidate)
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// 将 Cloudflare `configurations` 响应转换为路由列表，兼容
/// `{config:{ingress:[...]}}` 与直接 `{ingress:[...]}` 两种返回结构。
fn parse_ingress_rules(value: &Value) -> Vec<CloudflareIngressRule> {
    let rules = value
        .pointer("/config/ingress")
        .or_else(|| value.get("ingress"))
        .and_then(Value::as_array);
    rules
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let service = item
                        .get("service")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if service.is_empty() {
                        return None;
                    }
                    let hostname = item
                        .get("hostname")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string);
                    let path = item
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string);
                    let origin_request = item
                        .get("originRequest")
                        .or_else(|| item.get("origin_request"))
                        .cloned()
                        .filter(|value| {
                            value
                                .as_object()
                                .map(|object| !object.is_empty())
                                .unwrap_or(false)
                        });
                    Some(CloudflareIngressRule {
                        hostname,
                        path,
                        service,
                        origin_request,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

struct Runtime {
    process: Option<Arc<TunnelProcess>>,
}

pub struct TunnelManager {
    config: ConfigManager,
    logs: Arc<LogStore>,
    runtime: RwLock<Runtime>,
    binary_path: RwLock<Option<PathBuf>>,
    binary_version: RwLock<Option<String>>,
    desired_running: AtomicBool,
    restarts: AtomicU32,
    consecutive_failures: AtomicU32,
    last_error: RwLock<Option<String>>,
    last_edges: RwLock<Vec<String>>,
    switch_lock: AsyncMutex<()>,
    ops: RwLock<VecDeque<TunnelOp>>,
    ops_path: PathBuf,
    generation: AtomicU64,
    last_attempt: Mutex<Instant>,
}

impl TunnelManager {
    pub async fn new(config: ConfigManager, logs: Arc<LogStore>) -> Arc<Self> {
        let ops_path = config.data_dir().join("tunnel_ops.json");
        let mut ops: VecDeque<TunnelOp> = if ops_path.exists() {
            tokio::fs::read_to_string(&ops_path)
                .await
                .ok()
                .and_then(|text| serde_json::from_str::<Vec<TunnelOp>>(&text).ok())
                .map(|items| items.into())
                .unwrap_or_default()
        } else {
            VecDeque::new()
        };
        ops.truncate(200);
        let data_dir = config.data_dir().to_path_buf();
        let (binary_path, binary_version) =
            if let Some((path, _)) = binary::resolve_existing(&config) {
                let version = binary::detect_version(&path).await.or_else(|| {
                    std::fs::read_to_string(data_dir.join("bin").join("version.txt"))
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                });
                (Some(path), version)
            } else {
                (None, None)
            };
        Arc::new(Self {
            config,
            logs,
            runtime: RwLock::new(Runtime { process: None }),
            binary_path: RwLock::new(binary_path),
            binary_version: RwLock::new(binary_version),
            desired_running: AtomicBool::new(false),
            restarts: AtomicU32::new(0),
            consecutive_failures: AtomicU32::new(0),
            last_error: RwLock::new(None),
            last_edges: RwLock::new(Vec::new()),
            switch_lock: AsyncMutex::new(()),
            ops: RwLock::new(ops),
            ops_path,
            generation: AtomicU64::new(0),
            last_attempt: Mutex::new(Instant::now() - Duration::from_secs(120)),
        })
    }

    async fn ensure_binary(&self, force: bool) -> AppResult<PathBuf> {
        let path = binary::ensure_binary(&self.config, &self.logs, force).await?;
        {
            let mut cache = self.binary_path.write().await;
            *cache = Some(path.clone());
        }
        if let Some(version) = binary::detect_version(&path).await {
            *self.binary_version.write().await = Some(version);
        }
        Ok(path)
    }

    pub async fn binary_info(&self) -> AppResult<binary::BinaryInfo> {
        let info = binary::binary_info(&self.config, &self.logs).await?;
        if let Some(path) = info.path.as_deref() {
            *self.binary_path.write().await = Some(PathBuf::from(path));
        }
        if info.version.is_some() {
            *self.binary_version.write().await = info.version.clone();
        }
        Ok(info)
    }

    /// 通过 Tunnel Token 中的账号/隧道 ID 读取 Cloudflare 侧隧道名称与状态。
    /// 该操作只读，不依赖 cloudflared 进程是否已启动。
    pub async fn cloudflare_info(&self) -> TunnelCloudflareInfo {
        let cfg = self.config.snapshot().await;
        let mut info = TunnelCloudflareInfo {
            tunnel_token_set: !cfg.tunnel.token_enc.trim().is_empty(),
            api_token_set: !cfg.cloudflare.api_token_enc.trim().is_empty(),
            account_id: if cfg.cloudflare.account_id.trim().is_empty() {
                None
            } else {
                Some(cfg.cloudflare.account_id.trim().to_string())
            },
            tunnel_id: None,
            tunnel_name: None,
            tunnel_status: None,
            connections: 0,
            configuration_loaded: false,
            ingress_rules: 0,
            error: None,
        };

        let tunnel_token = match self.config.tunnel_token().await {
            Ok(token) => token,
            Err(error) => {
                info.error = Some(error.to_string());
                return info;
            }
        };
        let claims = match token::parse_tunnel_token(&tunnel_token) {
            Ok(claims) => claims,
            Err(error) => {
                info.error = Some(error.to_string());
                return info;
            }
        };
        info.account_id = Some(claims.a.clone());
        info.tunnel_id = Some(claims.t.clone());

        if !info.api_token_set {
            info.error = Some(
                "尚未配置 Cloudflare 账号 API Token。Tunnel Token 只负责连接，读取隧道名称与配置需要额外配置具备 Cloudflare Tunnel:Read 权限的 API Token。"
                    .to_string(),
            );
            return info;
        }

        let token = match self.config.cf_token().await {
            Ok(token) => token,
            Err(error) => {
                info.error = Some(error.to_string());
                return info;
            }
        };
        let client = CfClient::new(token);
        match client.get_tunnel(&claims.a, &claims.t).await {
            Ok(tunnel) => {
                info.tunnel_name = Some(tunnel.name);
                info.tunnel_status = Some(tunnel.status);
                info.connections = tunnel.connections.len();
            }
            Err(error) => {
                info.error = Some(format!(
                    "读取 Cloudflare 隧道信息失败：{error}。请确认账号 API Token 具备 Cloudflare Tunnel:Read 权限"
                ));
                return info;
            }
        }

        // 配置读取失败不影响隧道名称展示，单独保留提示即可。
        if let Ok(config) = client.get_tunnel_configuration(&claims.a, &claims.t).await {
            info.configuration_loaded = true;
            let ingress = config
                .get("config")
                .and_then(|value| value.get("ingress"))
                .or_else(|| config.get("ingress"))
                .and_then(|value| value.as_array());
            info.ingress_rules = ingress.map(|rules| rules.len()).unwrap_or(0);
        }
        info
    }

    /// 当前 Tunnel Token 所属账号 ID；优先使用配置中的 Account ID。
    pub async fn cloudflare_account_id(&self) -> AppResult<String> {
        let cfg = self.config.snapshot().await;
        if !cfg.cloudflare.account_id.trim().is_empty() {
            return Ok(cfg.cloudflare.account_id.trim().to_string());
        }
        let token =
            match self.config.tunnel_token().await {
                Ok(token) => token,
                Err(_) => return Err(AppError::bad_request(
                    "尚未配置 Cloudflare Account ID，且没有 Tunnel Token 可解析；请填写 Account ID",
                )),
            };
        let claims = token::parse_tunnel_token(&token)?;
        Ok(claims.a)
    }

    async fn current_tunnel_claims(&self) -> Option<token::TunnelTokenClaims> {
        let token = self.config.tunnel_token().await.ok()?;
        token::parse_tunnel_token(&token).ok()
    }

    /// 列出 Cloudflare 账号下的所有 Tunnel，用于「内网穿透」选择。
    pub async fn list_cloudflare_tunnels(&self) -> AppResult<CloudflareTunnelList> {
        let cfg = self.config.snapshot().await;
        if cfg.cloudflare.api_token_enc.trim().is_empty() {
            return Err(AppError::bad_request(
                "尚未配置 Cloudflare 账号 API Token，无法读取隧道列表",
            ));
        }
        let account_id = self.cloudflare_account_id().await?;
        let api_token = self.config.cf_token().await?;
        let client = CfClient::new(api_token);
        let tunnels = client.list_tunnels(&account_id).await?;
        let current_id = self.current_tunnel_claims().await.map(|claims| claims.t);
        let items = tunnels
            .into_iter()
            .map(|tunnel| summarize_tunnel(tunnel, current_id.as_deref()))
            .collect();
        Ok(CloudflareTunnelList {
            account_id,
            current_tunnel_id: current_id,
            tunnels: items,
        })
    }

    /// 读取指定隧道及其远程 ingress（应用路由）。
    pub async fn cloudflare_tunnel_detail(
        &self,
        tunnel_id: &str,
    ) -> AppResult<CloudflareTunnelDetail> {
        let tunnel_id = tunnel_id.trim();
        if tunnel_id.is_empty() {
            return Err(AppError::bad_request("隧道 ID 不能为空"));
        }
        let cfg = self.config.snapshot().await;
        if cfg.cloudflare.api_token_enc.trim().is_empty() {
            return Err(AppError::bad_request(
                "尚未配置 Cloudflare 账号 API Token，无法读取隧道详情",
            ));
        }
        let account_id = self.cloudflare_account_id().await?;
        let api_token = self.config.cf_token().await?;
        let client = CfClient::new(api_token);
        let tunnel = client.get_tunnel(&account_id, tunnel_id).await?;
        let current_id = self.current_tunnel_claims().await.map(|claims| claims.t);
        let summary = summarize_tunnel(tunnel, current_id.as_deref());
        let mut routes = Vec::new();
        let mut config_loaded = false;
        let mut error = None;
        match client
            .get_tunnel_configuration(&account_id, tunnel_id)
            .await
        {
            Ok(value) => {
                config_loaded = true;
                routes = parse_ingress_rules(&value);
            }
            Err(err) => {
                error = Some(format!(
                    "读取 ingress 配置失败：{err}。请确认 API Token 具备 Cloudflare Tunnel:Read 权限，且该隧道使用 Cloudflare 远程配置"
                ));
            }
        }
        // 读取 Token 需要 Cloudflare Tunnel:Write；只读账号在这里失败不影响路由展示。
        let token_available = client
            .get_tunnel_token(&account_id, tunnel_id)
            .await
            .map(|token| !token.trim().is_empty())
            .unwrap_or(false);
        Ok(CloudflareTunnelDetail {
            account_id,
            tunnel: summary,
            routes,
            config_loaded,
            token_available,
            error,
        })
    }

    /// 新增或修改一条 Cloudflare 远程 ingress（公网主机名 → 本地服务）。
    ///
    /// `original_hostname` / `original_path` 用于编辑时定位旧规则；为空表示新增。
    /// 会保留 ingress 中的其他规则，并确保 catch-all 始终位于最后。
    #[allow(clippy::too_many_arguments)]
    pub async fn save_cloudflare_route(
        &self,
        tunnel_id: &str,
        hostname: &str,
        path: &str,
        service: &str,
        original_hostname: Option<&str>,
        original_path: Option<&str>,
    ) -> AppResult<CloudflareTunnelDetail> {
        let tunnel_id = tunnel_id.trim();
        if tunnel_id.is_empty() {
            return Err(AppError::bad_request("隧道 ID 不能为空"));
        }
        let hostname = crate::saas::normalize_hostname(hostname)?;
        let path = normalize_ingress_path(path)?;
        let service = validate_ingress_service(service)?;
        let cfg = self.config.snapshot().await;
        if cfg.cloudflare.api_token_enc.trim().is_empty() {
            return Err(AppError::bad_request(
                "尚未配置 Cloudflare 账号 API Token，无法写入应用路由",
            ));
        }
        let account_id = self.cloudflare_account_id().await?;
        let api_token = self.config.cf_token().await?;
        let client = CfClient::new(api_token);
        let tunnel = client.get_tunnel(&account_id, tunnel_id).await?;
        if tunnel.config_src.eq_ignore_ascii_case("local") {
            return Err(AppError::bad_request(
                "该隧道使用本地配置（config_src=local），Cloudflare 远程 ingress 不会生效；请先在 Tunnel 侧改用远程配置",
            ));
        }

        let current = client
            .get_tunnel_configuration(&account_id, tunnel_id)
            .await
            .map_err(|err| {
                AppError::upstream(format!(
                    "读取 ingress 失败：{err}。写入路由需要 Cloudflare Tunnel:Write 权限"
                ))
            })?;
        let mut config = extract_tunnel_config(&current)?;
        let mut replaced_origin = None;
        {
            let ingress = config
                .as_object_mut()
                .expect("extract_tunnel_config 已保证对象")
                .entry("ingress")
                .or_insert_with(|| Value::Array(Vec::new()));
            if !ingress.is_array() {
                return Err(AppError::upstream("Cloudflare ingress 不是数组，拒绝覆盖"));
            }
            let rules = ingress.as_array_mut().expect("已检查数组");
            let old_host = original_hostname
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_ascii_lowercase());
            let old_path = original_path
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .and_then(|value| normalize_ingress_path(value).ok());
            let mut catch_all = None;
            rules.retain(|rule| {
                let rule_host = rule
                    .get("hostname")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                let rule_path = rule
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let rule_path = normalize_ingress_path(&rule_path).unwrap_or(rule_path);
                if rule_host.is_empty() {
                    if catch_all.is_none() {
                        catch_all = Some(rule.clone());
                    }
                    return false;
                }
                let matches_original = old_host
                    .as_deref()
                    .map(|host| {
                        rule_host == host && rule_path == old_path.clone().unwrap_or_default()
                    })
                    .unwrap_or(false);
                let matches_new = rule_host == hostname && rule_path == path;
                if (matches_original || matches_new) && replaced_origin.is_none() {
                    replaced_origin = rule
                        .get("originRequest")
                        .or_else(|| rule.get("origin_request"))
                        .cloned();
                }
                !(matches_original || matches_new)
            });
            if rules.len() >= 64 {
                return Err(AppError::bad_request(
                    "该隧道 ingress 规则已达 64 条，请先清理不再使用的路由",
                ));
            }
            let mut route = serde_json::Map::new();
            route.insert("hostname".to_string(), Value::String(hostname.clone()));
            if !path.is_empty() {
                route.insert("path".to_string(), Value::String(path.clone()));
            }
            route.insert("service".to_string(), Value::String(service.clone()));
            if let Some(origin) = replaced_origin {
                route.insert("originRequest".to_string(), origin);
            }
            rules.push(Value::Object(route));
            rules.push(
                catch_all.unwrap_or_else(|| serde_json::json!({ "service": "http_status:404" })),
            );
        }

        client
            .update_tunnel_configuration(&account_id, tunnel_id, config)
            .await
            .map_err(|err| {
                AppError::upstream(format!(
                    "写入 ingress 失败：{err}。请确认 API Token 具备 Cloudflare Tunnel:Write 权限"
                ))
            })?;
        self.push_op(
            "更新应用路由",
            format!(
                "隧道 {}：{} {} → {}",
                tunnel_id,
                hostname,
                if path.is_empty() { "/" } else { path.as_str() },
                service
            ),
            "success",
        )
        .await;
        self.cloudflare_tunnel_detail(tunnel_id).await
    }

    /// 删除指定 Cloudflare 远程 ingress 规则。catch-all 不允许通过本接口删除。
    pub async fn delete_cloudflare_route(
        &self,
        tunnel_id: &str,
        hostname: &str,
        path: &str,
    ) -> AppResult<CloudflareTunnelDetail> {
        let tunnel_id = tunnel_id.trim();
        if tunnel_id.is_empty() {
            return Err(AppError::bad_request("隧道 ID 不能为空"));
        }
        let hostname = crate::saas::normalize_hostname(hostname)?;
        let path = normalize_ingress_path(path)?;
        let cfg = self.config.snapshot().await;
        if cfg.cloudflare.api_token_enc.trim().is_empty() {
            return Err(AppError::bad_request(
                "尚未配置 Cloudflare 账号 API Token，无法删除应用路由",
            ));
        }
        let account_id = self.cloudflare_account_id().await?;
        let api_token = self.config.cf_token().await?;
        let client = CfClient::new(api_token);
        let tunnel = client.get_tunnel(&account_id, tunnel_id).await?;
        if tunnel.config_src.eq_ignore_ascii_case("local") {
            return Err(AppError::bad_request(
                "该隧道使用本地配置（config_src=local），不能删除 Cloudflare 远程 ingress",
            ));
        }
        let current = client
            .get_tunnel_configuration(&account_id, tunnel_id)
            .await
            .map_err(|err| {
                AppError::upstream(format!(
                    "读取 ingress 失败：{err}。删除路由需要 Cloudflare Tunnel:Write 权限"
                ))
            })?;
        let mut config = extract_tunnel_config(&current)?;
        {
            let ingress = config
                .as_object_mut()
                .expect("extract_tunnel_config 已保证对象")
                .entry("ingress")
                .or_insert_with(|| Value::Array(Vec::new()));
            let rules = ingress
                .as_array_mut()
                .ok_or_else(|| AppError::upstream("Cloudflare ingress 不是数组，拒绝覆盖"))?;
            let before = rules.len();
            rules.retain(|rule| {
                let rule_host = rule
                    .get("hostname")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                let rule_path = rule
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let rule_path = normalize_ingress_path(&rule_path).unwrap_or(rule_path);
                !(rule_host.eq_ignore_ascii_case(&hostname) && rule_path == path)
            });
            if rules.len() == before {
                return Err(AppError::not_found("没有找到对应的 ingress 规则"));
            }
            // 保证 catch-all 仍然存在且在最后。
            let mut catch_all = None;
            rules.retain(|rule| {
                if rule
                    .get("hostname")
                    .and_then(Value::as_str)
                    .map(|value| value.trim().is_empty())
                    .unwrap_or(true)
                {
                    if catch_all.is_none() {
                        catch_all = Some(rule.clone());
                    }
                    false
                } else {
                    true
                }
            });
            rules.push(
                catch_all.unwrap_or_else(|| serde_json::json!({ "service": "http_status:404" })),
            );
        }
        client
            .update_tunnel_configuration(&account_id, tunnel_id, config)
            .await
            .map_err(|err| {
                AppError::upstream(format!(
                    "删除 ingress 失败：{err}。请确认 API Token 具备 Cloudflare Tunnel:Write 权限"
                ))
            })?;
        self.push_op(
            "删除应用路由",
            format!(
                "隧道 {}：{} {}",
                tunnel_id,
                hostname,
                if path.is_empty() { "/" } else { path.as_str() }
            ),
            "success",
        )
        .await;
        self.cloudflare_tunnel_detail(tunnel_id).await
    }

    /// 使用 Cloudflare 返回的 Tunnel Token 切换当前隧道。不会自动重启进程，
    /// 由前端在确认后调用 restart，避免静默中断正在运行的连接。
    pub async fn use_cloudflare_tunnel(&self, tunnel_id: &str) -> AppResult<TunnelStatus> {
        let tunnel_id = tunnel_id.trim();
        if tunnel_id.is_empty() {
            return Err(AppError::bad_request("隧道 ID 不能为空"));
        }
        let account_id = self.cloudflare_account_id().await?;
        let api_token = self.config.cf_token().await?;
        let client = CfClient::new(api_token);
        let tunnel = client.get_tunnel(&account_id, tunnel_id).await?;
        // Tunnel Token 走独立接口，列表/详情接口不会返回 Token。
        let token = client.get_tunnel_token(&account_id, tunnel_id).await?;
        if token.trim().is_empty() {
            return Err(AppError::bad_request(
                "Cloudflare 没有返回该隧道的 Token。请确认账号 API Token 具备 Cloudflare Tunnel:Write；或到 Zero Trust → Networks → Tunnels 手动复制 Tunnel Token",
            ));
        }
        self.config.set_tunnel_token(token.trim()).await?;
        self.config.set_cf_account_id(&account_id).await?;
        let detail = format!(
            "已切换到 Cloudflare 隧道 {}（{}），Tunnel Token 已加密保存",
            tunnel.name, tunnel.id
        );
        self.logs.info("tunnel", detail.clone());
        self.push_op("切换隧道", detail, "success").await;
        Ok(self.status().await)
    }

    /// 下载/更新 cloudflared，返回路径与版本。
    pub async fn install_binary(&self, force: bool) -> AppResult<(String, Option<String>)> {
        if force {
            let process = self.runtime.read().await.process.clone();
            if let Some(process) = process {
                if process.is_alive() {
                    return Err(AppError::bad_request(
                        "隧道正在运行，请先停止隧道后再更新 cloudflared",
                    ));
                }
            }
        }
        let path = self.ensure_binary(force).await?;
        if force {
            *self.binary_version.write().await = binary::detect_version(&path).await;
        }
        let version = self.binary_version.read().await.clone();
        self.push_op(
            if force {
                "更新 cloudflared"
            } else {
                "安装 cloudflared"
            },
            format!(
                "{}（{}）",
                path.display(),
                version.clone().unwrap_or_else(|| "未知版本".into())
            ),
            "success",
        )
        .await;
        Ok((path.display().to_string(), version))
    }

    async fn start_internal(&self, edges: Option<Vec<String>>) -> AppResult<Arc<TunnelProcess>> {
        let cfg = self.config.snapshot().await;
        if !cfg.tunnel.enabled {
            return Err(AppError::bad_request("隧道模块已停用，请先在设置中开启"));
        }
        let token = self.config.tunnel_token().await?;
        let binary = self.ensure_binary(false).await?;
        let edges = match edges {
            Some(edges) => edges,
            None => self.last_edges.read().await.clone(),
        };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let process = TunnelProcess::spawn(
            &binary,
            &cfg.tunnel,
            &token,
            &edges,
            self.logs.clone(),
            generation,
            None,
        )
        .await?;
        {
            let mut runtime = self.runtime.write().await;
            runtime.process = Some(process.clone());
        }
        *self.last_edges.write().await = edges.clone();
        *self.last_error.write().await = None;
        self.desired_running.store(true, Ordering::SeqCst);
        self.logs.info(
            "tunnel",
            format!(
                "隧道进程已启动（{}），边缘节点：{}",
                process.id,
                if edges.is_empty() {
                    "自动选择".to_string()
                } else {
                    edges.join(", ")
                }
            ),
        );
        Ok(process)
    }

    pub async fn start(&self) -> AppResult<TunnelStatus> {
        self.desired_running.store(true, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        {
            let runtime = self.runtime.read().await;
            if let Some(process) = &runtime.process {
                if process.is_alive() {
                    drop(runtime);
                    drop(guard);
                    return Ok(self.status().await);
                }
            }
        }
        let result = self.start_internal(None).await;
        drop(guard);
        match result {
            Ok(_) => {
                self.push_op("启动隧道", "手动启动 cloudflared", "success")
                    .await;
                self.consecutive_failures.store(0, Ordering::SeqCst);
                Ok(self.status().await)
            }
            Err(err) => {
                self.desired_running.store(false, Ordering::SeqCst);
                *self.last_error.write().await = Some(err.to_string());
                self.push_op("启动隧道", err.to_string(), "failed").await;
                Err(err)
            }
        }
    }

    pub async fn stop(&self) -> TunnelStatus {
        self.desired_running.store(false, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        let old = {
            let mut runtime = self.runtime.write().await;
            runtime.process.take()
        };
        if let Some(process) = old {
            process.stop().await;
            self.logs.info("tunnel", "隧道进程已停止");
        }
        *self.last_error.write().await = None;
        drop(guard);
        self.push_op("停止隧道", "手动停止 cloudflared", "success")
            .await;
        self.status().await
    }

    pub async fn restart(&self) -> AppResult<TunnelStatus> {
        self.desired_running.store(true, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        let old = {
            let mut runtime = self.runtime.write().await;
            runtime.process.take()
        };
        if let Some(process) = old {
            process.stop().await;
        }
        let result = self.start_internal(None).await;
        drop(guard);
        match result {
            Ok(_) => {
                self.restarts.fetch_add(1, Ordering::SeqCst);
                self.push_op("重启隧道", "手动重启 cloudflared", "success")
                    .await;
                Ok(self.status().await)
            }
            Err(err) => {
                *self.last_error.write().await = Some(err.to_string());
                self.push_op("重启隧道", err.to_string(), "failed").await;
                Err(err)
            }
        }
    }

    /// 按给定最优节点热切换隧道边缘。
    pub async fn switch_edges(&self, edges: Vec<String>, action: &str) -> AppResult<TunnelStatus> {
        if edges.is_empty() {
            return Err(AppError::bad_request("没有可用的最优节点，请先测速"));
        }
        let guard = self.switch_lock.lock().await;
        let cfg = self.config.snapshot().await;
        if !cfg.tunnel.enabled {
            return Err(AppError::bad_request("隧道模块已停用"));
        }
        let token = self.config.tunnel_token().await?;
        let binary = self.ensure_binary(false).await?;
        let old = {
            let runtime = self.runtime.read().await;
            runtime.process.clone().filter(|process| process.is_alive())
        };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let detail = format!(
            "测速优选节点（仅供 DNS 参考）：{}；隧道边缘由 cloudflared 自动选择",
            edges.join(", ")
        );
        match switch::hot_switch(
            &binary,
            &cfg.tunnel,
            &token,
            &edges,
            self.logs.clone(),
            old,
            generation,
        )
        .await
        {
            Ok(process) => {
                {
                    let mut runtime = self.runtime.write().await;
                    runtime.process = Some(process.clone());
                }
                *self.last_edges.write().await = edges;
                *self.last_error.write().await = None;
                self.desired_running.store(true, Ordering::SeqCst);
                self.consecutive_failures.store(0, Ordering::SeqCst);
                self.logs.info(
                    "tunnel",
                    format!("{action}完成，当前进程 {}，{detail}", process.id),
                );
                drop(guard);
                self.push_op(action, detail, "success").await;
                Ok(self.status().await)
            }
            Err(err) => {
                *self.last_error.write().await = Some(err.to_string());
                self.logs.error("tunnel", format!("{action}失败：{err}"));
                drop(guard);
                self.push_op(action, format!("{detail}；{err}"), "failed")
                    .await;
                Err(err)
            }
        }
    }

    pub async fn optimize_with_nodes(
        &self,
        nodes: &[NodeResult],
        action: &str,
    ) -> AppResult<TunnelStatus> {
        let cfg = self.config.snapshot().await;
        let edges = config::edge_list(&cfg.tunnel, nodes);
        self.switch_edges(edges, action).await
    }

    pub async fn status(&self) -> TunnelStatus {
        let cfg = self.config.snapshot().await;
        let process = self.runtime.read().await.process.clone();
        let process_status: Option<ProcessStatus> = process.as_ref().map(|p| p.status());
        let running = process_status.as_ref().map(|s| !s.exited).unwrap_or(false);
        let metrics_port = process_status.as_ref().map(|s| s.metrics_port).unwrap_or(0);
        let requests_total = if running && metrics_port > 0 {
            health::fetch_metrics_total(metrics_port).await
        } else {
            None
        };
        let binary_path = self.binary_path.read().await.clone();
        let binary_version = self.binary_version.read().await.clone();
        let binary_source = binary_path
            .as_ref()
            .map(|path| binary::source_for_path(&self.config, path).to_string());
        TunnelStatus {
            enabled: cfg.tunnel.enabled,
            running,
            healthy: process_status.as_ref().map(|s| s.healthy).unwrap_or(false),
            desired_running: self.desired_running.load(Ordering::SeqCst),
            token_set: !cfg.tunnel.token_enc.is_empty(),
            process_id: process_status.as_ref().map(|s| s.id.clone()),
            pid: process_status.as_ref().map(|s| s.pid),
            started_at: process_status.as_ref().map(|s| s.started_at),
            uptime_secs: process_status.as_ref().map(|s| s.uptime_secs).unwrap_or(0),
            edges: process_status
                .as_ref()
                .map(|s| s.edges.clone())
                .unwrap_or_default(),
            connected_edges: process_status
                .as_ref()
                .map(|s| s.edge_locations.clone())
                .unwrap_or_default(),
            connections: process_status.as_ref().map(|s| s.connections).unwrap_or(0),
            protocol: cfg.tunnel.protocol.clone(),
            metrics_port,
            loglevel: cfg.tunnel.loglevel.clone(),
            configured_connections: cfg.tunnel.connections,
            configured_edges: cfg.tunnel.edge_count,
            requests_total,
            restarts: self.restarts.load(Ordering::SeqCst),
            last_error: self.last_error.read().await.clone(),
            binary_path: binary_path.map(|p| p.display().to_string()),
            binary_version,
            binary_source,
            auto_optimize: cfg.tunnel.auto_optimize,
        }
    }

    pub async fn logs(&self, limit: usize) -> Vec<LogEntry> {
        self.logs.tail("tunnel", limit.clamp(1, 500))
    }

    pub async fn ops(&self, limit: usize) -> Vec<TunnelOp> {
        self.ops
            .read()
            .await
            .iter()
            .take(limit.clamp(1, 200))
            .cloned()
            .collect()
    }

    async fn push_op(&self, action: &str, detail: impl Into<String>, result: &str) {
        let detail = detail.into();
        let op = TunnelOp {
            id: short_id(),
            time: Utc::now(),
            action: action.to_string(),
            detail,
            result: result.to_string(),
        };
        {
            let mut ops = self.ops.write().await;
            ops.push_front(op);
            while ops.len() > 200 {
                ops.pop_back();
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&ops.iter().collect::<Vec<_>>()) {
                let _ = atomic_write(&self.ops_path, &bytes).await;
            }
        }
    }

    /// 自动启动（受 tunnel.auto_start 控制），供 main 启动阶段调用。
    pub async fn auto_start_if_configured(&self) -> AppResult<()> {
        let cfg = self.config.snapshot().await;
        if !cfg.tunnel.enabled || !cfg.tunnel.auto_start || cfg.tunnel.token_enc.trim().is_empty() {
            return Ok(());
        }
        self.desired_running.store(true, Ordering::SeqCst);
        let guard = self.switch_lock.lock().await;
        {
            let runtime = self.runtime.read().await;
            if let Some(process) = &runtime.process {
                if process.is_alive() {
                    return Ok(());
                }
            }
        }
        let result = self.start_internal(None).await;
        drop(guard);
        match result {
            Ok(_) => {
                self.push_op("自动启动", "开机自动启动隧道", "success")
                    .await;
                Ok(())
            }
            Err(err) => {
                *self.last_error.write().await = Some(err.to_string());
                self.logs
                    .error("tunnel", format!("自动启动隧道失败：{err}"));
                Err(err)
            }
        }
    }

    /// 进程异常退出自动重启。
    pub async fn supervisor_loop(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let cfg = self.config.snapshot().await;
            if !cfg.tunnel.enabled || !self.desired_running.load(Ordering::SeqCst) {
                continue;
            }
            let alive = {
                let runtime = self.runtime.read().await;
                runtime
                    .process
                    .as_ref()
                    .map(|p| p.is_alive())
                    .unwrap_or(false)
            };
            if alive {
                continue;
            }
            let failures = self.consecutive_failures.load(Ordering::SeqCst);
            let delay = Duration::from_secs((5u64 * 2u64.saturating_pow(failures.min(5))).min(300));
            let elapsed = self
                .last_attempt
                .lock()
                .map(|instant| instant.elapsed())
                .unwrap_or(Duration::from_secs(600));
            if elapsed < delay {
                continue;
            }
            if let Ok(mut instant) = self.last_attempt.lock() {
                *instant = Instant::now();
            }
            self.logs.warn(
                "tunnel",
                format!("检测到隧道进程不在运行，正在自动重启（连续失败 {failures} 次）"),
            );
            let guard = self.switch_lock.lock().await;
            if !cfg.tunnel.enabled || !self.desired_running.load(Ordering::SeqCst) {
                drop(guard);
                continue;
            }
            let result = self.start_internal(None).await;
            drop(guard);
            match result {
                Ok(_) => {
                    self.restarts.fetch_add(1, Ordering::SeqCst);
                    self.consecutive_failures.store(0, Ordering::SeqCst);
                    self.push_op("自动重启", "进程异常退出后自动拉起", "success")
                        .await;
                }
                Err(err) => {
                    self.consecutive_failures.fetch_add(1, Ordering::SeqCst);
                    *self.last_error.write().await = Some(err.to_string());
                    self.logs
                        .error("tunnel", format!("自动重启隧道失败：{err}"));
                    self.push_op("自动重启", err.to_string(), "failed").await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_cloudflare_ingress_rules() {
        let value = json!({
            "config": {
                "ingress": [
                    {
                        "hostname": "app.example.com",
                        "path": "/api/*",
                        "service": "http://192.168.1.10:8080",
                        "originRequest": {"noTLSVerify": true}
                    },
                    {"service": "http_status:404"}
                ]
            }
        });
        let rules = parse_ingress_rules(&value);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].hostname.as_deref(), Some("app.example.com"));
        assert_eq!(rules[0].path.as_deref(), Some("/api/*"));
        assert_eq!(rules[0].service, "http://192.168.1.10:8080");
        assert!(rules[0].origin_request.is_some());
        assert!(rules[1].hostname.is_none());
        assert_eq!(rules[1].service, "http_status:404");
    }

    #[test]
    fn accepts_direct_ingress_shape_and_skips_invalid_rules() {
        let value = json!({
            "ingress": [
                {"hostname": "ssh.example.com", "service": "ssh://127.0.0.1:22"},
                {"hostname": "empty.example.com"}
            ]
        });
        let rules = parse_ingress_rules(&value);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].service, "ssh://127.0.0.1:22");
    }

    #[test]
    fn normalizes_ingress_paths_and_rejects_unsafe_paths() {
        assert_eq!(normalize_ingress_path("/").unwrap(), "");
        assert_eq!(normalize_ingress_path(" /api/* ").unwrap(), "/api/*");
        assert!(normalize_ingress_path("api/*").is_err());
        assert!(normalize_ingress_path("/api?x=1").is_err());
        assert!(normalize_ingress_path("/api #fragment").is_err());
    }

    #[test]
    fn validates_supported_ingress_services() {
        assert_eq!(
            validate_ingress_service("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            validate_ingress_service("ssh://127.0.0.1:22").unwrap(),
            "ssh://127.0.0.1:22"
        );
        assert_eq!(
            validate_ingress_service("unix:/run/app.sock").unwrap(),
            "unix:/run/app.sock"
        );
        assert_eq!(
            validate_ingress_service("http_status:404").unwrap(),
            "http_status:404"
        );
        assert!(validate_ingress_service("http_status:99").is_err());
        assert!(validate_ingress_service("ssh://127.0.0.1").is_err());
        assert!(validate_ingress_service("ftp://127.0.0.1:21").is_err());
        assert!(validate_ingress_service("127.0.0.1:8080").is_err());
    }

    #[test]
    fn extracts_tunnel_config_from_object_string_and_null_shapes() {
        let object = json!({
            "config": {"ingress": [{"hostname": "app.example.com", "service": "http://127.0.0.1:8080"}]}
        });
        assert!(extract_tunnel_config(&object)
            .unwrap()
            .get("ingress")
            .is_some());

        let encoded = json!({
            "config": "{\"ingress\":[{\"hostname\":\"ssh.example.com\",\"service\":\"ssh://127.0.0.1:22\"}]}"
        });
        let parsed = extract_tunnel_config(&encoded).unwrap();
        assert_eq!(
            parsed.pointer("/ingress/0/service").and_then(Value::as_str),
            Some("ssh://127.0.0.1:22")
        );

        let null_config = json!({ "config": null, "ingress": [] });
        assert!(extract_tunnel_config(&null_config)
            .unwrap()
            .get("ingress")
            .is_some());

        let empty_config = json!({ "config": null, "account_id": "x" });
        assert_eq!(
            extract_tunnel_config(&empty_config)
                .unwrap()
                .get("ingress")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(0)
        );
    }
}
