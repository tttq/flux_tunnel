//! Cloudflare API v4 客户端封装。

use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::{Client, Method};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::common::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default)]
    pub ttl: u32,
    #[serde(default, rename = "type")]
    pub record_type: String,
    pub modified_on: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfZone {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub account: Option<CfAccountRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfAccountRef {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// Cloudflare Tunnel（远程管理隧道）的摘要信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfTunnel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub connections: Vec<CfTunnelConnection>,
    /// `cloudflare` 表示 ingress 在 Cloudflare 侧远程管理；`local` 表示读取本地配置。
    #[serde(default)]
    pub config_src: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CfTunnelConnection {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub client_version: String,
    #[serde(default)]
    pub colo_name: String,
    #[serde(default)]
    pub opened_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct CfErrorItem {
    #[serde(default)]
    code: i32,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct CfResultInfo {
    #[serde(default)]
    total_pages: u32,
}

#[derive(Debug, Deserialize)]
struct CfEnvelope<T> {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    errors: Vec<CfErrorItem>,
    result: Option<T>,
    result_info: Option<CfResultInfo>,
}

pub struct CfClient {
    http: Client,
    token: String,
    base: String,
}

impl CfClient {
    pub fn new(token: String) -> Self {
        let http = Client::builder()
            .user_agent("flux_tunnel/1.0")
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            token,
            base: "https://api.cloudflare.com/client/v4".to_string(),
        }
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> AppResult<T> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let mut req = self
            .http
            .request(method, &url)
            .bearer_auth(&self.token)
            .header("content-type", "application/json");
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        let envelope: CfEnvelope<T> = serde_json::from_str(&text).map_err(|_| {
            AppError::upstream(format!("Cloudflare 返回了无法解析的响应（HTTP {status}）"))
        })?;
        if !envelope.success {
            let detail = if envelope.errors.is_empty() {
                format!("HTTP {status}")
            } else {
                envelope
                    .errors
                    .iter()
                    .map(|e| format!("{}（code {}）", e.message, e.code))
                    .collect::<Vec<_>>()
                    .join("；")
            };
            let msg = if status.as_u16() == 401 || status.as_u16() == 403 {
                format!("Cloudflare 鉴权失败：{detail}，请检查 API Token 权限")
            } else if status.as_u16() == 429 {
                format!("Cloudflare API 触发限流：{detail}")
            } else {
                format!("Cloudflare API 调用失败：{detail}")
            };
            return Err(AppError::upstream(msg));
        }
        envelope
            .result
            .ok_or_else(|| AppError::upstream("Cloudflare 响应缺少 result 字段"))
    }

    /// 验证 Token 是否有效，返回 Token 状态（active 为正常）。
    pub async fn verify_token(&self) -> AppResult<String> {
        #[derive(Deserialize)]
        struct VerifyResult {
            #[serde(default)]
            status: String,
        }
        let result: VerifyResult = self.send(Method::GET, "/user/tokens/verify", None).await?;
        Ok(if result.status.is_empty() {
            "active".to_string()
        } else {
            result.status
        })
    }

    /// 读取账号下指定隧道的信息（名称、状态、连接）。
    pub async fn get_tunnel(&self, account_id: &str, tunnel_id: &str) -> AppResult<CfTunnel> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{}",
            urlencoding(account_id.trim()),
            urlencoding(tunnel_id.trim())
        );
        self.send(Method::GET, &path, None).await
    }

    /// 列出账号下未删除的 Cloudflare Tunnel（最多 100 条，足够单账号使用）。
    pub async fn list_tunnels(&self, account_id: &str) -> AppResult<Vec<CfTunnel>> {
        let path = format!(
            "/accounts/{}/cfd_tunnel?is_deleted=false&per_page=100",
            urlencoding(account_id.trim())
        );
        self.send(Method::GET, &path, None).await
    }

    /// 读取指定隧道的 Tunnel Token。该接口需要 `Cloudflare Tunnel:Write`，
    /// 只读账号会得到鉴权错误；不要在展示列表时批量调用。
    pub async fn get_tunnel_token(&self, account_id: &str, tunnel_id: &str) -> AppResult<String> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{}/token",
            urlencoding(account_id.trim()),
            urlencoding(tunnel_id.trim())
        );
        self.send(Method::GET, &path, None).await
    }

    /// 读取隧道的远程配置（ingress / originRequest 等）。
    pub async fn get_tunnel_configuration(
        &self,
        account_id: &str,
        tunnel_id: &str,
    ) -> AppResult<Value> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{}/configurations",
            urlencoding(account_id.trim()),
            urlencoding(tunnel_id.trim())
        );
        self.send(Method::GET, &path, None).await
    }

    /// 拉取账号下全部 Zone（自动翻页）。
    pub async fn list_all_zones(&self) -> AppResult<Vec<CfZone>> {
        let mut zones = Vec::new();
        let mut page = 1u32;
        loop {
            let path = format!("/zones?page={page}&per_page=50&order=name&direction=asc");
            let (items, pages): (Vec<CfZone>, u32) = {
                let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
                let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
                let status = resp.status();
                let text = resp.text().await?;
                let envelope: CfEnvelope<Vec<CfZone>> =
                    serde_json::from_str(&text).map_err(|_| {
                        AppError::upstream(format!(
                            "Cloudflare Zone 列表响应解析失败（HTTP {status}）"
                        ))
                    })?;
                if !envelope.success {
                    let detail = envelope
                        .errors
                        .iter()
                        .map(|e| e.message.clone())
                        .collect::<Vec<_>>()
                        .join("；");
                    return Err(AppError::upstream(format!(
                        "Cloudflare 域名同步失败：{detail}"
                    )));
                }
                let pages = envelope
                    .result_info
                    .as_ref()
                    .map(|i| i.total_pages.max(1))
                    .unwrap_or(1);
                (envelope.result.unwrap_or_default(), pages)
            };
            zones.extend(items);
            if page >= pages || page >= 100 {
                break;
            }
            page += 1;
        }
        Ok(zones)
    }

    pub async fn list_a_records(&self, zone_id: &str, fqdn: &str) -> AppResult<Vec<CfRecord>> {
        let path = format!(
            "/zones/{}/dns_records?type=A&name={}&per_page=100",
            zone_id,
            urlencoding(fqdn)
        );
        self.send(Method::GET, &path, None).await
    }

    pub async fn create_a_record(
        &self,
        zone_id: &str,
        name: &str,
        content: &str,
        proxied: bool,
        ttl: u32,
    ) -> AppResult<CfRecord> {
        let body = json!({
            "type": "A",
            "name": name,
            "content": content,
            "proxied": proxied,
            "ttl": ttl,
            "comment": "managed by flux_tunnel"
        });
        self.send(
            Method::POST,
            &format!("/zones/{zone_id}/dns_records"),
            Some(body),
        )
        .await
    }

    pub async fn patch_a_record(
        &self,
        zone_id: &str,
        record_id: &str,
        content: &str,
        proxied: bool,
        ttl: u32,
    ) -> AppResult<CfRecord> {
        let body = json!({
            "content": content,
            "proxied": proxied,
            "ttl": ttl,
        });
        self.send(
            Method::PATCH,
            &format!("/zones/{zone_id}/dns_records/{record_id}"),
            Some(body),
        )
        .await
    }

    pub async fn delete_record(&self, zone_id: &str, record_id: &str) -> AppResult<()> {
        #[derive(Deserialize)]
        struct Deleted {
            #[serde(default, rename = "id")]
            _id: String,
        }
        let _: Deleted = self
            .send(
                Method::DELETE,
                &format!("/zones/{zone_id}/dns_records/{record_id}"),
                None,
            )
            .await?;
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn get_record(&self, zone_id: &str, record_id: &str) -> AppResult<CfRecord> {
        self.send(
            Method::GET,
            &format!("/zones/{zone_id}/dns_records/{record_id}"),
            None,
        )
        .await
    }
}

/// 简单的 URL 查询参数编码，仅处理邮箱类特殊字符与空格。
fn urlencoding(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
