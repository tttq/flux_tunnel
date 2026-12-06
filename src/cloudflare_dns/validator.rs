//! 解析生效状态校验。
//!
//! 注意：Cloudflare 开启橙色云（proxied=true）后，公网 DNS 返回的是
//! Cloudflare 代理 IP，而不是源记录内容。因此「记录是否正确」必须以
//! Cloudflare API 返回的 A 记录内容为准，公网解析结果只作为观测信息。

use std::time::Duration;

use serde::Serialize;

use crate::cloudflare_dns::client::CfClient;
use crate::common::error::AppResult;
use crate::speedtest::resolver;

#[derive(Debug, Clone, Serialize)]
pub struct Validation {
    pub ok: bool,
    pub expected: Vec<String>,
    pub actual: Vec<String>,
    pub proxied_all: bool,
    pub public_ips: Vec<String>,
    pub message: String,
}

pub async fn verify_records(
    client: &CfClient,
    http: &reqwest::Client,
    zone_id: &str,
    fqdn: &str,
    expected: &[String],
) -> AppResult<Validation> {
    let records = client.list_a_records(zone_id, fqdn).await?;
    let actual: Vec<String> = records.iter().map(|r| r.content.clone()).collect();
    let proxied_all = records.is_empty() || records.iter().all(|r| r.proxied);
    let missing: Vec<&String> = expected
        .iter()
        .filter(|ip| !actual.iter().any(|a| a == *ip))
        .collect();
    let extra: Vec<&String> = actual
        .iter()
        .filter(|ip| !expected.iter().any(|expected_ip| expected_ip == *ip))
        .collect();
    let public_ips = resolver::resolve_domain(http, fqdn, false)
        .await
        .map(|ips| ips.into_iter().take(8).map(|ip| ip.to_string()).collect())
        .unwrap_or_default();
    let mut message = if missing.is_empty() {
        format!("已确认 {} 条 A 记录指向目标 IP", expected.len())
    } else {
        format!(
            "目标 IP 尚未全部生效，缺少：{}",
            missing
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    if !extra.is_empty() {
        message.push_str(&format!(
            "；存在多余 A 记录：{}",
            extra
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !proxied_all {
        message.push_str("；存在未开启代理的记录，已强制修正为 proxied=true");
    }
    Ok(Validation {
        ok: missing.is_empty() && extra.is_empty() && proxied_all,
        expected: expected.to_vec(),
        actual,
        proxied_all,
        public_ips,
        message,
    })
}

/// 公网解析观测（仅用于展示，不参与更新成功判定）。
#[allow(dead_code)]
pub async fn observe_public(http: &reqwest::Client, fqdn: &str) -> Vec<String> {
    resolver::resolve_domain(http, fqdn, false)
        .await
        .unwrap_or_default()
        .into_iter()
        .take(8)
        .map(|ip| ip.to_string())
        .collect()
}

pub async fn probe_ips(ips: &[String], port: u16) -> Vec<String> {
    let mut bad = Vec::new();
    for ip in ips {
        if let Ok(addr) = ip.parse() {
            if !crate::speedtest::ping::check_reachable(addr, port, Duration::from_millis(2500), 2)
                .await
            {
                bad.push(ip.clone());
            }
        } else {
            bad.push(ip.clone());
        }
    }
    bad
}
