//! SaaS 验证、优选刷新与回滚。

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use chrono::Utc;

use crate::common::error::{AppError, AppResult};
use crate::speedtest::resolver;

use super::provision::{ensure_acceleration_record, restore_before, snapshot_resources};
use super::types::{
    CloudflareVerification, DnsVerification, HttpVerification, SaasChange, SaasInput,
    SaasRefreshResult, SaasSnapshot, SaasStepResult, SaasVerification, TlsVerification,
    TunnelVerification,
};
use super::{sanitize_input, SaasService};

pub async fn run_verify(service: &SaasService, deep: bool) -> AppResult<SaasVerification> {
    let cfg = service.config.snapshot().await;
    if cfg.saas.public_hostname.trim().is_empty() {
        return Err(AppError::bad_request("SaaS 尚未配置访问域名"));
    }
    let input = sanitize_input(&cfg, &SaasInput::from_config(&cfg.saas))?;
    let phase = service.state.read().await.phase.clone();
    let expect_acceleration = matches!(phase.as_str(), "active" | "verifying");
    let expected_host = if expect_acceleration {
        input.acceleration_hostname.clone()
    } else {
        input.fallback_origin.clone()
    };

    let mut verification = SaasVerification {
        checked_at: Some(Utc::now()),
        ..Default::default()
    };

    // 1. DNS
    let chain = resolver::resolve_cname_chain(&service.http, &input.public_hostname).await;
    let ips = resolver::resolve_domain(&service.http, &input.public_hostname, false)
        .await
        .unwrap_or_default();
    let cloudflare_ips: Vec<String> = ips
        .iter()
        .filter(|ip| resolver::is_cloudflare_ip(ip))
        .map(|ip| ip.to_string())
        .collect();
    let dns_ok = chain
        .iter()
        .any(|item| item.eq_ignore_ascii_case(&expected_host));
    verification.dns = DnsVerification {
        ok: dns_ok,
        public_cname_chain: chain.clone(),
        acceleration_ips: cloudflare_ips.clone(),
        expected_target: expected_host.clone(),
        message: if dns_ok {
            format!("{} → {}", input.public_hostname, chain.join(" → "))
        } else {
            format!(
                "{} 的 CNAME 链未指向 {}（当前：{}）",
                input.public_hostname,
                expected_host,
                if chain.is_empty() {
                    "无 CNAME".to_string()
                } else {
                    chain.join(" → ")
                }
            )
        },
    };
    if !dns_ok {
        verification.errors.push(verification.dns.message.clone());
    }
    if !cloudflare_ips.is_empty()
        && input.acceleration_mode == "a"
        && !cloudflare_ips
            .iter()
            .any(|ip| input.preferred_ips.iter().any(|preferred| preferred == ip))
    {
        verification.errors.push(format!(
            "访问域名解析到 {:?}，与锁定优选 IP {:?} 不一致（可能仍在 DNS 缓存）",
            cloudflare_ips, input.preferred_ips
        ));
    }

    // 2. 本地 Tunnel
    let tunnel = service.tunnel.status().await;
    let metrics_port = service.config.snapshot().await.tunnel.metrics_port;
    let mut metrics_ready_connections = None;
    let mut metrics_ok = None;
    let mut metrics_note = String::new();
    if tunnel.running && metrics_port > 0 {
        let url = format!("http://127.0.0.1:{metrics_port}/ready");
        let request = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .no_proxy()
            .build();
        match request {
            Ok(client) => match client.get(&url).send().await {
                Ok(response) => match response.json::<serde_json::Value>().await {
                    Ok(value) => {
                        let ready = value
                            .get("readyConnections")
                            .and_then(|value| value.as_u64())
                            .unwrap_or(0);
                        metrics_ready_connections = Some(ready);
                        metrics_ok = Some(ready > 0);
                        metrics_note = format!("，metrics readyConnections={ready}");
                    }
                    Err(err) => {
                        metrics_ok = Some(false);
                        metrics_note = format!("，metrics 响应解析失败：{err}");
                    }
                },
                Err(err) => {
                    metrics_ok = Some(false);
                    metrics_note = format!("，metrics 不可达：{err}");
                }
            },
            Err(err) => {
                metrics_ok = Some(false);
                metrics_note = format!("，metrics 客户端创建失败：{err}");
            }
        }
    }
    let tunnel_ok = tunnel.running && tunnel.healthy && metrics_ok.unwrap_or(true);
    verification.tunnel = TunnelVerification {
        ok: tunnel_ok,
        running: tunnel.running,
        healthy: tunnel.healthy,
        connections: tunnel.connections,
        metrics_ready_connections,
        message: if tunnel.running && tunnel.healthy {
            format!("运行中，{} 个连接{metrics_note}", tunnel.connections)
        } else {
            format!(
                "running={}，healthy={}，last_error={}",
                tunnel.running,
                tunnel.healthy,
                tunnel
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "无".to_string())
            )
        },
    };
    if !verification.tunnel.ok {
        verification
            .errors
            .push(format!("Tunnel：{}", verification.tunnel.message));
    }

    // 3. Cloudflare 侧状态
    verification.cloudflare = check_cloudflare(service, &input).await;
    if !verification.cloudflare.ok {
        verification
            .errors
            .push(format!("Cloudflare：{}", verification.cloudflare.message));
    }

    if deep {
        // 4. TLS / HTTP
        let (tls, http) = check_https(&input, &cloudflare_ips).await;
        verification.tls = tls;
        verification.http = http;
        if !verification.tls.ok {
            verification
                .errors
                .push(format!("TLS：{}", verification.tls.message));
        }
        if !verification.http.ok {
            verification
                .errors
                .push(format!("HTTP：{}", verification.http.message));
        }
    } else {
        verification.tls = TlsVerification {
            ok: true,
            message: "轻量验证已跳过 TLS 探测".to_string(),
            ..Default::default()
        };
        verification.http = HttpVerification {
            ok: true,
            message: "轻量验证已跳过 HTTP 探测".to_string(),
            ..Default::default()
        };
    }

    verification.ok = verification.dns.ok
        && verification.tls.ok
        && verification.http.ok
        && verification.cloudflare.ok
        && verification.tunnel.ok;
    {
        let mut state = service.state.write().await;
        state.verification = Some(verification.clone());
        if verification.ok {
            state.last_verified_at = Some(Utc::now());
        }
    }
    if verification.ok {
        let _ = service
            .config
            .mutate(|cfg| {
                cfg.saas.last_verified_at = Some(Utc::now());
                if matches!(cfg.saas.last_state.as_str(), "verifying" | "cutover") {
                    cfg.saas.last_state = "active".to_string();
                }
            })
            .await;
    }
    let _ = service.persist_state().await;
    Ok(verification)
}

/// 轮询验证，用于切流后等待 DNS 传播。
pub async fn run_verify_with_retry(
    service: &SaasService,
    deep: bool,
    timeout_secs: u64,
) -> AppResult<SaasVerification> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut last = run_verify(service, deep).await?;
    while !last.ok && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(5)).await;
        last = run_verify(service, deep).await?;
    }
    Ok(last)
}

async fn check_cloudflare(service: &SaasService, input: &SaasInput) -> CloudflareVerification {
    let mut result = CloudflareVerification::default();
    let phase = service.state.read().await.phase.clone();
    let expect_acceleration = matches!(phase.as_str(), "active" | "verifying");
    let client = match service.client_for_saved_zone(&input.saas_zone_id).await {
        Ok(client) => client,
        Err(err) => {
            result.message = format!("无法读取 Cloudflare 客户端：{err}");
            return result;
        }
    };
    let ch = match client
        .list_custom_hostnames(&input.saas_zone_id, Some(&input.public_hostname))
        .await
    {
        Ok(items) => items
            .into_iter()
            .find(|item| item.hostname.eq_ignore_ascii_case(&input.public_hostname)),
        Err(err) => {
            result.message = format!("读取 Custom Hostname 失败：{err}");
            return result;
        }
    };
    let Some(ch) = ch else {
        result.message = "Custom Hostname 不存在".to_string();
        return result;
    };
    let ssl_status = ch
        .ssl
        .as_ref()
        .map(|ssl| ssl.status.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let fallback = client
        .get_fallback_origin(&input.saas_zone_id)
        .await
        .ok()
        .flatten();
    result.custom_hostname_status = Some(ch.status.clone());
    result.ssl_status = Some(ssl_status.clone());
    result.fallback_origin_status = fallback.as_ref().map(|origin| origin.status.clone());
    result.ssl_expires_on = ch.ssl.as_ref().and_then(|ssl| ssl.expires_on);

    // 记录回读：访问域名当前应指向加速入口（active）或回退源。
    let customer_client = match service.client_for_saved_zone(&input.customer_zone_id).await {
        Ok(client) => client,
        Err(err) => {
            result.message = format!("无法读取客户 Zone：{err}");
            return result;
        }
    };
    let customer_records = customer_client
        .list_records(&input.customer_zone_id, None, Some(&input.public_hostname))
        .await
        .unwrap_or_default();
    let expected_customer = if expect_acceleration {
        input.acceleration_hostname.clone()
    } else {
        input.fallback_origin.clone()
    };
    let customer_ok = customer_records.iter().any(|record| {
        record.record_type.eq_ignore_ascii_case("CNAME")
            && record.content.eq_ignore_ascii_case(&expected_customer)
            && !record.proxied
    });
    let fallback_records = client
        .list_records(&input.saas_zone_id, None, Some(&input.fallback_origin))
        .await
        .unwrap_or_default();
    let acceleration_records = client
        .list_records(
            &input.saas_zone_id,
            None,
            Some(&input.acceleration_hostname),
        )
        .await
        .unwrap_or_default();
    let tunnel_target = format!("{}.cfargotunnel.com", input.tunnel_id);
    let fallback_ok = fallback_records.iter().any(|record| {
        record.record_type.eq_ignore_ascii_case("CNAME")
            && record.content.eq_ignore_ascii_case(&tunnel_target)
            && record.proxied
    });
    let acceleration_ok = if !expect_acceleration {
        true
    } else if input.acceleration_mode == "a" {
        !input.preferred_ips.is_empty()
            && input.preferred_ips.iter().all(|ip| {
                acceleration_records.iter().any(|record| {
                    record.record_type.eq_ignore_ascii_case("A")
                        && record.content == *ip
                        && !record.proxied
                })
            })
    } else {
        acceleration_records.iter().any(|record| {
            record.record_type.eq_ignore_ascii_case("CNAME")
                && record.content.eq_ignore_ascii_case(&input.preferred_target)
                && !record.proxied
        })
    };
    let fallback_origin_ok = fallback
        .as_ref()
        .map(|origin| {
            origin.origin.eq_ignore_ascii_case(&input.fallback_origin) && origin.status == "active"
        })
        .unwrap_or(false);

    let mut issues = Vec::new();
    if ch.status != "active" {
        issues.push(format!("Custom Hostname 状态 {}", ch.status));
    }
    if ssl_status != "active" {
        let details = ch
            .ssl
            .as_ref()
            .map(|ssl| {
                ssl.validation_errors
                    .iter()
                    .map(|error| error.message.clone())
                    .collect::<Vec<_>>()
                    .join("；")
            })
            .unwrap_or_default();
        issues.push(format!(
            "SSL 状态 {ssl_status}{}",
            if details.is_empty() {
                String::new()
            } else {
                format!("（{details}）")
            }
        ));
    }
    if !customer_ok {
        issues.push(format!(
            "{} 未指向 {} 或不是 DNS only",
            input.public_hostname, expected_customer
        ));
    }
    if !fallback_ok {
        issues.push(format!(
            "{} 未 Proxied 指向 {}",
            input.fallback_origin, tunnel_target
        ));
    }
    if !acceleration_ok {
        issues.push(format!(
            "{} 的加速记录与配置不一致（期望 {}）",
            input.acceleration_hostname,
            if input.acceleration_mode == "a" {
                format!("A {:?}", input.preferred_ips)
            } else {
                format!("CNAME {}", input.preferred_target)
            }
        ));
    }
    if !fallback_origin_ok {
        issues.push("Fallback Origin 未 active 或与配置不一致".to_string());
    }
    result.ok = issues.is_empty();
    let expiry_warning = result
        .ssl_expires_on
        .filter(|date| *date < Utc::now() + chrono::Duration::days(30))
        .map(|date| format!("；证书将于 {} 到期，请关注续期", date.format("%Y-%m-%d")))
        .unwrap_or_default();
    result.message = if result.ok {
        format!(
            "Custom Hostname active，SSL active{}，记录回读一致{expiry_warning}",
            result
                .ssl_expires_on
                .map(|date| format!("（到期 {}）", date.format("%Y-%m-%d")))
                .unwrap_or_default()
        )
    } else {
        issues.join("；")
    };
    result
}

async fn check_https(
    input: &SaasInput,
    cloudflare_ips: &[String],
) -> (TlsVerification, HttpVerification) {
    let mut tls = TlsVerification::default();
    let mut http = HttpVerification::default();
    if cloudflare_ips.is_empty() {
        tls.message = "访问域名没有解析到 Cloudflare IP，无法探测 TLS".to_string();
        http.message = tls.message.clone();
        return (tls, http);
    }
    let path = if input.verify_path.starts_with('/') {
        input.verify_path.clone()
    } else {
        format!("/{}", input.verify_path)
    };
    let url = format!("https://{}{}", input.public_hostname, path);
    let mut last_error = String::new();
    for ip in cloudflare_ips.iter().take(4) {
        let Ok(addr) = ip.parse::<std::net::IpAddr>() else {
            continue;
        };
        let client = match reqwest::Client::builder()
            .resolve(&input.public_hostname, SocketAddr::new(addr, 443))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            .build()
        {
            Ok(client) => client,
            Err(err) => {
                last_error = format!("构建 HTTPS 客户端失败：{err}");
                continue;
            }
        };
        let started = Instant::now();
        match client.get(&url).send().await {
            Ok(resp) => {
                let status = resp.status();
                let latency = started.elapsed().as_millis() as i64;
                let server = resp
                    .headers()
                    .get("server")
                    .and_then(|value| value.to_str().ok())
                    .map(|value| value.to_string());
                let cf_ray = resp
                    .headers()
                    .get("cf-ray")
                    .and_then(|value| value.to_str().ok())
                    .map(|value| value.to_string());
                let body = resp.bytes().await.unwrap_or_default();
                let body_text = String::from_utf8_lossy(&body[..body.len().min(8192)])
                    .replace(['\r', '\n'], " ");
                let preview = body_text
                    .chars()
                    .take(300)
                    .collect::<String>()
                    .trim()
                    .to_string();
                tls = TlsVerification {
                    ok: true,
                    ip: ip.clone(),
                    message: format!("TLS 握手成功（{ip}）"),
                };
                let status_ok = status.as_u16() == input.verify_expect_status;
                let body_ok = input
                    .verify_body_contains
                    .as_ref()
                    .map(|needle| body_text.contains(needle.as_str()))
                    .unwrap_or(true);
                http = HttpVerification {
                    ok: status_ok && body_ok,
                    status: Some(status.as_u16()),
                    latency_ms: Some(latency),
                    server,
                    cf_ray,
                    body_preview: if preview.is_empty() {
                        None
                    } else {
                        Some(preview.clone())
                    },
                    message: if status_ok && body_ok {
                        format!("HTTP {}，{}ms（{ip}）", status.as_u16(), latency)
                    } else if !status_ok {
                        format!(
                            "HTTP {}，期望 {}（{ip}）",
                            status.as_u16(),
                            input.verify_expect_status
                        )
                    } else {
                        format!(
                            "响应正文不包含期望内容「{}」",
                            input.verify_body_contains.clone().unwrap_or_default()
                        )
                    },
                };
                if http.ok {
                    return (tls, http);
                }
                last_error = http.message.clone();
                continue;
            }
            Err(err) => {
                let text = err.to_string();
                let cert_error = text.contains("certificate")
                    || text.contains("Certificate")
                    || text.contains("tls")
                    || text.contains("TLS")
                    || text.contains("handshake");
                tls = TlsVerification {
                    ok: false,
                    ip: ip.clone(),
                    message: if cert_error {
                        format!("TLS 证书 / 握手失败：{text}")
                    } else {
                        format!("HTTPS 连接失败：{text}")
                    },
                };
                http = HttpVerification {
                    ok: false,
                    status: None,
                    latency_ms: Some(started.elapsed().as_millis() as i64),
                    server: None,
                    cf_ray: None,
                    body_preview: None,
                    message: format!("请求 {url} 失败：{text}"),
                };
                last_error = text;
            }
        }
    }
    if !http.ok {
        http.message = if last_error.is_empty() {
            "没有可用的 Cloudflare IP 完成探测".to_string()
        } else {
            format!("请求 {url} 失败：{last_error}")
        };
    }
    (tls, http)
}

pub async fn run_refresh(service: &SaasService, trigger: &str) -> AppResult<SaasRefreshResult> {
    if service.running.load(Ordering::SeqCst) {
        return Err(AppError::conflict("已有 SaaS 任务在运行"));
    }
    service.running.store(true, Ordering::SeqCst);
    let result = run_refresh_inner(service, trigger).await;
    service.running.store(false, Ordering::SeqCst);
    result
}

async fn run_refresh_inner(service: &SaasService, trigger: &str) -> AppResult<SaasRefreshResult> {
    let _guard = service
        .lock
        .try_lock()
        .map_err(|_| AppError::conflict("SaaS 正在执行其他写操作"))?;
    let cfg = service.config.snapshot().await;
    if !cfg.saas.enabled {
        return Err(AppError::bad_request("SaaS 加速未启用"));
    }
    if trigger == "schedule" && !cfg.saas.auto_refresh {
        return Ok(SaasRefreshResult {
            ok: true,
            message: "自动刷新已关闭".to_string(),
            ..Default::default()
        });
    }
    if trigger == "schedule" && service.state.read().await.phase != "active" {
        return Ok(SaasRefreshResult {
            ok: true,
            message: "SaaS 未处于 active，跳过定时刷新".to_string(),
            ..Default::default()
        });
    }
    if trigger != "schedule" && service.state.read().await.phase != "active" {
        return Err(AppError::bad_request(
            "SaaS 当前不在 active 阶段，刷新只会改加速入口；请先重新执行一键配置或回滚",
        ));
    }
    let mut input = sanitize_input(&cfg, &SaasInput::from_config(&cfg.saas))?;
    let previous_ips = cfg.saas.preferred_ips.clone();
    if input.acceleration_mode == "a" {
        if let Some(source) = input.source_domain_id.clone() {
            match service.speedtest.best_ips(&source).await {
                Ok((ips, _)) => {
                    input.preferred_ips = ips
                        .into_iter()
                        .filter(|ip| {
                            ip.parse::<std::net::Ipv4Addr>()
                                .map(|ip| resolver::is_cloudflare_ip(&std::net::IpAddr::V4(ip)))
                                .unwrap_or(false)
                        })
                        .take(input.record_count)
                        .collect();
                    if input.preferred_ips.is_empty() {
                        return Err(AppError::upstream(
                            "A 模式刷新没有测速结果中的 Cloudflare 边缘 IPv4，已中止以避免写入错误解析",
                        ));
                    }
                    input.preferred_ips.sort();
                    input.preferred_ips.dedup();
                }
                Err(err) => {
                    return Err(AppError::upstream(format!(
                        "A 模式刷新需要测速结果，但读取失败：{err}"
                    )));
                }
            }
        }
    }
    let before = snapshot_resources(service, &input).await?;
    let started = Instant::now();
    let refreshed = async {
        let operator = if trigger == "schedule" {
            "scheduler"
        } else {
            "admin"
        };
        let message = ensure_acceleration_record(service, &input, operator).await?;
        // run_verify 从配置快照读取 A 模式期望 IP；刷新在验证前先写入新 IP，
        // 失败时再恢复旧值，否则 A 模式刷新会被自身旧配置误判。
        if input.acceleration_mode == "a" {
            service
                .config
                .mutate(|cfg| cfg.saas.preferred_ips = input.preferred_ips.clone())
                .await?;
        }
        let verification = run_verify_with_retry(service, false, 120).await?;
        if !verification.ok {
            return Err(AppError::upstream(if verification.errors.is_empty() {
                "刷新后验证未通过".to_string()
            } else {
                verification.errors.join("；")
            }));
        }
        Ok::<_, AppError>((message, verification))
    }
    .await;
    let after = snapshot_resources(service, &input)
        .await
        .unwrap_or_default();
    let mut change = SaasChange {
        id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_suffix()),
        action: "refresh".to_string(),
        status: "success".to_string(),
        phase: service.state.read().await.phase.clone(),
        operator: if trigger == "schedule" {
            "scheduler".to_string()
        } else {
            "admin".to_string()
        },
        trigger: trigger.to_string(),
        plan_hash: None,
        before,
        after,
        steps: Vec::new(),
        message: String::new(),
        created_at: Utc::now(),
        finished_at: Some(Utc::now()),
        rolled_back: false,
        can_delete_custom_hostname: false,
    };
    match refreshed {
        Ok((message, verification)) => {
            change.steps.push(SaasStepResult {
                id: "refresh".to_string(),
                title: "刷新优选入口".to_string(),
                status: "success".to_string(),
                message: message.clone(),
                elapsed_ms: started.elapsed().as_millis() as i64,
            });
            change.message = message.clone();
            {
                let mut state = service.state.write().await;
                state.last_refresh_at = Some(Utc::now());
                state.refresh_failures = 0;
                state.verification = Some(verification.clone());
            }
            let _ = service
                .config
                .mutate(|cfg| {
                    cfg.saas.last_refresh_at = Some(Utc::now());
                    if cfg.saas.acceleration_mode == "a" {
                        cfg.saas.preferred_ips = input.preferred_ips.clone();
                    }
                })
                .await;
            let _ = service.persist_state().await;
            service.push_history(change).await;
            service
                .logs
                .info("saas", format!("SaaS 优选刷新成功：{message}（{trigger}）"));
            Ok(SaasRefreshResult {
                ok: true,
                changed: if input.acceleration_mode == "a" {
                    input.preferred_ips.len()
                } else {
                    1
                },
                message,
                refreshed_at: Some(Utc::now()),
                verification: Some(verification),
            })
        }
        Err(err) => {
            // 刷新失败恢复旧加速记录，绝不动访问域名。
            let token = service.token_for_zone(&input, &input.saas_zone_id).await?;
            let _ = service
                .dns
                .restore_records(
                    Some(&token),
                    &input.saas_zone_id,
                    &input.acceleration_hostname,
                    &change.before.acceleration_records,
                )
                .await;
            if input.acceleration_mode == "a" {
                let _ = service
                    .config
                    .mutate(|cfg| cfg.saas.preferred_ips = previous_ips.clone())
                    .await;
            }
            let failures = {
                let mut state = service.state.write().await;
                state.refresh_failures += 1;
                state.last_refresh_at = Some(Utc::now());
                state.refresh_failures
            };
            change.status = "failed".to_string();
            change.message = err.to_string();
            change.steps.push(SaasStepResult {
                id: "refresh".to_string(),
                title: "刷新优选入口".to_string(),
                status: "failed".to_string(),
                message: err.to_string(),
                elapsed_ms: started.elapsed().as_millis() as i64,
            });
            let _ = service.persist_state().await;
            service.push_history(change).await;
            service
                .alerts
                .dispatch(
                    "saas_refresh_failed",
                    format!("SaaS 优选刷新失败（第 {failures} 次）：{err}"),
                )
                .await;
            service
                .logs
                .error("saas", format!("SaaS 优选刷新失败：{err}"));
            if failures >= 3 && cfg.saas.rollback_on_failure {
                let _ = service
                    .auto_fallback(&format!("连续 {failures} 次刷新失败：{err}"))
                    .await;
            }
            Err(err)
        }
    }
}

pub async fn run_rollback(
    service: &SaasService,
    change_id: &str,
    delete_custom_hostname: bool,
    restore_tunnel_ingress: bool,
    operator: &str,
) -> AppResult<SaasChange> {
    if service.running.load(Ordering::SeqCst) {
        return Err(AppError::conflict("已有 SaaS 任务在运行"));
    }
    service.running.store(true, Ordering::SeqCst);
    let result = run_rollback_inner(
        service,
        change_id,
        delete_custom_hostname,
        restore_tunnel_ingress,
        operator,
    )
    .await;
    service.running.store(false, Ordering::SeqCst);
    result
}

async fn run_rollback_inner(
    service: &SaasService,
    change_id: &str,
    delete_custom_hostname: bool,
    restore_tunnel_ingress: bool,
    operator: &str,
) -> AppResult<SaasChange> {
    let _guard = service
        .lock
        .try_lock()
        .map_err(|_| AppError::conflict("SaaS 正在执行其他写操作"))?;
    let original = service
        .history
        .read()
        .await
        .iter()
        .find(|change| change.id == change_id)
        .cloned()
        .ok_or_else(|| AppError::not_found("SaaS 变更记录不存在"))?;
    if original.rolled_back {
        return Err(AppError::bad_request("该变更已经回滚过"));
    }
    if !matches!(original.action.as_str(), "provision" | "refresh") {
        return Err(AppError::bad_request("该类变更不支持回滚"));
    }
    if original.action == "refresh" && delete_custom_hostname {
        return Err(AppError::bad_request(
            "刷新回滚只恢复加速入口，不允许删除 Custom Hostname",
        ));
    }
    {
        let history = service.history.read().await;
        if let Some(newer) = history.iter().find(|change| {
            change.id != original.id
                && change.created_at > original.created_at
                && matches!(change.action.as_str(), "provision" | "refresh")
                && !change.rolled_back
                && change.status == "success"
        }) {
            return Err(AppError::conflict(format!(
                "还有更新的成功变更 {}，请先回滚更新的变更，避免覆盖线上配置",
                newer.id
            )));
        }
    }
    let cfg = service.config.snapshot().await;
    let input = sanitize_input(&cfg, &SaasInput::from_config(&cfg.saas))?;
    service.set_phase("rolling_back").await;
    let current = snapshot_resources(service, &input)
        .await
        .unwrap_or_default();
    let restore = restore_before(
        service,
        &input,
        &original.before,
        delete_custom_hostname,
        !delete_custom_hostname,
        restore_tunnel_ingress,
        Some(&original.after.validation_records),
    )
    .await;
    // 如果这次 provision 之前本来就是 active（重复配置/换优选入口），回滚应恢复
    // 到 active，而不是把 SaaS 总开关关掉；首次配置回滚才回到 rolled_back。
    let restored_active = original.action == "refresh"
        || (!delete_custom_hostname
            && original.before.customer_records.iter().any(|record| {
                record.record_type.eq_ignore_ascii_case("CNAME")
                    && record
                        .content
                        .eq_ignore_ascii_case(&input.acceleration_hostname)
                    && !record.proxied
            }));
    let final_phase = if restored_active {
        "active"
    } else {
        "rolled_back"
    };
    let mut rollback_change = SaasChange {
        id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_suffix()),
        action: "rollback".to_string(),
        status: "success".to_string(),
        phase: final_phase.to_string(),
        operator: operator.to_string(),
        trigger: "manual".to_string(),
        plan_hash: None,
        before: current,
        after: SaasSnapshot::default(),
        steps: Vec::new(),
        message: format!("回滚变更 {change_id}"),
        created_at: Utc::now(),
        finished_at: Some(Utc::now()),
        rolled_back: false,
        can_delete_custom_hostname: false,
    };
    match restore {
        Ok(()) => {
            {
                let mut history = service.history.write().await;
                if let Some(change) = history.iter_mut().find(|change| change.id == change_id) {
                    change.rolled_back = true;
                }
            }
            {
                let mut state = service.state.write().await;
                state.phase = final_phase.to_string();
                state.last_error = None;
                state.verification = None;
            }
            rollback_change.after = snapshot_resources(service, &input)
                .await
                .unwrap_or_default();
            let was_provision = original.action == "provision";
            let rolled_back_ips: Vec<String> = original
                .before
                .acceleration_records
                .iter()
                .filter(|record| record.kind().eq_ignore_ascii_case("A"))
                .map(|record| record.content.clone())
                .collect();
            let _ = service
                .config
                .mutate(|cfg| {
                    cfg.saas.last_state = final_phase.to_string();
                    if was_provision && !restored_active {
                        cfg.saas.enabled = false;
                    } else {
                        cfg.saas.enabled = true;
                        if cfg.saas.acceleration_mode == "a" && !rolled_back_ips.is_empty() {
                            cfg.saas.preferred_ips = rolled_back_ips.clone();
                        }
                    }
                })
                .await;
            // 回滚后按文档要求做一次回退源/旧加速链路验证；验证失败不回滚回滚本身，
            // 只把它作为告警信息呈现，避免用户误以为流量已经恢复。
            let rollback_verify = run_verify(service, false).await;
            let verify_note = match &rollback_verify {
                Ok(verification) if verification.ok => "回滚后链路验证通过".to_string(),
                Ok(verification) => format!(
                    "回滚完成但链路验证未通过：{}",
                    verification.errors.join("；")
                ),
                Err(err) => format!("回滚完成但链路验证失败：{err}"),
            };
            rollback_change.steps.push(SaasStepResult {
                id: "rollback_verify".to_string(),
                title: "回滚后链路验证".to_string(),
                status: if matches!(&rollback_verify, Ok(v) if v.ok) {
                    "success".to_string()
                } else {
                    "warning".to_string()
                },
                message: verify_note.clone(),
                elapsed_ms: 0,
            });
            if !matches!(&rollback_verify, Ok(v) if v.ok) {
                service
                    .logs
                    .warn("saas", format!("{verify_note}；请检查回退源链路"));
            }
            rollback_change.steps.push(SaasStepResult {
                id: "rollback".to_string(),
                title: "恢复变更前快照".to_string(),
                status: "success".to_string(),
                message: "访问域名 / 加速入口 / 回退源 / 验证记录已恢复".to_string(),
                elapsed_ms: 0,
            });
            let _ = service.persist_state().await;
            service.push_history(rollback_change.clone()).await;
            service
                .logs
                .warn("saas", format!("{operator} 回滚了 SaaS 变更 {change_id}"));
            service
                .alerts
                .dispatch(
                    "saas_rolled_back",
                    format!("{operator} 回滚了 SaaS 变更 {change_id}"),
                )
                .await;
            Ok(rollback_change)
        }
        Err(err) => {
            service.set_phase("rollback_failed").await;
            rollback_change.status = "failed".to_string();
            rollback_change.message = err.to_string();
            rollback_change.steps.push(SaasStepResult {
                id: "rollback".to_string(),
                title: "恢复变更前快照".to_string(),
                status: "failed".to_string(),
                message: err.to_string(),
                elapsed_ms: 0,
            });
            service.push_history(rollback_change).await;
            service
                .alerts
                .dispatch(
                    "saas_rollback_failed",
                    format!("SaaS 回滚失败：{err}。请人工检查访问域名与回退源"),
                )
                .await;
            Err(err)
        }
    }
}

fn short_suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..6].to_string()
}

/// 供诊断展示：当前阶段与记录快照。
#[allow(dead_code)]
pub async fn current_snapshot(service: &SaasService) -> AppResult<SaasSnapshot> {
    let cfg = service.config.snapshot().await;
    let input = SaasInput::from_config(&cfg.saas);
    snapshot_resources(service, &input).await
}
