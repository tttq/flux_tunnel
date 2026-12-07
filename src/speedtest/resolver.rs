//! 域名解析：通过公共 DoH 获取域名当前指向的 Cloudflare 边缘 IPv4 池。

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

use ipnet::IpNet;
use serde::Deserialize;

use crate::common::error::{AppError, AppResult};

/// Cloudflare 官方 IPv4 段（https://www.cloudflare.com/ips-v4）。
const CF_V4_CIDRS: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
];

fn cf_nets() -> &'static Vec<IpNet> {
    static NETS: OnceLock<Vec<IpNet>> = OnceLock::new();
    NETS.get_or_init(|| {
        CF_V4_CIDRS
            .iter()
            .filter_map(|s| s.parse::<IpNet>().ok())
            .collect()
    })
}

pub fn is_cloudflare_ip(ip: &IpAddr) -> bool {
    cf_nets().iter().any(|net| net.contains(ip))
}

#[derive(Debug, Deserialize)]
struct DohAnswer {
    #[serde(default)]
    data: String,
    #[serde(default, rename = "type")]
    rtype: u16,
}

#[derive(Debug, Deserialize)]
struct DohResponse {
    #[serde(default, rename = "Answer")]
    answer: Vec<DohAnswer>,
}

const DOH_ENDPOINTS: &[&str] = &[
    "https://dns.alidns.com/resolve",
    "https://cloudflare-dns.com/dns-query",
    "https://dns.google/resolve",
];

async fn query_doh(http: &reqwest::Client, endpoint: &str, domain: &str) -> Option<Vec<IpAddr>> {
    let resp = http
        .get(endpoint)
        .query(&[("name", domain), ("type", "A")])
        .header("accept", "application/dns-json")
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: DohResponse = resp.json().await.ok()?;
    let ips: Vec<IpAddr> = body
        .answer
        .into_iter()
        .filter(|a| a.rtype == 1)
        .filter_map(|a| a.data.trim().parse::<IpAddr>().ok())
        .filter(|ip| ip.is_ipv4())
        .collect();
    if ips.is_empty() {
        None
    } else {
        Some(ips)
    }
}

/// 解析域名，返回去重并排序后的节点 IP 列表。
///
/// `cf_only` 为 true 时仅保留 Cloudflare 官方 IPv4 段，避免未开启代理的
/// 域名把源站 IP 当作边缘节点测速。
pub async fn resolve_domain(
    http: &reqwest::Client,
    domain: &str,
    cf_only: bool,
) -> AppResult<Vec<IpAddr>> {
    let mut raw: Vec<IpAddr> = Vec::new();
    let mut last_error = String::new();

    for endpoint in DOH_ENDPOINTS {
        match query_doh(http, endpoint, domain).await {
            Some(mut ips) => {
                raw.append(&mut ips);
                break;
            }
            None => {
                last_error = format!("公共 DNS {endpoint} 查询无结果");
            }
        }
    }

    // DoH 全部失败时回退到系统解析器。
    if raw.is_empty() {
        match tokio::net::lookup_host((domain, 443)).await {
            Ok(addrs) => {
                raw.extend(addrs.map(|a| a.ip()).filter(|ip| ip.is_ipv4()));
            }
            Err(e) => {
                return Err(AppError::upstream(format!(
                    "域名 {domain} 解析失败：{last_error}；系统解析：{e}"
                )))
            }
        }
    }

    let mut unique: BTreeSet<IpAddr> = raw.into_iter().collect();
    if cf_only {
        unique.retain(is_cloudflare_ip);
        if unique.is_empty() {
            return Err(AppError::bad_request(format!(
                "域名 {domain} 未解析到 Cloudflare 边缘 IP，请确认该域名已在 Cloudflare 开启代理（橙色云）"
            )));
        }
    }
    if unique.is_empty() {
        return Err(AppError::bad_request(format!(
            "域名 {domain} 没有可用的 A 记录"
        )));
    }

    // 单域名最多取 64 个节点，避免超大 IP 池拖慢单轮测速。
    Ok(unique.into_iter().take(64).collect())
}

/// 查询 CNAME 目标；没有 CNAME 记录时返回 None。
pub async fn resolve_cname(http: &reqwest::Client, domain: &str) -> Option<String> {
    for endpoint in DOH_ENDPOINTS {
        let resp = match http
            .get(*endpoint)
            .query(&[("name", domain), ("type", "CNAME")])
            .header("accept", "application/dns-json")
            .timeout(Duration::from_secs(6))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => resp,
            _ => continue,
        };
        let body: DohResponse = match resp.json().await {
            Ok(body) => body,
            Err(_) => continue,
        };
        if let Some(answer) = body.answer.into_iter().find(|answer| answer.rtype == 5) {
            let target = answer
                .data
                .trim()
                .trim_end_matches('.')
                .to_ascii_lowercase();
            if !target.is_empty() {
                return Some(target);
            }
        }
    }
    None
}

/// 跟随 CNAME 链，返回从直接目标开始的完整链路（最多 8 跳）。
pub async fn resolve_cname_chain(http: &reqwest::Client, domain: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = domain.trim_end_matches('.').to_ascii_lowercase();
    for _ in 0..8 {
        let Some(next) = resolve_cname(http, &current).await else {
            break;
        };
        if chain.contains(&next) {
            break;
        }
        chain.push(next.clone());
        current = next;
    }
    chain
}
