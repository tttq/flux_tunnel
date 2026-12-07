//! Cloudflare API v4 客户端封装。

use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::{Client, Method};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::common::error::{AppError, AppResult};

fn retry_delay(attempt: usize, retry_after: Option<u64>) -> Duration {
    if let Some(seconds) = retry_after {
        return Duration::from_secs(seconds.min(30));
    }
    Duration::from_millis(500 * 2u64.pow(attempt as u32))
}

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
    #[serde(default)]
    pub comment: Option<String>,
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
    #[serde(default, rename = "type")]
    pub zone_type: String,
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

/// Cloudflare for SaaS：Custom Hostname 的归属验证信息。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CfOwnershipVerification {
    #[serde(default, rename = "type")]
    pub record_type: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CfOwnershipVerificationHttp {
    #[serde(default)]
    pub http_url: String,
    #[serde(default)]
    pub http_body: String,
}

/// Custom Hostname 的证书验证记录，兼容 TXT 与 DCV Delegation CNAME 两种结构。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CfValidationRecord {
    #[serde(default)]
    pub txt_name: String,
    #[serde(default)]
    pub txt_value: String,
    #[serde(default)]
    pub cname: String,
    #[serde(default)]
    pub cname_target: String,
    #[serde(default)]
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CfValidationError {
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CfCustomHostnameSsl {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub validation_errors: Vec<CfValidationError>,
    #[serde(default)]
    pub validation_records: Vec<CfValidationRecord>,
    #[serde(default)]
    pub dcv_delegation_records: Vec<CfValidationRecord>,
    pub expires_on: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfCustomHostname {
    pub id: String,
    pub hostname: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, rename = "type")]
    pub hostname_type: String,
    #[serde(default)]
    pub verification_errors: Vec<String>,
    #[serde(default)]
    pub ownership_verification: Option<CfOwnershipVerification>,
    #[serde(default)]
    pub ownership_verification_http: Option<CfOwnershipVerificationHttp>,
    #[serde(default)]
    pub ssl: Option<CfCustomHostnameSsl>,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfFallbackOrigin {
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub errors: Vec<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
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
    #[serde(default)]
    total_count: u32,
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
        self.send_with_status(method, path, body)
            .await
            .map(|(_, value)| value)
    }

    /// 与 `send` 相同，但保留 HTTP 状态码，供需要区分 404 的接口使用。
    ///
    /// 按需求文档 6.11：网络错误、429、5xx 最多重试 3 次；429 优先读取
    /// `Retry-After`（最多 30 秒）。POST 的 5xx 不重试，避免重复创建资源。
    async fn send_with_status<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> AppResult<(u16, T)> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let retry_post = method != Method::POST;
        for attempt in 0..4 {
            let mut req = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(&self.token)
                .header("content-type", "application/json");
            if let Some(body) = body.as_ref() {
                req = req.json(body);
            }
            let resp = match req.send().await {
                Ok(resp) => resp,
                Err(err) => {
                    if attempt < 3 {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(err.into());
                }
            };
            let status = resp.status();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok());
            let text = match resp.text().await {
                Ok(text) => text,
                Err(err) => {
                    if attempt < 3 {
                        tokio::time::sleep(retry_delay(attempt, retry_after)).await;
                        continue;
                    }
                    return Err(err.into());
                }
            };
            let retryable = status.as_u16() == 429
                || (status.is_server_error() && (retry_post || status.as_u16() == 429));
            if retryable && attempt < 3 {
                tokio::time::sleep(retry_delay(attempt, retry_after)).await;
                continue;
            }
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
                    format!("Cloudflare 鉴权失败（HTTP {status}）：{detail}，请检查 API Token 权限")
                } else if status.as_u16() == 429 {
                    format!("Cloudflare API 触发限流（HTTP 429）：{detail}")
                } else if status.as_u16() == 404 {
                    format!("Cloudflare 资源不存在（HTTP 404）：{detail}")
                } else {
                    format!("Cloudflare API 调用失败（HTTP {status}）：{detail}")
                };
                return Err(AppError::upstream(msg));
            }
            let value = envelope
                .result
                .ok_or_else(|| AppError::upstream("Cloudflare 响应缺少 result 字段"))?;
            return Ok((status.as_u16(), value));
        }
        Err(AppError::upstream("Cloudflare API 重试次数耗尽"))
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

    /// 写入隧道远程配置（ingress）。调用方负责保留 catch-all 与备份原配置。
    pub async fn update_tunnel_configuration(
        &self,
        account_id: &str,
        tunnel_id: &str,
        config: Value,
    ) -> AppResult<Value> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{}/configurations",
            urlencoding(account_id.trim()),
            urlencoding(tunnel_id.trim())
        );
        self.send(Method::PUT, &path, Some(json!({ "config": config })))
            .await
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

    /// 通用 DNS 记录查询，支持按类型 / 名称过滤并自动翻页。
    pub async fn list_records(
        &self,
        zone_id: &str,
        record_type: Option<&str>,
        name: Option<&str>,
    ) -> AppResult<Vec<CfRecord>> {
        let mut records = Vec::new();
        let mut page = 1u32;
        loop {
            let mut path = format!(
                "/zones/{}/dns_records?page={page}&per_page=100&order=name&direction=asc",
                urlencoding(zone_id.trim())
            );
            if let Some(kind) = record_type.map(str::trim).filter(|v| !v.is_empty()) {
                path.push_str(&format!(
                    "&type={}",
                    urlencoding(&kind.to_ascii_uppercase())
                ));
            }
            if let Some(fqdn) = name.map(str::trim).filter(|v| !v.is_empty()) {
                path.push_str(&format!("&name={}", urlencoding(fqdn)));
            }
            let (items, pages): (Vec<CfRecord>, u32) = {
                let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
                let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
                let status = resp.status();
                let text = resp.text().await?;
                let envelope: CfEnvelope<Vec<CfRecord>> =
                    serde_json::from_str(&text).map_err(|_| {
                        AppError::upstream(format!(
                            "Cloudflare DNS 记录响应解析失败（HTTP {status}）"
                        ))
                    })?;
                if !envelope.success {
                    let detail = envelope
                        .errors
                        .iter()
                        .map(|e| format!("{}（code {}）", e.message, e.code))
                        .collect::<Vec<_>>()
                        .join("；");
                    return Err(AppError::upstream(format!(
                        "Cloudflare DNS 查询失败（HTTP {status}）：{detail}"
                    )));
                }
                let pages = envelope
                    .result_info
                    .as_ref()
                    .map(|i| i.total_pages.max(1))
                    .unwrap_or(1);
                (envelope.result.unwrap_or_default(), pages)
            };
            records.extend(items);
            if page >= pages || page >= 50 {
                break;
            }
            page += 1;
        }
        Ok(records)
    }

    /// 通用 DNS 记录创建。TXT 不发送 proxied 字段。
    pub async fn create_record(
        &self,
        zone_id: &str,
        record_type: &str,
        name: &str,
        content: &str,
        proxied: bool,
        ttl: u32,
        comment: Option<&str>,
    ) -> AppResult<CfRecord> {
        let record_type = record_type.trim().to_ascii_uppercase();
        let mut body = json!({
            "type": record_type,
            "name": name,
            "content": content,
            "ttl": ttl,
        });
        if record_type != "TXT" {
            body["proxied"] = json!(proxied);
        }
        if let Some(comment) = comment.filter(|value| !value.trim().is_empty()) {
            body["comment"] = json!(comment);
        }
        self.send(
            Method::POST,
            &format!("/zones/{}/dns_records", urlencoding(zone_id.trim())),
            Some(body),
        )
        .await
    }

    /// 通用 DNS 记录修改；记录类型不可变更。
    pub async fn patch_record(
        &self,
        zone_id: &str,
        record_id: &str,
        record_type: &str,
        content: &str,
        proxied: bool,
        ttl: u32,
    ) -> AppResult<CfRecord> {
        let record_type = record_type.trim().to_ascii_uppercase();
        let mut body = json!({
            "content": content,
            "ttl": ttl,
        });
        if record_type != "TXT" {
            body["proxied"] = json!(proxied);
        }
        self.send(
            Method::PATCH,
            &format!(
                "/zones/{}/dns_records/{}",
                urlencoding(zone_id.trim()),
                urlencoding(record_id.trim())
            ),
            Some(body),
        )
        .await
    }

    pub async fn list_a_records(&self, zone_id: &str, fqdn: &str) -> AppResult<Vec<CfRecord>> {
        let path = format!(
            "/zones/{}/dns_records?type=A&name={}&per_page=100",
            zone_id,
            urlencoding(fqdn)
        );
        self.send(Method::GET, &path, None).await
    }

    #[allow(dead_code)]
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

    #[allow(dead_code)]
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

    // ------------------------------------------------------------------
    // Cloudflare for SaaS：Custom Hostnames / Fallback Origin
    // ------------------------------------------------------------------

    /// 列出 SaaS Zone 下的 Custom Hostname；`hostname` 非空时按主机名过滤。
    pub async fn list_custom_hostnames(
        &self,
        zone_id: &str,
        hostname: Option<&str>,
    ) -> AppResult<Vec<CfCustomHostname>> {
        let mut items = Vec::new();
        let mut page = 1u32;
        loop {
            let mut path = format!(
                "/zones/{}/custom_hostnames?page={page}&per_page=50",
                urlencoding(zone_id.trim())
            );
            if let Some(host) = hostname.map(str::trim).filter(|value| !value.is_empty()) {
                path.push_str(&format!("&hostname={}", urlencoding(host)));
            }
            let (batch, pages): (Vec<CfCustomHostname>, u32) = {
                let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
                let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
                let status = resp.status();
                let text = resp.text().await?;
                let envelope: CfEnvelope<Vec<CfCustomHostname>> = serde_json::from_str(&text)
                    .map_err(|_| {
                        AppError::upstream(format!(
                            "Cloudflare Custom Hostname 响应解析失败（HTTP {status}）"
                        ))
                    })?;
                if !envelope.success {
                    let detail = envelope
                        .errors
                        .iter()
                        .map(|e| format!("{}（code {}）", e.message, e.code))
                        .collect::<Vec<_>>()
                        .join("；");
                    return Err(AppError::upstream(format!(
                        "Cloudflare Custom Hostname 查询失败（HTTP {status}）：{detail}。请确认 SaaS Zone 已启用 Cloudflare for SaaS，且 Token 具备 SSL and Certificates:Read 权限"
                    )));
                }
                let pages = envelope
                    .result_info
                    .as_ref()
                    .map(|i| i.total_pages.max(1))
                    .unwrap_or(1);
                (envelope.result.unwrap_or_default(), pages)
            };
            items.extend(batch);
            if page >= pages || page >= 20 {
                break;
            }
            page += 1;
        }
        Ok(items)
    }

    /// 读取 SaaS Zone 已使用的 Custom Hostname 数量，用于配额预检。
    pub async fn count_custom_hostnames(&self, zone_id: &str) -> AppResult<u32> {
        let path = format!(
            "/zones/{}/custom_hostnames?page=1&per_page=1",
            urlencoding(zone_id.trim())
        );
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let resp = self.http.get(&url).bearer_auth(&self.token).send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        let envelope: CfEnvelope<Vec<serde_json::Value>> =
            serde_json::from_str(&text).map_err(|_| {
                AppError::upstream(format!(
                    "Cloudflare Custom Hostname 配额响应解析失败（HTTP {status}）"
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
                "Cloudflare Custom Hostname 查询失败（HTTP {status}）：{detail}"
            )));
        }
        Ok(envelope
            .result_info
            .map(|info| info.total_count)
            .unwrap_or(0))
    }

    pub async fn get_custom_hostname(
        &self,
        zone_id: &str,
        id: &str,
    ) -> AppResult<CfCustomHostname> {
        self.send(
            Method::GET,
            &format!(
                "/zones/{}/custom_hostnames/{}",
                urlencoding(zone_id.trim()),
                urlencoding(id.trim())
            ),
            None,
        )
        .await
    }

    pub async fn create_custom_hostname(
        &self,
        zone_id: &str,
        hostname: &str,
        ssl_method: &str,
        settings: Option<Value>,
    ) -> AppResult<CfCustomHostname> {
        let body = json!({
            "hostname": hostname,
            "ssl": {
                "method": ssl_method,
                "type": "dv",
                "settings": settings.unwrap_or_else(default_ssl_settings),
            }
        });
        self.send(
            Method::POST,
            &format!("/zones/{}/custom_hostnames", urlencoding(zone_id.trim())),
            Some(body),
        )
        .await
    }

    pub async fn patch_custom_hostname(
        &self,
        zone_id: &str,
        id: &str,
        ssl_method: &str,
        settings: Option<Value>,
    ) -> AppResult<CfCustomHostname> {
        let body = json!({
            "ssl": {
                "method": ssl_method,
                "type": "dv",
                "settings": settings.unwrap_or_else(default_ssl_settings),
            }
        });
        self.send(
            Method::PATCH,
            &format!(
                "/zones/{}/custom_hostnames/{}",
                urlencoding(zone_id.trim()),
                urlencoding(id.trim())
            ),
            Some(body),
        )
        .await
    }

    pub async fn delete_custom_hostname(&self, zone_id: &str, id: &str) -> AppResult<()> {
        let _: serde_json::Value = self
            .send(
                Method::DELETE,
                &format!(
                    "/zones/{}/custom_hostnames/{}",
                    urlencoding(zone_id.trim()),
                    urlencoding(id.trim())
                ),
                None,
            )
            .await?;
        Ok(())
    }

    /// 读取 Fallback Origin；未设置时返回 None。
    pub async fn get_fallback_origin(&self, zone_id: &str) -> AppResult<Option<CfFallbackOrigin>> {
        let path = format!(
            "/zones/{}/custom_hostnames/fallback_origin",
            urlencoding(zone_id.trim())
        );
        match self
            .send_with_status::<CfFallbackOrigin>(Method::GET, &path, None)
            .await
        {
            Ok((_, value)) => Ok(Some(value)),
            Err(err) => {
                let message = err.to_string();
                if message.contains("HTTP 404") || message.contains("not found") {
                    Ok(None)
                } else {
                    Err(err)
                }
            }
        }
    }

    pub async fn update_fallback_origin(
        &self,
        zone_id: &str,
        origin: &str,
    ) -> AppResult<CfFallbackOrigin> {
        self.send(
            Method::PUT,
            &format!(
                "/zones/{}/custom_hostnames/fallback_origin",
                urlencoding(zone_id.trim())
            ),
            Some(json!({ "origin": origin })),
        )
        .await
    }

    pub async fn delete_fallback_origin(&self, zone_id: &str) -> AppResult<()> {
        let _: serde_json::Value = self
            .send(
                Method::DELETE,
                &format!(
                    "/zones/{}/custom_hostnames/fallback_origin",
                    urlencoding(zone_id.trim())
                ),
                None,
            )
            .await?;
        Ok(())
    }
}

fn default_ssl_settings() -> Value {
    json!({
        "http2": "on",
        "tls_1_3": "on",
        "min_tls_version": "1.2"
    })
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
