//! SaaS 预检与计划生成。预检只读，不修改任何 Cloudflare 资源。

use std::collections::HashMap;

use chrono::Utc;
use serde_json::{json, Value};

use crate::cloudflare_dns::client::{CfClient, CfCustomHostname};
use crate::common::error::{AppError, AppResult};
use crate::speedtest::resolver;

use super::types::{SaasInput, SaasIssue, SaasPlan, SaasPlanStep, SaasPreflight};
use super::{sanitize_input, SaasService};

const DEFAULT_PREFERRED_TARGETS: &[&str] = &["www.cloudflare.com", "cf.090227.xyz"];

fn under_zone(host: &str, zone: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let zone = zone.trim().trim_end_matches('.').to_ascii_lowercase();
    !zone.is_empty() && (host == zone || host.ends_with(&format!(".{zone}")))
}

/// 未填写优选域名时，优先使用最近测速结果中延迟最低、节点最稳定的域名；
/// 没有测速数据时回退到内置的公共 Cloudflare 域名，用户仍可在界面修改。
pub(crate) async fn auto_preferred_target(
    service: &SaasService,
    input: &SaasInput,
) -> Option<(String, String)> {
    let cfg = service.config.snapshot().await;
    let saas_zone_name = cfg
        .cloudflare
        .zones
        .iter()
        .find(|zone| zone.id == input.saas_zone_id)
        .map(|zone| zone.name.clone())
        .unwrap_or_default();
    let customer_zone_name = cfg
        .cloudflare
        .zones
        .iter()
        .find(|zone| zone.id == input.customer_zone_id)
        .map(|zone| zone.name.clone())
        .unwrap_or_default();
    let mut candidates: Vec<(String, f64, usize, f64)> = Vec::new();
    for run in service.speedtest.latest_all().await {
        let Some(domain) = cfg.domains.iter().find(|domain| domain.id == run.domain_id) else {
            continue;
        };
        if !domain.enabled || run.nodes.is_empty() {
            continue;
        }
        let host = run.domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty()
            || host.eq_ignore_ascii_case(&input.public_hostname)
            || host.eq_ignore_ascii_case(&input.fallback_origin)
            || host.eq_ignore_ascii_case(&input.acceleration_hostname)
            || under_zone(&host, &saas_zone_name)
            || under_zone(&host, &customer_zone_name)
        {
            continue;
        }
        let latency = if run.avg_latency_ms > 0.0 {
            run.avg_latency_ms
        } else {
            run.best
                .as_ref()
                .map(|node| node.latency_avg)
                .unwrap_or(0.0)
        };
        if latency <= 0.0 {
            continue;
        }
        let loss =
            run.nodes.iter().map(|node| node.loss_rate).sum::<f64>() / run.nodes.len() as f64;
        // 延迟为主，丢包作为稳定性惩罚；节点数用于同延迟下的稳定性排序。
        candidates.push((host, latency + loss * 400.0, run.nodes.len(), loss));
    }
    candidates.sort_by(|a, b| {
        a.1.partial_cmp(&b.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    for (host, score, nodes, loss) in candidates.into_iter().take(3) {
        if resolves_to_cloudflare(service, &host).await {
            return Some((
                host,
                format!(
                    "（测速评分 {score:.0} ms，{nodes} 个节点，平均丢包 {:.1}%）",
                    loss * 100.0
                ),
            ));
        }
    }
    // 没有可用的测速结果时依次验证内置默认域，避免默认值本身解析不到 Cloudflare。
    for target in DEFAULT_PREFERRED_TARGETS {
        if resolves_to_cloudflare(service, target).await {
            return Some((target.to_string(), "（内置默认，可手动修改）".to_string()));
        }
    }
    DEFAULT_PREFERRED_TARGETS.first().map(|target| {
        (
            target.to_string(),
            "（内置默认，未能验证，可手动修改）".to_string(),
        )
    })
}

async fn resolves_to_cloudflare(service: &SaasService, host: &str) -> bool {
    resolver::resolve_domain(&service.http, host, false)
        .await
        .map(|ips| ips.iter().any(resolver::is_cloudflare_ip))
        .unwrap_or(false)
}

pub async fn run_preflight(service: &SaasService, input: &SaasInput) -> AppResult<SaasPreflight> {
    let cfg = service.config.snapshot().await;
    // 优选域名允许在向导里留空：先按测速/稳定性补一个默认值，再进入严格校验。
    let mut input = input.clone();
    let auto_preferred = if input.acceleration_mode.trim().eq_ignore_ascii_case("cname")
        && input.preferred_target.trim().is_empty()
    {
        auto_preferred_target(service, &input).await
    } else {
        None
    };
    if let Some((target, _)) = &auto_preferred {
        input.preferred_target = target.clone();
    }
    let input = sanitize_input(&cfg, &input)?;
    let saas_zone = SaasService::zone(&cfg, &input.saas_zone_id)
        .cloned()
        .ok_or_else(|| AppError::bad_request("SaaS Zone 不在本地列表"))?;
    let customer_zone = SaasService::zone(&cfg, &input.customer_zone_id)
        .cloned()
        .ok_or_else(|| AppError::bad_request("客户 Zone 不在本地列表"))?;

    let mut blocking = Vec::new();
    let mut warnings = Vec::new();
    let mut facts = serde_json::Map::new();

    // 1. Token / Zone 权限
    let saas_token = service.token_for_zone(&input, &saas_zone.id).await?;
    let customer_token = service.token_for_zone(&input, &customer_zone.id).await?;
    let saas_client = CfClient::new(saas_token);
    let customer_client = CfClient::new(customer_token);
    match saas_client.verify_token().await {
        Ok(status) => {
            facts.insert("saas_token_status".to_string(), json!(status));
        }
        Err(err) => blocking.push(SaasIssue::blocking(
            "CF_TOKEN_INVALID",
            format!("SaaS Zone Token 校验失败：{err}"),
            Some("需要 Zone:Read、DNS:Edit、SSL and Certificates:Edit".to_string()),
        )),
    }
    if customer_zone.id != saas_zone.id {
        match customer_client.verify_token().await {
            Ok(status) => {
                facts.insert("customer_token_status".to_string(), json!(status));
            }
            Err(err) => blocking.push(SaasIssue::blocking(
                "CF_TOKEN_INVALID",
                format!("客户 Zone Token 校验失败：{err}"),
                Some("需要 Zone:Read、DNS:Edit".to_string()),
            )),
        }
    }

    // 2. 账号 / Tunnel
    let account_id = match service.account_id().await {
        Ok(id) => {
            facts.insert("account_id".to_string(), json!(id));
            Some(id)
        }
        Err(err) => {
            blocking.push(SaasIssue::blocking(
                "ACCOUNT_ID_MISSING",
                format!("无法确定 Cloudflare Account ID：{err}"),
                Some("请先在「内网穿透」页保存账号 API Token 或连接 Tunnel Token".to_string()),
            ));
            None
        }
    };
    let tunnel_status = service.tunnel.status().await;
    facts.insert(
        "tunnel".to_string(),
        json!({
            "running": tunnel_status.running,
            "healthy": tunnel_status.healthy,
            "connections": tunnel_status.connections,
            "tunnel_id": input.tunnel_id.clone(),
        }),
    );
    if !tunnel_status.running {
        warnings.push(SaasIssue::warning(
            "TUNNEL_NOT_RUNNING",
            "Tunnel 当前未运行，切换后访问域名会返回 502/1033",
            Some("请先在「内网穿透」页启动 Tunnel".to_string()),
        ));
    } else if !tunnel_status.healthy {
        warnings.push(SaasIssue::warning(
            "TUNNEL_UNHEALTHY",
            "Tunnel 进程在运行但未健康，建议先检查连接器",
            None,
        ));
    }

    let mut routes = Vec::new();
    if let Some(account_id) = account_id.as_deref() {
        match service
            .tunnel
            .cloudflare_tunnel_detail(&input.tunnel_id)
            .await
        {
            Ok(detail) => {
                facts.insert("tunnel_name".to_string(), json!(detail.tunnel.name));
                facts.insert("config_loaded".to_string(), json!(detail.config_loaded));
                facts.insert("config_src".to_string(), json!(detail.tunnel.config_src));
                if detail.tunnel.config_src.eq_ignore_ascii_case("local")
                    && input.allow_ingress_write
                {
                    blocking.push(SaasIssue::blocking(
                        "TUNNEL_LOCAL_CONFIG",
                        "该 Tunnel 使用本地配置（config_src=local），写入 Cloudflare 远程 ingress 不会生效",
                        Some("请先在 Tunnel 侧改用 Cloudflare 远程配置，或手动在本地 ingress 添加主机名".to_string()),
                    ));
                }
                if let Some(err) = &detail.error {
                    warnings.push(SaasIssue::warning("INGRESS_READ_FAILED", err.clone(), None));
                }
                routes = detail
                    .routes
                    .iter()
                    .map(|route| {
                        json!({
                            "hostname": route.hostname,
                            "path": route.path,
                            "service": route.service,
                        })
                    })
                    .collect();
                let _ = account_id;
            }
            Err(err) => blocking.push(SaasIssue::blocking(
                "TUNNEL_NOT_FOUND",
                format!("读取 Tunnel 详情失败：{err}"),
                Some(
                    "确认 Tunnel ID 属于当前账号，且 Token 具备 Cloudflare Tunnel:Read".to_string(),
                ),
            )),
        }
    }
    facts.insert("ingress".to_string(), json!(routes));
    let has_ingress = routes.iter().any(|route| {
        route
            .get("hostname")
            .and_then(|value| value.as_str())
            .map(|host| {
                host.eq_ignore_ascii_case(&input.public_hostname)
                    && route
                        .get("path")
                        .and_then(|value| value.as_str())
                        .map(is_root_path)
                        .unwrap_or(true)
            })
            .unwrap_or(false)
    });
    facts.insert("public_hostname_ingress".to_string(), json!(has_ingress));
    if !has_ingress && !input.allow_ingress_write {
        blocking.push(SaasIssue::blocking(
            "INGRESS_MISSING",
            format!(
                "Tunnel ingress 中没有 {}；开启「自动补全 ingress」或先手动添加",
                input.public_hostname
            ),
            Some("也可在向导中勾选自动补全，并填写源站服务地址".to_string()),
        ));
    } else if !has_ingress {
        warnings.push(SaasIssue::warning(
            "INGRESS_WILL_BE_CREATED",
            format!(
                "将自动为 {} 创建 ingress → {}",
                input.public_hostname, input.ingress_service
            ),
            None,
        ));
    }

    // 3. SaaS 开关与配额
    match saas_client.count_custom_hostnames(&saas_zone.id).await {
        Ok(count) => {
            facts.insert("custom_hostname_count".to_string(), json!(count));
            if count >= 100 {
                warnings.push(SaasIssue::warning(
                    "CUSTOM_HOSTNAME_QUOTA",
                    format!("该 SaaS Zone 已有 {count} 个 Custom Hostname，超出 100 个后按 $0.10/月计费"),
                    Some("请确认账号已启用按量计费".to_string()),
                ));
            }
        }
        Err(err) => blocking.push(SaasIssue::blocking(
            "SAAS_NOT_ENABLED",
            format!("无法读取 Custom Hostname 列表：{err}"),
            Some("请确认 SaaS Zone 已启用 Cloudflare for SaaS，且 Token 具备 SSL and Certificates:Read".to_string()),
        )),
    }

    let existing_ch = match saas_client
        .list_custom_hostnames(&saas_zone.id, Some(&input.public_hostname))
        .await
    {
        Ok(items) => items
            .into_iter()
            .find(|item| item.hostname.eq_ignore_ascii_case(&input.public_hostname)),
        Err(err) => {
            blocking.push(SaasIssue::blocking(
                "CUSTOM_HOSTNAME_READ_FAILED",
                format!("读取 Custom Hostname 失败：{err}"),
                Some("需要 SSL and Certificates:Read / Edit".to_string()),
            ));
            None
        }
    };
    let existing_fallback = match saas_client.get_fallback_origin(&saas_zone.id).await {
        Ok(origin) => origin,
        Err(err) => {
            blocking.push(SaasIssue::blocking(
                "FALLBACK_ORIGIN_READ_FAILED",
                format!("读取 Fallback Origin 失败：{err}"),
                Some("需要 SSL and Certificates:Read / Edit".to_string()),
            ));
            None
        }
    };
    if let Some(origin) = &existing_fallback {
        if !origin.origin.eq_ignore_ascii_case(&input.fallback_origin) {
            blocking.push(SaasIssue::blocking(
                "FALLBACK_ORIGIN_CONFLICT",
                format!(
                    "该 SaaS Zone 已有 Fallback Origin {}，与本次 {} 不一致；覆盖会影响同 Zone 其他 Custom Hostname",
                    origin.origin, input.fallback_origin
                ),
                Some("请改用该 Zone 现有回退源，或为 SaaS 回退源使用独立 Zone".to_string()),
            ));
        }
    }
    facts.insert(
        "custom_hostname".to_string(),
        existing_ch
            .as_ref()
            .map(custom_hostname_fact)
            .unwrap_or(Value::Null),
    );
    facts.insert(
        "fallback_origin".to_string(),
        existing_fallback
            .as_ref()
            .map(|origin| {
                json!({
                    "origin": origin.origin,
                    "status": origin.status,
                    "errors": origin.errors,
                })
            })
            .unwrap_or(Value::Null),
    );
    if let Some(ch) = &existing_ch {
        if ch.status == "active" && ch.ssl.as_ref().map(|ssl| ssl.status.as_str()) == Some("active")
        {
            warnings.push(SaasIssue::warning(
                "CUSTOM_HOSTNAME_ACTIVE",
                format!(
                    "{} 已有激活的 Custom Hostname，将复用",
                    input.public_hostname
                ),
                None,
            ));
        } else if ch.hostname_type == "cf_managed" {
            warnings.push(SaasIssue::warning(
                "CUSTOM_HOSTNAME_CF_MANAGED",
                "该主机名使用 Cloudflare 托管的 DNS，无法给第三方 CNAME 接入",
                Some("请确认访问域名使用外部 DNS；或删除该 Custom Hostname 后重建".to_string()),
            ));
        }
    }

    // 4. 现有记录
    let fallback_records = saas_client
        .list_records(&saas_zone.id, None, Some(&input.fallback_origin))
        .await
        .unwrap_or_default();
    let customer_records = customer_client
        .list_records(&customer_zone.id, None, Some(&input.public_hostname))
        .await
        .unwrap_or_default();
    let acceleration_records = saas_client
        .list_records(&saas_zone.id, None, Some(&input.acceleration_hostname))
        .await
        .unwrap_or_default();
    facts.insert(
        "records".to_string(),
        json!({
            "fallback": records_fact(&fallback_records),
            "customer": records_fact(&customer_records),
            "acceleration": records_fact(&acceleration_records),
        }),
    );
    if let Some(conflict) = customer_records.iter().find(|record| {
        matches!(
            record.record_type.to_ascii_uppercase().as_str(),
            "MX" | "NS" | "SOA" | "TXT"
        )
    }) {
        blocking.push(SaasIssue::blocking(
            "RECORD_CONFLICT",
            format!(
                "{} 存在 {} 记录，无法切换到 CNAME，请先手工处理",
                input.public_hostname, conflict.record_type
            ),
            None,
        ));
    }
    for (label, records) in [
        ("回退源", &fallback_records),
        ("加速入口", &acceleration_records),
    ] {
        if input.acceleration_mode == "a" && label == "加速入口" {
            continue;
        }
        if let Some(conflict) = records.iter().find(|record| {
            !matches!(
                record.record_type.to_ascii_uppercase().as_str(),
                "A" | "AAAA" | "CNAME"
            )
        }) {
            blocking.push(SaasIssue::blocking(
                "RECORD_CONFLICT",
                format!(
                    "{} {} 存在 {} 记录，无法写入目标 CNAME，请先手工处理",
                    label,
                    if label == "回退源" {
                        input.fallback_origin.as_str()
                    } else {
                        input.acceleration_hostname.as_str()
                    },
                    conflict.record_type
                ),
                None,
            ));
        }
    }

    // 5. 证书验证方式限制
    if existing_ch
        .as_ref()
        .map(|ch| ch.hostname_type == "cf_managed")
        .unwrap_or(false)
    {
        blocking.push(SaasIssue::blocking(
            "CF_MANAGED_HOSTNAME",
            "该主机名由 Cloudflare 托管 DNS，不能按第三方 CNAME 方式接入",
            Some("请使用外部 DNS 的域名，或先在 Cloudflare 中删除该 Custom Hostname".to_string()),
        ));
    }
    if input.ssl_method == "http"
        && existing_ch
            .as_ref()
            .map(|ch| ch.ssl.as_ref().map(|ssl| ssl.method.as_str()) == Some("txt"))
            .unwrap_or(false)
    {
        warnings.push(SaasIssue::warning(
            "SSL_METHOD_CHANGE",
            "将把现有 Custom Hostname 的验证方式从 TXT 改为 HTTP",
            Some("切换验证方式会触发重新签发证书，期间可能短暂不可用".to_string()),
        ));
    }

    // 6. CAA 预检
    if let Ok(caa) = customer_client
        .list_records(&customer_zone.id, Some("CAA"), None)
        .await
    {
        if !caa.is_empty() {
            let tags: Vec<String> = caa
                .iter()
                .map(|record| format!("{} {}", record.name, record.content))
                .collect();
            let allows_common_ca = caa.iter().any(|record| {
                let content = record.content.to_ascii_lowercase();
                content.contains("letsencrypt")
                    || content.contains("digicert")
                    || content.contains("google")
                    || content.contains("sectigo")
            });
            facts.insert("caa".to_string(), json!(tags));
            if !allows_common_ca {
                warnings.push(SaasIssue::warning(
                    "CAA_RESTRICTED",
                    format!("客户 Zone 存在 CAA 记录，可能阻止 Cloudflare 为 Custom Hostname 签发证书：{}", tags.join("；")),
                    Some("请确认 CAA 允许 letsencrypt.org / digicert.com / pki.goog 等 CA".to_string()),
                ));
            }
        }
    }

    // 7. 优选目标
    if let Some((target, detail)) = &auto_preferred {
        warnings.push(SaasIssue::warning(
            "AUTO_PREFERRED_TARGET",
            format!("未填写优选域名，已自动选择 {target}{detail}"),
            Some("可在第三步「优选域名（CNAME 目标）」中手动修改".to_string()),
        ));
    }
    let mut resolved = input.clone();
    if resolved.acceleration_mode == "cname" {
        let chain = resolver::resolve_cname_chain(&service.http, &resolved.preferred_target).await;
        let ips = resolver::resolve_domain(&service.http, &resolved.preferred_target, false)
            .await
            .unwrap_or_default();
        let cf_ips: Vec<String> = ips
            .iter()
            .filter(|ip| resolver::is_cloudflare_ip(ip))
            .map(|ip| ip.to_string())
            .collect();
        facts.insert(
            "preferred_target".to_string(),
            json!({
                "target": resolved.preferred_target,
                "cname_chain": chain,
                "resolved_ips": ips.iter().map(|ip| ip.to_string()).collect::<Vec<_>>(),
                "cloudflare_ips": cf_ips,
            }),
        );
        if cf_ips.is_empty() {
            warnings.push(SaasIssue::warning(
                "PREFERRED_NOT_CLOUDFLARE",
                format!(
                    "优选域名 {} 当前解析不到 Cloudflare 边缘 IP，加速可能不生效",
                    resolved.preferred_target
                ),
                Some("请确认优选域名可用，或换用其他 CNAME 优选域名".to_string()),
            ));
        }
    } else {
        if resolved.preferred_ips.is_empty() {
            if let Some(source) = resolved.source_domain_id.clone() {
                match service.speedtest.best_ips(&source).await {
                    Ok((ips, _)) => {
                        resolved.preferred_ips = ips
                            .into_iter()
                            .take(resolved.record_count)
                            .collect::<Vec<_>>();
                    }
                    Err(err) => warnings.push(SaasIssue::warning(
                        "NO_SPEEDTEST_RESULT",
                        format!("关联测速源域名暂无可用 IP：{err}"),
                        Some(
                            "请先到「域名路由跳点测试」页完成一次测速，或直接填写优选 IP"
                                .to_string(),
                        ),
                    )),
                }
            }
        }
        if resolved.preferred_ips.len() < resolved.record_count {
            warnings.push(SaasIssue::warning(
                "NOT_ENOUGH_IPS",
                format!(
                    "仅有 {} 个可用优选 IP，少于计划写入的 {} 条 A 记录",
                    resolved.preferred_ips.len(),
                    resolved.record_count
                ),
                None,
            ));
        }
        let invalid: Vec<&String> = resolved
            .preferred_ips
            .iter()
            .filter(|ip| {
                ip.parse::<std::net::Ipv4Addr>()
                    .ok()
                    .map(|ip| !resolver::is_cloudflare_ip(&std::net::IpAddr::V4(ip)))
                    .unwrap_or(true)
            })
            .collect();
        if !invalid.is_empty() {
            blocking.push(SaasIssue::blocking(
                "INVALID_PREFERRED_IP",
                format!("以下 IP 不是 Cloudflare 边缘 IPv4：{:?}", invalid),
                Some("优选 IP 必须来自 https://www.cloudflare.com/ips-v4".to_string()),
            ));
        }
        facts.insert("preferred_ips".to_string(), json!(resolved.preferred_ips));
    }

    facts.insert("resolved_input".to_string(), json!(resolved));
    facts.insert("checked_at".to_string(), json!(Utc::now()));
    Ok(SaasPreflight {
        ok: blocking.is_empty(),
        blocking,
        warnings,
        facts: Value::Object(facts),
    })
}

pub async fn run_plan(service: &SaasService, input: &SaasInput) -> AppResult<SaasPlan> {
    let preflight = run_preflight(service, input).await?;
    let mut resolved = preflight
        .facts
        .get("resolved_input")
        .cloned()
        .and_then(|value| serde_json::from_value::<SaasInput>(value).ok())
        .unwrap_or_else(|| input.clone());
    resolved = sanitize_input(&service.config.snapshot().await, &resolved)?;
    let cfg = service.config.snapshot().await;
    let saas_zone = SaasService::zone(&cfg, &resolved.saas_zone_id)
        .cloned()
        .ok_or_else(|| AppError::bad_request("SaaS Zone 不存在"))?;
    let customer_zone = SaasService::zone(&cfg, &resolved.customer_zone_id)
        .cloned()
        .ok_or_else(|| AppError::bad_request("客户 Zone 不存在"))?;
    let saas_client = service.client_for_zone(&resolved, &saas_zone.id).await?;
    let customer_client = service
        .client_for_zone(&resolved, &customer_zone.id)
        .await?;

    let fallback_records = saas_client
        .list_records(&saas_zone.id, None, Some(&resolved.fallback_origin))
        .await
        .unwrap_or_default();
    let customer_records = customer_client
        .list_records(&customer_zone.id, None, Some(&resolved.public_hostname))
        .await
        .unwrap_or_default();
    let acceleration_records = saas_client
        .list_records(&saas_zone.id, None, Some(&resolved.acceleration_hostname))
        .await
        .unwrap_or_default();
    let existing_ch = saas_client
        .list_custom_hostnames(&saas_zone.id, Some(&resolved.public_hostname))
        .await
        .unwrap_or_default()
        .into_iter()
        .find(|item| {
            item.hostname
                .eq_ignore_ascii_case(&resolved.public_hostname)
        });
    let existing_fallback = saas_client
        .get_fallback_origin(&saas_zone.id)
        .await
        .unwrap_or(None);
    let routes = service
        .tunnel
        .cloudflare_tunnel_detail(&resolved.tunnel_id)
        .await
        .map(|detail| detail.routes)
        .unwrap_or_default();
    let has_ingress = routes.iter().any(|route| {
        route
            .hostname
            .as_deref()
            .map(|host| {
                host.eq_ignore_ascii_case(&resolved.public_hostname)
                    && route.path.as_deref().map(is_root_path).unwrap_or(true)
            })
            .unwrap_or(false)
    });

    let tunnel_target = format!("{}.cfargotunnel.com", resolved.tunnel_id);
    let acceleration_after = if resolved.acceleration_mode == "a" {
        json!({
            "type": "A",
            "name": resolved.acceleration_hostname,
            "values": resolved.preferred_ips,
            "proxied": false,
            "ttl": resolved.ttl,
        })
    } else {
        json!({
            "type": "CNAME",
            "name": resolved.acceleration_hostname,
            "content": resolved.preferred_target,
            "proxied": false,
            "ttl": resolved.ttl,
        })
    };
    let mut steps = Vec::new();
    steps.push(SaasPlanStep {
        id: "tunnel_ingress".to_string(),
        title: format!("Tunnel ingress：{}", resolved.public_hostname),
        resource_type: "tunnel_ingress".to_string(),
        action: if has_ingress {
            "keep".to_string()
        } else if resolved.allow_ingress_write {
            "create".to_string()
        } else {
            "missing".to_string()
        },
        risk: "high".to_string(),
        before: Some(json!(routes
            .iter()
            .map(|route| json!({
                "hostname": route.hostname,
                "path": route.path,
                "service": route.service,
            }))
            .collect::<Vec<_>>())),
        after: Some(json!({
            "hostname": resolved.public_hostname,
            "service": resolved.ingress_service,
        })),
        depends_on: vec![],
        message: if has_ingress {
            "已存在同主机名 ingress，保持不动".to_string()
        } else if resolved.allow_ingress_write {
            format!(
                "将新增 ingress → {}，并保留 catch-all",
                resolved.ingress_service
            )
        } else {
            "缺少 ingress，执行阶段会失败".to_string()
        },
    });
    steps.push(SaasPlanStep {
        id: "fallback_record".to_string(),
        title: format!("回退源 CNAME：{}", resolved.fallback_origin),
        resource_type: "dns_record".to_string(),
        action: "ensure".to_string(),
        risk: "medium".to_string(),
        before: Some(json!(records_fact(&fallback_records))),
        after: Some(json!({
            "type": "CNAME",
            "name": resolved.fallback_origin,
            "content": tunnel_target,
            "proxied": true,
            "ttl": 1,
        })),
        depends_on: vec![],
        message: "回退源必须 Proxied 指向 cfargotunnel.com".to_string(),
    });
    steps.push(SaasPlanStep {
        id: "fallback_origin".to_string(),
        title: "SaaS Fallback Origin".to_string(),
        resource_type: "fallback_origin".to_string(),
        action: if existing_fallback
            .as_ref()
            .map(|origin| {
                origin
                    .origin
                    .eq_ignore_ascii_case(&resolved.fallback_origin)
            })
            .unwrap_or(false)
        {
            "keep".to_string()
        } else {
            "update".to_string()
        },
        risk: "medium".to_string(),
        before: Some(json!(existing_fallback.as_ref().map(|origin| json!({
            "origin": origin.origin,
            "status": origin.status,
            "errors": origin.errors,
        })))),
        after: Some(json!({ "origin": resolved.fallback_origin })),
        depends_on: vec!["fallback_record".to_string()],
        message: "Fallback Origin 必须是 Proxied 主机名，等待 active 后创建 Custom Hostname"
            .to_string(),
    });
    steps.push(SaasPlanStep {
        id: "acceleration_record".to_string(),
        title: format!("加速入口：{}", resolved.acceleration_hostname),
        resource_type: "dns_record".to_string(),
        action: "ensure".to_string(),
        risk: "medium".to_string(),
        before: Some(json!(records_fact(&acceleration_records))),
        after: Some(acceleration_after),
        depends_on: vec![],
        message: "加速入口必须 DNS only；Cloudflare 边缘 IP 仅允许写在该主机名".to_string(),
    });
    steps.push(SaasPlanStep {
        id: "customer_validation_record".to_string(),
        title: format!("访问域名验证 CNAME：{}", resolved.public_hostname),
        resource_type: "dns_record".to_string(),
        action: "ensure".to_string(),
        risk: "medium".to_string(),
        before: Some(json!(records_fact(&customer_records))),
        after: Some(json!({
            "type": "CNAME",
            "name": resolved.public_hostname,
            "content": resolved.fallback_origin,
            "proxied": false,
            "ttl": resolved.ttl,
        })),
        depends_on: vec!["fallback_record".to_string(), "fallback_origin".to_string()],
        message: "先指向回退源完成 Custom Hostname / 证书激活".to_string(),
    });
    steps.push(SaasPlanStep {
        id: "custom_hostname".to_string(),
        title: format!("Custom Hostname：{}", resolved.public_hostname),
        resource_type: "custom_hostname".to_string(),
        action: existing_ch
            .as_ref()
            .map(|ch| {
                if ch.ssl.as_ref().map(|ssl| ssl.method.as_str())
                    == Some(resolved.ssl_method.as_str())
                {
                    "keep".to_string()
                } else {
                    "update_ssl".to_string()
                }
            })
            .unwrap_or_else(|| "create".to_string()),
        risk: "medium".to_string(),
        before: Some(json!(existing_ch.as_ref().map(custom_hostname_fact))),
        after: Some(json!({
            "hostname": resolved.public_hostname,
            "ssl_method": resolved.ssl_method,
            "ssl_type": "dv",
        })),
        depends_on: vec!["customer_validation_record".to_string()],
        message: "创建/复用 Custom Hostname，并写入 API 返回的 TXT / HTTP 验证记录".to_string(),
    });
    steps.push(SaasPlanStep {
        id: "validation_records".to_string(),
        title: "证书 / 归属验证记录".to_string(),
        resource_type: "dns_record".to_string(),
        action: "ensure_from_api".to_string(),
        risk: "low".to_string(),
        before: None,
        after: Some(json!({
            "note": "TXT 名称与值以 Custom Hostname 详情接口返回为准；支持 TXT 与 DCV Delegation CNAME",
            "ssl_method": resolved.ssl_method,
        })),
        depends_on: vec!["custom_hostname".to_string()],
        message: "不猜测 TXT 值，创建后按 API 返回补写并轮询激活".to_string(),
    });
    steps.push(SaasPlanStep {
        id: "cutover".to_string(),
        title: format!("切流到优选入口：{}", resolved.acceleration_hostname),
        resource_type: "dns_record".to_string(),
        action: "cutover".to_string(),
        risk: "high".to_string(),
        before: Some(json!({
            "name": resolved.public_hostname,
            "content": resolved.fallback_origin,
        })),
        after: Some(json!({
            "type": "CNAME",
            "name": resolved.public_hostname,
            "content": resolved.acceleration_hostname,
            "proxied": false,
            "ttl": resolved.ttl,
        })),
        depends_on: vec![
            "custom_hostname".to_string(),
            "validation_records".to_string(),
        ],
        message: "仅在 Custom Hostname 与证书 active 后执行；失败自动回退到回退源".to_string(),
    });
    steps.push(SaasPlanStep {
        id: "verify".to_string(),
        title: "端到端验证".to_string(),
        resource_type: "verification".to_string(),
        action: "verify".to_string(),
        risk: "low".to_string(),
        before: None,
        after: Some(json!({
            "dns": "CNAME 链包含加速入口",
            "http": format!("https://{}{}", resolved.public_hostname, resolved.verify_path),
            "expect_status": resolved.verify_expect_status,
            "body_contains": resolved.verify_body_contains,
            "tunnel": "运行且健康",
            "custom_hostname": "active",
            "ssl": "active",
        })),
        depends_on: vec!["cutover".to_string()],
        message: "DNS / TLS / HTTP / Cloudflare / Tunnel 五项验证".to_string(),
    });

    let plan_hash = hash_json(&json!({
        "steps": steps,
        "input": resolved,
    }));
    *service.last_plan.write().await = Some((plan_hash.clone(), resolved.clone()));
    Ok(SaasPlan {
        ok: preflight.ok && steps.iter().all(|step| step.action != "missing"),
        plan_hash,
        steps,
        warnings: preflight.warnings,
        resolved_input: resolved,
    })
}

fn custom_hostname_fact(ch: &CfCustomHostname) -> Value {
    json!({
        "id": ch.id,
        "hostname": ch.hostname,
        "status": ch.status,
        "type": ch.hostname_type,
        "ssl_status": ch.ssl.as_ref().map(|ssl| ssl.status.clone()),
        "ssl_method": ch.ssl.as_ref().map(|ssl| ssl.method.clone()),
        "validation_errors": ch.ssl.as_ref().map(|ssl| ssl.validation_errors.iter().map(|e| e.message.clone()).collect::<Vec<_>>()).unwrap_or_default(),
        "verification_errors": ch.verification_errors,
    })
}

fn is_root_path(path: &str) -> bool {
    matches!(path.trim(), "" | "/")
}

fn records_fact(records: &[crate::cloudflare_dns::client::CfRecord]) -> Value {
    json!(records
        .iter()
        .map(|record| json!({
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
        }))
        .collect::<Vec<_>>())
}

/// FNV-1a 64 位，避免为计划指纹新增依赖；同一进程内稳定即可。
pub(crate) fn hash_json(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("fnv1a64:{hash:016x}")
}

/// 供执行阶段复用的记录分布统计。
#[allow(dead_code)]
pub(crate) fn grouped_records(
    records: &[crate::cloudflare_dns::client::CfRecord],
) -> HashMap<String, usize> {
    let mut grouped = HashMap::new();
    for record in records {
        *grouped
            .entry(record.record_type.to_ascii_uppercase())
            .or_insert(0) += 1;
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_hash_is_stable_and_input_bound() {
        let a = json!({"input": {"hostname": "oes.example.com"}, "steps": [1, 2, 3]});
        let b = json!({"steps": [1, 2, 3], "input": {"hostname": "oes.example.com"}});
        let c = json!({"input": {"hostname": "oes.example.com"}, "steps": [1, 2, 4]});
        assert_eq!(hash_json(&a), hash_json(&b));
        assert_ne!(hash_json(&a), hash_json(&c));
    }

    #[test]
    fn root_path_detection_rejects_path_specific_ingress() {
        assert!(is_root_path(""));
        assert!(is_root_path("/"));
        assert!(!is_root_path("/api"));
    }
}
