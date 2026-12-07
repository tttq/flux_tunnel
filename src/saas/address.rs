//! SaaS 加速地址自动测试：解析 DNS、判断 Cloudflare 边缘、探测 HTTPS 响应。

use std::time::{Duration, Instant};

use chrono::Utc;
use futures::future::join_all;
use reqwest::Client;

use crate::common::error::AppResult;
use crate::saas::types::{AddressTestItem, AddressTestResult, SaasInput};
use crate::saas::{sanitize_input, SaasService};
use crate::speedtest::resolver;

struct Probe {
    key: &'static str,
    label: &'static str,
    hostname: String,
    role: &'static str,
    http: bool,
}

pub async fn run_address_tests(
    service: &SaasService,
    input: &SaasInput,
) -> AppResult<AddressTestResult> {
    let cfg = service.config.snapshot().await;
    let input = sanitize_input(&cfg, input)?;
    let mut probes = vec![
        Probe {
            key: "public_hostname",
            label: "客户访问地址",
            hostname: input.public_hostname.clone(),
            role: "customer",
            http: true,
        },
        Probe {
            key: "fallback_origin",
            label: "回退源",
            hostname: input.fallback_origin.clone(),
            role: "fallback",
            http: true,
        },
        Probe {
            key: "acceleration_hostname",
            label: "加速入口",
            hostname: input.acceleration_hostname.clone(),
            role: "acceleration",
            http: true,
        },
    ];
    if input.acceleration_mode == "cname" && !input.preferred_target.trim().is_empty() {
        probes.push(Probe {
            key: "preferred_target",
            label: "优选目标",
            hostname: input.preferred_target.clone(),
            role: "preferred",
            http: false,
        });
    }

    let checked_at = Utc::now();
    let futures = probes
        .into_iter()
        .map(|probe| probe_one(&service.http, probe));
    let mut items: Vec<AddressTestItem> = join_all(futures).await;
    let mut warnings = Vec::new();
    for item in &mut items {
        if item.role == "acceleration" && !item.dns_ok {
            // 加速入口是本次执行要创建的记录，首次配置前解析不到是正常状态。
            item.expected_pending = true;
            item.message = format!("{}；执行配置时会自动创建该加速入口", item.message);
            continue;
        }
        if !item.dns_ok {
            warnings.push(format!("{}：{}", item.label, item.message));
        } else if !item.cloudflare {
            warnings.push(format!(
                "{} 未解析到 Cloudflare 边缘 IP（{}），请检查代理状态",
                item.label,
                item.dns_ips.join(", ")
            ));
        } else if item.role != "preferred" && item.http_status.is_some_and(|status| status >= 500) {
            warnings.push(format!(
                "{} 返回 HTTP {}，边缘可达但源站/Tunnel 可能异常",
                item.label,
                item.http_status.unwrap_or_default()
            ));
        }
    }
    let preferred_invalid = items
        .iter()
        .any(|item| item.role == "preferred" && (!item.dns_ok || !item.cloudflare));
    let suggested_preferred_target = if preferred_invalid {
        super::preflight::auto_preferred_target(service, &input)
            .await
            .map(|(host, _)| host)
            .filter(|host| !host.eq_ignore_ascii_case(&input.preferred_target))
    } else {
        None
    };
    if let Some(target) = &suggested_preferred_target {
        warnings.push(format!("可改用自动验证可用的优选域名：{target}"));
    }
    let critical_ok = items
        .iter()
        .filter(|item| item.role != "preferred" && !item.expected_pending)
        .all(|item| item.dns_ok && item.cloudflare);
    Ok(AddressTestResult {
        ok: critical_ok,
        checked_at,
        items,
        warnings,
        suggested_preferred_target,
    })
}

async fn probe_one(http: &Client, probe: Probe) -> AddressTestItem {
    let dns_started = Instant::now();
    let resolved = resolver::resolve_domain(http, &probe.hostname, false).await;
    let dns_latency = dns_started.elapsed().as_millis() as u64;
    let (dns_ok, dns_ips, cloudflare, mut message) = match resolved {
        Ok(ips) => {
            let cloudflare = ips.iter().any(resolver::is_cloudflare_ip);
            let message = if cloudflare {
                format!("解析到 {} 个地址，命中 Cloudflare 边缘", ips.len())
            } else {
                format!("解析到 {} 个地址，但不是 Cloudflare 边缘 IP", ips.len())
            };
            (
                true,
                ips.iter().map(ToString::to_string).collect::<Vec<_>>(),
                cloudflare,
                message,
            )
        }
        Err(err) => (false, Vec::new(), false, err.to_string()),
    };

    let mut http_status = None;
    let mut http_ok = false;
    let mut http_latency = None;
    if dns_ok && probe.http {
        let started = Instant::now();
        match http
            .get(format!("https://{}/", probe.hostname))
            .timeout(Duration::from_secs(8))
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status().as_u16();
                http_status = Some(status);
                http_ok = status < 500;
                http_latency = Some(started.elapsed().as_millis() as u64);
                message = format!(
                    "{}；HTTPS {}，{}ms",
                    message,
                    status,
                    http_latency.unwrap_or(0)
                );
            }
            Err(err) => {
                http_latency = Some(started.elapsed().as_millis() as u64);
                message = format!("{}；HTTPS 探测失败：{}", message, short_error(&err));
            }
        }
    }

    AddressTestItem {
        key: probe.key.to_string(),
        label: probe.label.to_string(),
        hostname: probe.hostname,
        role: probe.role.to_string(),
        dns_ok,
        dns_ips,
        dns_latency_ms: Some(dns_latency),
        cloudflare,
        http_status,
        http_ok,
        http_latency_ms: http_latency,
        latency_ms: http_latency.or(Some(dns_latency)),
        message,
        expected_pending: false,
    }
}

fn short_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "连接超时".to_string();
    }
    if err.is_connect() {
        return "无法建立 TLS/TCP 连接".to_string();
    }
    let text = err.to_string();
    if text.chars().count() > 160 {
        text.chars().take(160).collect::<String>() + "…"
    } else {
        text
    }
}
