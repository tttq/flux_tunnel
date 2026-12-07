//! SaaS 一键配置执行：两阶段切换、激活轮询、自动回退与审计。

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::{json, Value};

use crate::cloudflare_dns::client::{CfClient, CfCustomHostname, CfRecord};
use crate::cloudflare_dns::records::RecordSnapshot;
use crate::common::error::{AppError, AppResult};
use crate::config::schema::ZoneConfig;

use super::preflight::{run_plan, run_preflight};
use super::types::{
    CustomHostnameSnapshot, FallbackOriginSnapshot, SaasChange, SaasInput, SaasJob, SaasPlan,
    SaasSnapshot, SaasStep, SaasStepResult,
};
use super::{sanitize_input, SaasService};

const STEP_IDS: &[(&str, &str)] = &[
    ("preflight", "预检"),
    ("snapshot", "快照当前配置"),
    ("tunnel_ingress", "检查 Tunnel ingress"),
    ("fallback_record", "写入回退源 CNAME"),
    ("fallback_origin", "配置 Fallback Origin"),
    ("acceleration_record", "写入加速入口"),
    ("customer_validation_record", "访问域名指向回退源"),
    ("custom_hostname", "创建 / 复用 Custom Hostname"),
    ("validation_records", "写入证书验证记录"),
    ("wait_activation", "等待证书激活"),
    ("cutover", "切流到优选入口"),
    ("verify", "端到端验证"),
    ("finalize", "保存状态"),
];

pub async fn apply(
    service: Arc<SaasService>,
    input: SaasInput,
    plan_hash: String,
    operator: String,
) -> AppResult<SaasJob> {
    if service
        .running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(AppError::conflict(
            "已有 SaaS 任务在运行，请等待完成或先取消",
        ));
    }
    let result = prepare_and_spawn(service.clone(), input, plan_hash, operator).await;
    if result.is_err() {
        service.running.store(false, Ordering::SeqCst);
    }
    result
}

async fn prepare_and_spawn(
    service: Arc<SaasService>,
    input: SaasInput,
    plan_hash: String,
    operator: String,
) -> AppResult<SaasJob> {
    if let Some(job) = service.job.read().await.as_ref() {
        if matches!(job.status.as_str(), "queued" | "running") {
            return Err(AppError::conflict("已有 SaaS 任务在运行"));
        }
    }
    let cfg = service.config.snapshot().await;
    if cfg.cloudflare.api_token_enc.trim().is_empty() {
        return Err(AppError::bad_request("尚未配置 Cloudflare 账号 API Token"));
    }
    let input = sanitize_input(&cfg, &input)?;
    let plan = run_plan(&service, &input).await?;
    ensure_plan_executable(&plan)?;
    if plan.plan_hash != plan_hash {
        return Err(AppError::conflict(
            "计划已变化（DNS / 证书 / 隧道状态可能被修改），请重新预检后再执行",
        ));
    }
    let resolved = plan.resolved_input.clone();
    let saas_zone_name = SaasService::zone_name(&cfg, &resolved.saas_zone_id);
    let customer_zone_name = SaasService::zone_name(&cfg, &resolved.customer_zone_id);
    let was_enabled = cfg.saas.enabled;
    // 只有重新应用当前域名时才继承总开关；切到另一个域名时，
    // 必须等新域名验证成功后再置为启用，避免失败后误显示“已启用”。
    let keep_enabled = was_enabled
        && cfg
            .saas
            .public_hostname
            .eq_ignore_ascii_case(&resolved.public_hostname);
    let tunnel_name = service
        .tunnel
        .cloudflare_tunnel_detail(&resolved.tunnel_id)
        .await
        .map(|detail| detail.tunnel.name)
        .unwrap_or_default();
    // 切换域名前先保存当前域名的配置，保证两个域名都能从下拉框切回。
    service.remember_current_profile().await?;
    // 先以“非当前域名”的草稿状态保存目标域名，避免继承旧域名的
    // applying / last_verified_at 元数据。
    service.remember_profile(&resolved, false).await?;
    service
        .config
        .mutate(|cfg| {
            resolved.merge_into(&mut cfg.saas);
            cfg.saas.enabled = keep_enabled;
            cfg.saas.saas_zone_name = saas_zone_name;
            cfg.saas.customer_zone_name = customer_zone_name;
            cfg.saas.tunnel_name = tunnel_name;
            cfg.saas.last_state = "applying".to_string();
        })
        .await?;

    let steps = STEP_IDS
        .iter()
        .map(|(id, title)| SaasStep::new(id, title))
        .collect::<Vec<_>>();
    let job_id = service.create_job("provision", steps).await;
    service.start_job().await;
    service.set_phase("applying").await;
    service.logs.info(
        "saas",
        format!("{operator} 启动 SaaS 一键配置任务 {job_id}"),
    );

    let job = service.job(&job_id).await.unwrap_or_default();
    let service_for_task = service.clone();
    tokio::spawn(async move {
        let result = run_job(
            service_for_task.clone(),
            job_id.clone(),
            resolved,
            plan_hash,
            operator,
        )
        .await;
        if let Err(err) = result {
            service_for_task
                .logs
                .error("saas", format!("SaaS 任务 {job_id} 失败：{err}"));
        }
        service_for_task.running.store(false, Ordering::SeqCst);
    });
    Ok(job)
}

fn ensure_plan_executable(plan: &SaasPlan) -> AppResult<()> {
    if !plan.ok {
        let missing: Vec<String> = plan
            .steps
            .iter()
            .filter(|step| step.action == "missing")
            .map(|step| step.title.clone())
            .collect();
        if !missing.is_empty() {
            return Err(AppError::bad_request(format!(
                "计划不可执行，缺少：{}",
                missing.join("；")
            )));
        }
        return Err(AppError::bad_request("预检未通过，请先修复阻断项"));
    }
    Ok(())
}

async fn run_job(
    service: Arc<SaasService>,
    job_id: String,
    input: SaasInput,
    plan_hash: String,
    operator: String,
) -> AppResult<()> {
    let started = Instant::now();
    let mut change = SaasChange {
        id: format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S"), short_suffix()),
        action: "provision".to_string(),
        status: "running".to_string(),
        phase: "applying".to_string(),
        operator: operator.clone(),
        trigger: "manual".to_string(),
        plan_hash: Some(plan_hash),
        before: SaasSnapshot::default(),
        after: SaasSnapshot::default(),
        steps: Vec::new(),
        message: String::new(),
        created_at: Utc::now(),
        finished_at: None,
        rolled_back: false,
        can_delete_custom_hostname: false,
    };
    let mut current_step = "preflight";
    let mut cutover_done = false;
    let mut rollback_failed = false;

    macro_rules! step_start {
        ($id:expr) => {{
            current_step = $id;
            service.with_job(|job| job.begin_step($id)).await;
            service
                .with_job(|job| job.progress = progress_for($id))
                .await;
        }};
    }
    macro_rules! step_ok {
        ($id:expr, $msg:expr) => {{
            let msg: String = ($msg).into();
            service
                .with_job(|job| job.finish_step($id, true, msg.clone()))
                .await;
            change.steps.push(SaasStepResult {
                id: $id.to_string(),
                title: step_title($id),
                status: "success".to_string(),
                message: msg,
                elapsed_ms: started.elapsed().as_millis() as i64,
            });
        }};
    }

    let result: AppResult<()> = async {
        step_start!("preflight");
        let preflight = run_preflight(&service, &input).await?;
        if !preflight.ok {
            return Err(AppError::bad_request(format!(
                "预检未通过：{}",
                preflight
                    .blocking
                    .iter()
                    .map(|issue| issue.message.clone())
                    .collect::<Vec<_>>()
                    .join("；")
            )));
        }
        step_ok!(
            "preflight",
            format!(
                "通过，{} 条提醒；将按两阶段切换执行",
                preflight.warnings.len()
            )
        );
        service.check_cancel(&job_id).await?;

        step_start!("snapshot");
        change.before = snapshot_resources(&service, &input).await?;
        let previous_ch = change.before.custom_hostname.clone();
        change.can_delete_custom_hostname = previous_ch.is_none();
        step_ok!(
            "snapshot",
            "已保存回退源 / 访问域名 / 加速入口 / 验证记录快照"
        );
        service.check_cancel(&job_id).await?;

        step_start!("tunnel_ingress");
        let ingress_msg = ensure_tunnel_ingress(&service, &input, &mut change).await?;
        step_ok!("tunnel_ingress", ingress_msg);
        service.check_cancel(&job_id).await?;

        step_start!("fallback_record");
        let tunnel_target = format!("{}.cfargotunnel.com", input.tunnel_id);
        service
            .dns
            .ensure_records_with_token(
                Some(&service.token_for_zone(&input, &input.saas_zone_id).await?),
                &input.saas_zone_id,
                &input.fallback_origin,
                "CNAME",
                std::slice::from_ref(&tunnel_target),
                true,
                1,
                false,
                &operator,
                "saas-provision",
            )
            .await?;
        step_ok!(
            "fallback_record",
            format!("{} → {}（Proxied）", input.fallback_origin, tunnel_target)
        );
        service.check_cancel(&job_id).await?;

        step_start!("fallback_origin");
        let origin_status = ensure_fallback_origin(&service, &input).await?;
        step_ok!(
            "fallback_origin",
            format!("{}，状态 {origin_status}", input.fallback_origin)
        );
        service.check_cancel(&job_id).await?;

        step_start!("acceleration_record");
        let accel_msg = ensure_acceleration_record(&service, &input, &operator).await?;
        step_ok!("acceleration_record", accel_msg);
        service.check_cancel(&job_id).await?;

        step_start!("customer_validation_record");
        service
            .dns
            .ensure_records_with_token(
                Some(
                    &service
                        .token_for_zone(&input, &input.customer_zone_id)
                        .await?,
                ),
                &input.customer_zone_id,
                &input.public_hostname,
                "CNAME",
                std::slice::from_ref(&input.fallback_origin),
                false,
                input.ttl,
                false,
                &operator,
                "saas-validation-stage",
            )
            .await?;
        step_ok!(
            "customer_validation_record",
            format!(
                "{} → {}（DNS only，先完成证书验证）",
                input.public_hostname, input.fallback_origin
            )
        );
        service.check_cancel(&job_id).await?;

        step_start!("custom_hostname");
        let ch = ensure_custom_hostname(&service, &input).await?;
        {
            let mut state = service.state.write().await;
            state.resources.custom_hostname_id = Some(ch.id.clone());
            state.resources.fallback_origin = Some(input.fallback_origin.clone());
        }
        let _ = service.persist_state().await;
        step_ok!(
            "custom_hostname",
            format!(
                "{}（{}，SSL {} / {}）",
                ch.id,
                ch.status,
                ch.ssl
                    .as_ref()
                    .map(|ssl| ssl.status.as_str())
                    .unwrap_or("unknown"),
                ch.ssl
                    .as_ref()
                    .map(|ssl| ssl.method.as_str())
                    .unwrap_or(&input.ssl_method)
            )
        );
        service.check_cancel(&job_id).await?;

        step_start!("validation_records");
        let (written, skipped) = ensure_validation_records(&service, &input, &ch).await?;
        step_ok!(
            "validation_records",
            format!("已写入 {written} 条验证记录，跳过 {skipped} 条（Zone 不在本地列表）")
        );
        service.check_cancel(&job_id).await?;

        step_start!("wait_activation");
        let ch = wait_activation(&service, &input, &job_id, &ch.id).await?;
        step_ok!(
            "wait_activation",
            format!(
                "Custom Hostname {}，SSL {}",
                ch.status,
                ch.ssl
                    .as_ref()
                    .map(|ssl| ssl.status.as_str())
                    .unwrap_or("unknown")
            )
        );
        service.check_cancel(&job_id).await?;

        step_start!("cutover");
        service
            .dns
            .ensure_records_with_token(
                Some(
                    &service
                        .token_for_zone(&input, &input.customer_zone_id)
                        .await?,
                ),
                &input.customer_zone_id,
                &input.public_hostname,
                "CNAME",
                std::slice::from_ref(&input.acceleration_hostname),
                false,
                input.ttl,
                false,
                &operator,
                "saas-cutover",
            )
            .await?;
        cutover_done = true;
        step_ok!(
            "cutover",
            format!(
                "{} → {}（DNS only）",
                input.public_hostname, input.acceleration_hostname
            )
        );
        service.check_cancel(&job_id).await?;

        step_start!("verify");
        service.set_phase("verifying").await;
        let verification = super::verify::run_verify_with_retry(&service, true, 300).await?;
        if !verification.ok {
            return Err(AppError::upstream(format!(
                "端到端验证未通过：{}",
                verification.errors.join("；")
            )));
        }
        step_ok!(
            "verify",
            format!(
                "DNS / TLS / HTTP / Cloudflare / Tunnel 全部通过{}",
                verification
                    .http
                    .latency_ms
                    .map(|ms| format!("，HTTP {ms}ms"))
                    .unwrap_or_default()
            )
        );

        step_start!("finalize");
        service.check_cancel(&job_id).await?;
        {
            let mut state = service.state.write().await;
            state.phase = "active".to_string();
            state.last_verified_at = Some(Utc::now());
            state.last_error = None;
            state.refresh_failures = 0;
            state.verification = Some(verification.clone());
        }
        service
            .config
            .mutate(|cfg| {
                cfg.saas.enabled = true;
                cfg.saas.last_state = "active".to_string();
                cfg.saas.last_verified_at = Some(Utc::now());
            })
            .await?;
        let _ = service.remember_profile(&input, true).await;
        let _ = service.persist_state().await;
        step_ok!("finalize", "SaaS 一键配置已启用");
        Ok(())
    }
    .await;

    // 失败时按阶段决定是否自动回退，避免把访问域名留在未验证的优选入口。
    let final_result = match result {
        Ok(()) => Ok(()),
        Err(err) => {
            if cutover_done {
                service.with_job(|job| job.begin_step("verify")).await;
                let fallback =
                    restore_before(&service, &input, &change.before, false, true, false, None)
                        .await;
                match fallback {
                    Ok(()) => {
                        let restored_active = change.before.customer_records.iter().any(|record| {
                            record.record_type.eq_ignore_ascii_case("CNAME")
                                && record
                                    .content
                                    .eq_ignore_ascii_case(&input.acceleration_hostname)
                                && !record.proxied
                        });
                        let msg = if restored_active {
                            format!("验证失败，已恢复到上一版加速配置：{err}")
                        } else {
                            format!(
                                "验证失败，已自动回退到回退源 {}：{err}",
                                input.fallback_origin
                            )
                        };
                        service
                            .with_job(|job| job.finish_step("verify", false, msg.clone()))
                            .await;
                        service
                            .set_phase(if restored_active {
                                "active"
                            } else {
                                "degraded"
                            })
                            .await;
                        let _ = super::verify::run_verify(&service, false).await;
                        service
                            .alerts
                            .dispatch("saas_verify_failed", msg.clone())
                            .await;
                        service.logs.warn("saas", msg.clone());
                        change.message = msg;
                        Err(err)
                    }
                    Err(rollback_err) => {
                        rollback_failed = true;
                        let msg = format!(
                            "验证失败且自动回退失败：{err}；回退错误：{rollback_err}。请立即把 {} CNAME 改回 {}",
                            input.public_hostname, input.fallback_origin
                        );
                        service.set_phase("rollback_failed").await;
                        service
                            .alerts
                            .dispatch("saas_rollback_failed", msg.clone())
                            .await;
                        service.logs.error("saas", msg.clone());
                        change.message = msg;
                        Err(err)
                    }
                }
            } else {
                let cancelled = service
                    .job(&job_id)
                    .await
                    .map(|job| job.status == "cancelled")
                    .unwrap_or(false);
                if !cancelled {
                    service.set_phase("failed_staged").await;
                }
                service
                    .alerts
                    .dispatch(
                        "saas_provision_failed",
                        format!("SaaS 配置失败（访问域名仍指向回退源）：{err}"),
                    )
                    .await;
                service
                    .with_job(|job| {
                        if let Some(step) = job.step_mut(current_step) {
                            step.status = "failed".to_string();
                            step.message = err.to_string();
                            step.finished_at = Some(Utc::now());
                        }
                    })
                    .await;
                change.message = format!("失败（访问域名仍指向回退源）：{err}");
                Err(err)
            }
        }
    };

    change.after = snapshot_resources(&service, &input)
        .await
        .unwrap_or_default();
    change.finished_at = Some(Utc::now());
    let cancelled = service
        .job(&job_id)
        .await
        .map(|job| job.status == "cancelled")
        .unwrap_or(false);
    change.status = if final_result.is_ok() {
        "success".to_string()
    } else if cancelled {
        "cancelled".to_string()
    } else if rollback_failed {
        "rollback_failed".to_string()
    } else if cutover_done {
        "rolled_back".to_string()
    } else {
        "failed".to_string()
    };
    change.phase = service.state.read().await.phase.clone();
    service.push_history(change).await;

    if cancelled {
        service
            .finish_job("cancelled", Some("任务已被用户取消".to_string()))
            .await;
        return Err(AppError::conflict("任务已取消"));
    }

    match &final_result {
        Ok(()) => {
            service.finish_job("success", None).await;
            service
                .logs
                .info("saas", format!("SaaS 一键配置完成，job {job_id}"));
            Ok(())
        }
        Err(err) => {
            service.finish_job("failed", Some(err.to_string())).await;
            Err(AppError::upstream(err.to_string()))
        }
    }
}

fn progress_for(step: &str) -> u8 {
    match step {
        "preflight" => 5,
        "snapshot" => 10,
        "tunnel_ingress" => 18,
        "fallback_record" => 26,
        "fallback_origin" => 34,
        "acceleration_record" => 42,
        "customer_validation_record" => 50,
        "custom_hostname" => 58,
        "validation_records" => 65,
        "wait_activation" => 75,
        "cutover" => 85,
        "verify" => 92,
        "finalize" => 98,
        _ => 0,
    }
}

fn step_title(id: &str) -> String {
    STEP_IDS
        .iter()
        .find(|(step_id, _)| *step_id == id)
        .map(|(_, title)| title.to_string())
        .unwrap_or_else(|| id.to_string())
}

fn is_root_path(path: &str) -> bool {
    matches!(path.trim(), "" | "/")
}

fn ingress_contains_host(config: &serde_json::Value, hostname: &str) -> bool {
    config
        .pointer("/config/ingress")
        .or_else(|| config.get("ingress"))
        .and_then(|value| value.as_array())
        .map(|rules| {
            rules.iter().any(|rule| {
                rule.get("hostname")
                    .and_then(|value| value.as_str())
                    .map(|host| host.eq_ignore_ascii_case(hostname))
                    .unwrap_or(false)
                    && rule
                        .get("path")
                        .and_then(|value| value.as_str())
                        .map(is_root_path)
                        .unwrap_or(true)
            })
        })
        .unwrap_or(false)
}

async fn ensure_tunnel_ingress(
    service: &SaasService,
    input: &SaasInput,
    change: &mut SaasChange,
) -> AppResult<String> {
    let account_id = service.account_id().await?;
    let token = service.config.cf_token().await?;
    let client = CfClient::new(token);
    let original = client
        .get_tunnel_configuration(&account_id, &input.tunnel_id)
        .await?;
    change.before.tunnel_ingress = Some(original.clone());
    let mut config = original
        .get("config")
        .cloned()
        .unwrap_or_else(|| original.clone());
    let ingress = config
        .get_mut("ingress")
        .and_then(|value| value.as_array_mut());
    let Some(ingress) = ingress else {
        return Err(AppError::upstream(
            "Tunnel 配置没有 ingress 数组，无法安全补全；请先在 Cloudflare 控制台添加路由",
        ));
    };
    let exists = ingress.iter().any(|rule| {
        rule.get("hostname")
            .and_then(|value| value.as_str())
            .map(|host| {
                host.eq_ignore_ascii_case(&input.public_hostname)
                    && rule
                        .get("path")
                        .and_then(|value| value.as_str())
                        .map(is_root_path)
                        .unwrap_or(true)
            })
            .unwrap_or(false)
    });
    if exists {
        return Ok(format!(
            "ingress 已存在 {}，保持不动",
            input.public_hostname
        ));
    }
    if !input.allow_ingress_write {
        return Err(AppError::bad_request(format!(
            "ingress 缺少 {}，且未开启自动补全",
            input.public_hostname
        )));
    }
    let new_rule = json!({
        "hostname": input.public_hostname,
        "service": input.ingress_service,
    });
    let catch_all_index = ingress.iter().position(|rule| {
        rule.get("hostname")
            .and_then(|value| value.as_str())
            .map(|value| value.trim().is_empty())
            .unwrap_or(true)
    });
    match catch_all_index {
        Some(index) => ingress.insert(index, new_rule),
        None => {
            ingress.push(new_rule);
            ingress.push(json!({ "service": "http_status:404" }));
        }
    }
    client
        .update_tunnel_configuration(&account_id, &input.tunnel_id, config.clone())
        .await
        .map_err(|err| {
            AppError::upstream(format!(
                "自动补全 ingress 失败：{err}。若隧道使用本地配置（config_src=local），需改为 Cloudflare 远程配置"
            ))
        })?;
    Ok(format!(
        "已新增 ingress {} → {}，保留 catch-all",
        input.public_hostname, input.ingress_service
    ))
}

async fn ensure_fallback_origin(service: &SaasService, input: &SaasInput) -> AppResult<String> {
    let client = service.client_for_zone(input, &input.saas_zone_id).await?;
    let existing = client.get_fallback_origin(&input.saas_zone_id).await?;
    let need_update = existing
        .as_ref()
        .map(|origin| !origin.origin.eq_ignore_ascii_case(&input.fallback_origin))
        .unwrap_or(true);
    if need_update {
        client
            .update_fallback_origin(&input.saas_zone_id, &input.fallback_origin)
            .await
            .map_err(|err| {
                AppError::upstream(format!(
                    "设置 Fallback Origin 失败：{err}。确认 {} 已 Proxied 指向 cfargotunnel.com 且状态生效",
                    input.fallback_origin
                ))
            })?;
    }
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let origin = client
            .get_fallback_origin(&input.saas_zone_id)
            .await?
            .ok_or_else(|| AppError::upstream("Fallback Origin 设置后读取不到"))?;
        if !origin.errors.is_empty() {
            return Err(AppError::upstream(format!(
                "Fallback Origin 部署失败：{}",
                origin.errors.join("；")
            )));
        }
        if origin.status == "active" {
            return Ok("active".to_string());
        }
        if origin.status == "deployment_timed_out" {
            return Err(AppError::upstream(
                "Fallback Origin 部署超时；确认回退源 CNAME 已在 Cloudflare 生效后重试",
            ));
        }
        if Instant::now() >= deadline {
            return Err(AppError::upstream(format!(
                "Fallback Origin 在 300 秒内未激活，当前状态 {}",
                origin.status
            )));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

pub(crate) async fn ensure_acceleration_record(
    service: &SaasService,
    input: &SaasInput,
    operator: &str,
) -> AppResult<String> {
    let token = service.token_for_zone(input, &input.saas_zone_id).await?;
    if input.acceleration_mode == "a" {
        let values = input.preferred_ips.clone();
        if values.is_empty() {
            return Err(AppError::bad_request("A 模式没有可用优选 IP"));
        }
        service
            .dns
            .ensure_records_with_token(
                Some(&token),
                &input.saas_zone_id,
                &input.acceleration_hostname,
                "A",
                &values,
                false,
                input.ttl,
                true,
                operator,
                "saas-preferred-ip",
            )
            .await?;
        Ok(format!(
            "{} → {} 个优选 IP（DNS only）",
            input.acceleration_hostname,
            values.len()
        ))
    } else {
        service
            .dns
            .ensure_records_with_token(
                Some(&token),
                &input.saas_zone_id,
                &input.acceleration_hostname,
                "CNAME",
                std::slice::from_ref(&input.preferred_target),
                false,
                input.ttl,
                false,
                operator,
                "saas-preferred-cname",
            )
            .await?;
        Ok(format!(
            "{} → {}（DNS only）",
            input.acceleration_hostname, input.preferred_target
        ))
    }
}

async fn ensure_custom_hostname(
    service: &SaasService,
    input: &SaasInput,
) -> AppResult<CfCustomHostname> {
    let client = service.client_for_zone(input, &input.saas_zone_id).await?;
    let existing = client
        .list_custom_hostnames(&input.saas_zone_id, Some(&input.public_hostname))
        .await?
        .into_iter()
        .find(|item| item.hostname.eq_ignore_ascii_case(&input.public_hostname));
    let ch = if let Some(ch) = existing {
        let same_method = ch
            .ssl
            .as_ref()
            .map(|ssl| ssl.method.eq_ignore_ascii_case(&input.ssl_method))
            .unwrap_or(false);
        if same_method {
            ch
        } else {
            client
                .patch_custom_hostname(&input.saas_zone_id, &ch.id, &input.ssl_method, None)
                .await?
        }
    } else {
        client
            .create_custom_hostname(&input.saas_zone_id, &input.public_hostname, &input.ssl_method, None)
            .await
            .map_err(|err| {
                AppError::upstream(format!(
                    "创建 Custom Hostname 失败：{err}。确认 SaaS Zone 已启用 Cloudflare for SaaS，且访问域名未与 SaaS Zone 同名"
                ))
            })?
    };
    // POST 响应可能不含 validation_records，统一再取一次详情。
    client
        .get_custom_hostname(&input.saas_zone_id, &ch.id)
        .await
}

async fn wait_activation(
    service: &SaasService,
    input: &SaasInput,
    job_id: &str,
    ch_id: &str,
) -> AppResult<CfCustomHostname> {
    let cfg = service.config.snapshot().await;
    let deadline = Instant::now() + Duration::from_secs(cfg.saas.activation_timeout_secs);
    let client = service.client_for_zone(input, &input.saas_zone_id).await?;
    let mut last_signature = String::new();
    let mut last_message = String::new();
    loop {
        service.check_cancel(job_id).await?;
        let ch = client
            .get_custom_hostname(&input.saas_zone_id, ch_id)
            .await?;
        let validation_signature = serde_json::to_string(
            &ch.ssl
                .as_ref()
                .map(|ssl| {
                    json!({
                        "validation_records": ssl.validation_records,
                        "dcv": ssl.dcv_delegation_records,
                        "ownership": ch.ownership_verification,
                    })
                })
                .unwrap_or(Value::Null),
        )
        .unwrap_or_default();
        if validation_signature != last_signature {
            let (written, skipped) = ensure_validation_records(service, input, &ch).await?;
            last_signature = validation_signature;
            last_message = format!("已写入 {written} 条验证记录，跳过 {skipped} 条");
            service
                .with_job(|job| {
                    if let Some(step) = job.step_mut("wait_activation") {
                        step.message = last_message.clone();
                    }
                })
                .await;
        }
        let ssl_status = ch
            .ssl
            .as_ref()
            .map(|ssl| ssl.status.as_str())
            .unwrap_or("unknown");
        let ssl_errors = ch
            .ssl
            .as_ref()
            .map(|ssl| {
                ssl.validation_errors
                    .iter()
                    .map(|error| error.message.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if ch.status == "active" && ssl_status == "active" {
            return Ok(ch);
        }
        if Instant::now() >= deadline {
            return Err(AppError::upstream(format!(
                "Custom Hostname 在 {} 秒内未激活：hostname={}，ssl={}，errors={}。{}",
                cfg.saas.activation_timeout_secs,
                ch.status,
                ssl_status,
                if ssl_errors.is_empty() {
                    "无".to_string()
                } else {
                    ssl_errors.join("；")
                },
                last_message
            )));
        }
        let remaining = deadline.saturating_duration_since(Instant::now()).as_secs();
        service
            .with_job(|job| {
                if let Some(step) = job.step_mut("wait_activation") {
                    step.message = format!(
                        "hostname={}，ssl={}，剩余 {} 秒；{}",
                        ch.status, ssl_status, remaining, last_message
                    );
                }
            })
            .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// 将 Custom Hostname 返回的 TXT / DCV Delegation 记录写入对应 Zone。
async fn ensure_validation_records(
    service: &SaasService,
    input: &SaasInput,
    ch: &CfCustomHostname,
) -> AppResult<(usize, usize)> {
    let cfg = service.config.snapshot().await;
    let mut targets: Vec<(String, String, String, String)> = Vec::new(); // zone, name, type, value
    if let Some(ownership) = &ch.ownership_verification {
        if ownership.record_type.eq_ignore_ascii_case("TXT")
            && !ownership.name.is_empty()
            && !ownership.value.is_empty()
        {
            targets.push((
                String::new(),
                ownership.name.clone(),
                "TXT".to_string(),
                ownership.value.clone(),
            ));
        }
    }
    if let Some(ssl) = &ch.ssl {
        for record in &ssl.validation_records {
            if !record.txt_name.is_empty() && !record.txt_value.is_empty() {
                targets.push((
                    String::new(),
                    record.txt_name.clone(),
                    "TXT".to_string(),
                    record.txt_value.clone(),
                ));
            }
        }
        for record in &ssl.dcv_delegation_records {
            let name = if !record.cname.is_empty() {
                record.cname.clone()
            } else {
                record.txt_name.clone()
            };
            let value = if !record.cname_target.is_empty() {
                record.cname_target.clone()
            } else {
                record.target.clone()
            };
            if !name.is_empty() && !value.is_empty() {
                targets.push((String::new(), name, "CNAME".to_string(), value));
            }
        }
    }
    let mut written = 0;
    let mut skipped = 0;
    for (_, name, record_type, value) in targets {
        let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
        let Some(zone) = zone_for_name(&cfg, &name) else {
            skipped += 1;
            let shown_value = if record_type == "TXT" {
                "***（验证值已脱敏）"
            } else {
                value.as_str()
            };
            service.logs.warn(
                "saas",
                format!("验证记录 {name} 不属于本地已同步 Zone，请手动到 DNS 服务商添加 {record_type} {shown_value}"),
            );
            continue;
        };
        let token = service.token_for_zone(input, &zone.id).await?;
        service
            .dns
            .ensure_records_with_token(
                Some(&token),
                &zone.id,
                &name,
                &record_type,
                std::slice::from_ref(&value),
                false,
                300,
                false,
                "saas",
                "saas-validation",
            )
            .await?;
        written += 1;
        let snapshots = service
            .dns
            .list_record_snapshots(Some(&token), &zone.id, &name)
            .await
            .unwrap_or_default();
        {
            let mut state = service.state.write().await;
            for snapshot in snapshots {
                if !state.resources.validation_record_ids.contains(&snapshot.id) {
                    state.resources.validation_record_ids.push(snapshot.id);
                }
            }
        }
    }
    let _ = service.persist_state().await;
    Ok((written, skipped))
}

fn zone_for_name<'a>(
    cfg: &'a crate::config::schema::AppConfig,
    name: &str,
) -> Option<&'a ZoneConfig> {
    cfg.cloudflare
        .zones
        .iter()
        .filter(|zone| name == zone.name || name.ends_with(&format!(".{}", zone.name)))
        .max_by_key(|zone| zone.name.len())
}

pub(crate) async fn snapshot_resources(
    service: &SaasService,
    input: &SaasInput,
) -> AppResult<SaasSnapshot> {
    let cfg = service.config.snapshot().await;
    let saas_client = service.client_for_zone(input, &input.saas_zone_id).await?;
    let customer_client = service
        .client_for_zone(input, &input.customer_zone_id)
        .await?;
    let fallback_records = saas_client
        .list_records(&input.saas_zone_id, None, Some(&input.fallback_origin))
        .await?;
    let customer_records = customer_client
        .list_records(&input.customer_zone_id, None, Some(&input.public_hostname))
        .await?;
    let acceleration_records = saas_client
        .list_records(
            &input.saas_zone_id,
            None,
            Some(&input.acceleration_hostname),
        )
        .await?;
    let ch = saas_client
        .list_custom_hostnames(&input.saas_zone_id, Some(&input.public_hostname))
        .await?
        .into_iter()
        .find(|item| item.hostname.eq_ignore_ascii_case(&input.public_hostname));
    let fallback_origin = saas_client.get_fallback_origin(&input.saas_zone_id).await?;
    let mut validation_records = Vec::new();
    if let Some(ch) = &ch {
        for (zone_id, name) in validation_names(&cfg, ch) {
            let client = service.client_for_zone(input, &zone_id).await?;
            let records = client.list_records(&zone_id, None, Some(&name)).await?;
            validation_records.extend(records.iter().map(RecordSnapshot::from));
        }
    }
    Ok(SaasSnapshot {
        fallback_records: fallback_records.iter().map(RecordSnapshot::from).collect(),
        customer_records: customer_records.iter().map(RecordSnapshot::from).collect(),
        acceleration_records: acceleration_records
            .iter()
            .map(RecordSnapshot::from)
            .collect(),
        validation_records,
        custom_hostname: ch.as_ref().map(|ch| CustomHostnameSnapshot {
            id: ch.id.clone(),
            hostname: ch.hostname.clone(),
            status: ch.status.clone(),
            ssl_status: ch
                .ssl
                .as_ref()
                .map(|ssl| ssl.status.clone())
                .unwrap_or_default(),
            method: ch
                .ssl
                .as_ref()
                .map(|ssl| ssl.method.clone())
                .unwrap_or_default(),
            expires_on: ch.ssl.as_ref().and_then(|ssl| ssl.expires_on),
        }),
        fallback_origin: fallback_origin.map(|origin| FallbackOriginSnapshot {
            origin: origin.origin,
            status: origin.status,
        }),
        tunnel_ingress: None,
    })
}

fn validation_names(
    cfg: &crate::config::schema::AppConfig,
    ch: &CfCustomHostname,
) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    if let Some(ownership) = &ch.ownership_verification {
        if !ownership.name.is_empty() {
            if let Some(zone) = zone_for_name(cfg, &ownership.name) {
                targets.push((zone.id.clone(), ownership.name.clone()));
            }
        }
    }
    if let Some(ssl) = &ch.ssl {
        for record in &ssl.validation_records {
            if !record.txt_name.is_empty() {
                if let Some(zone) = zone_for_name(cfg, &record.txt_name) {
                    targets.push((zone.id.clone(), record.txt_name.clone()));
                }
            }
        }
        for record in &ssl.dcv_delegation_records {
            let name = if !record.cname.is_empty() {
                record.cname.as_str()
            } else {
                record.txt_name.as_str()
            };
            if !name.is_empty() {
                if let Some(zone) = zone_for_name(cfg, name) {
                    targets.push((zone.id.clone(), name.to_string()));
                }
            }
        }
    }
    targets.sort();
    targets.dedup();
    targets
}

pub(crate) async fn restore_before(
    service: &SaasService,
    input: &SaasInput,
    before: &SaasSnapshot,
    delete_custom_hostname: bool,
    preserve_fallback_path: bool,
    restore_tunnel_ingress: bool,
    cleanup_validation: Option<&[RecordSnapshot]>,
) -> AppResult<()> {
    let saas_client = service.client_for_zone(input, &input.saas_zone_id).await?;
    let customer_token = service
        .token_for_zone(input, &input.customer_zone_id)
        .await?;
    let saas_token = service.token_for_zone(input, &input.saas_zone_id).await?;

    // 1. 访问域名优先恢复；自动回退时如果之前没有记录，则安全地指回回退源，
    //    显式完整回滚时则删除本次新增的访问域名记录。
    if before.customer_records.is_empty() {
        if delete_custom_hostname {
            service
                .dns
                .restore_records(
                    Some(&customer_token),
                    &input.customer_zone_id,
                    &input.public_hostname,
                    &[],
                )
                .await?;
        } else {
            service
                .dns
                .ensure_records_with_token(
                    Some(&customer_token),
                    &input.customer_zone_id,
                    &input.public_hostname,
                    "CNAME",
                    std::slice::from_ref(&input.fallback_origin),
                    false,
                    input.ttl,
                    false,
                    "system",
                    "saas-rollback",
                )
                .await?;
        }
    } else {
        service
            .dns
            .restore_records(
                Some(&customer_token),
                &input.customer_zone_id,
                &input.public_hostname,
                &before.customer_records,
            )
            .await?;
    }

    // 2. 加速入口 SDK 记录
    service
        .dns
        .restore_records(
            Some(&saas_token),
            &input.saas_zone_id,
            &input.acceleration_hostname,
            &before.acceleration_records,
        )
        .await?;

    // 3. 回退源记录。自动回退 / 不删 CH 的回滚必须保留回退源，否则访问域名
    //    指回回退源后没有 CNAME 可用。
    if preserve_fallback_path {
        service.logs.warn(
            "saas",
            format!(
                "保留回退源记录 {} → cfargotunnel（自动回退/不删除 Custom Hostname）",
                input.fallback_origin
            ),
        );
    } else {
        service
            .dns
            .restore_records(
                Some(&saas_token),
                &input.saas_zone_id,
                &input.fallback_origin,
                &before.fallback_records,
            )
            .await?;
    }

    // 4. 验证记录：完整回滚时把 before/after 涉及的所有名字恢复到 before；
    //    若 before 原本没有该名字，restore_records 会删除本次新增的 TXT/DCV 记录。
    if !preserve_fallback_path {
        let mut names: Vec<String> = before
            .validation_records
            .iter()
            .map(|record| record.name.clone())
            .collect();
        if let Some(extra) = cleanup_validation {
            names.extend(extra.iter().map(|record| record.name.clone()));
        }
        names.sort();
        names.dedup();
        for name in names {
            let zone = zone_for_name(&service.config.snapshot().await, &name).cloned();
            let Some(zone) = zone else {
                continue;
            };
            let records: Vec<RecordSnapshot> = before
                .validation_records
                .iter()
                .filter(|record| record.name == name)
                .cloned()
                .collect();
            let token = service.token_for_zone(input, &zone.id).await?;
            service
                .dns
                .restore_records(Some(&token), &zone.id, &name, &records)
                .await?;
        }
    }

    // 5. Fallback Origin。自动回退 / 保留 CH 时不动，避免把仍在使用的回退源摘掉。
    if preserve_fallback_path {
        service.logs.warn(
            "saas",
            "保留当前 Fallback Origin（自动回退/不删除 Custom Hostname）",
        );
    } else if let Some(origin) = &before.fallback_origin {
        if !origin.origin.is_empty() {
            saas_client
                .update_fallback_origin(&input.saas_zone_id, &origin.origin)
                .await
                .map_err(|err| {
                    AppError::upstream(format!(
                        "回滚 Fallback Origin 到 {} 失败：{err}",
                        origin.origin
                    ))
                })?;
        }
    } else {
        // 完整回滚：本次新建的 Fallback Origin 一并删除。
        let _ = saas_client
            .delete_fallback_origin(&input.saas_zone_id)
            .await;
    }

    // 6. 恢复 Custom Hostname 的验证方式；只有本次新建且显式要求时才删除。
    if let Some(before_ch) = &before.custom_hostname {
        if !before_ch.method.is_empty() {
            let _ = saas_client
                .patch_custom_hostname(&input.saas_zone_id, &before_ch.id, &before_ch.method, None)
                .await;
        }
    } else if delete_custom_hostname {
        if let Some(state) = service
            .state
            .read()
            .await
            .resources
            .custom_hostname_id
            .clone()
        {
            let _ = saas_client
                .delete_custom_hostname(&input.saas_zone_id, &state)
                .await;
        }
    }

    // 7. 恢复 Tunnel ingress 原文。显式勾选 restore_tunnel_ingress 时无条件恢复；
    //    自动回退时如果主机名原本就存在则恢复原文，否则保留本次新增的 ingress，
    //    避免访问域名指回回退源后没有 ingress 可用；首次配置完整回滚则移除新增项。
    if let Some(original) = &before.tunnel_ingress {
        let had_host = ingress_contains_host(original, &input.public_hostname);
        if restore_tunnel_ingress || had_host || (delete_custom_hostname && !preserve_fallback_path)
        {
            let account_id = service.account_id().await?;
            let token = service.config.cf_token().await?;
            let client = CfClient::new(token);
            let config = original
                .get("config")
                .cloned()
                .unwrap_or_else(|| original.clone());
            client
                .update_tunnel_configuration(&account_id, &input.tunnel_id, config)
                .await
                .map_err(|err| AppError::upstream(format!("回滚 Tunnel ingress 失败：{err}")))?;
        } else {
            service.logs.warn(
                "saas",
                format!(
                    "自动回退保留本次新增的 ingress {}，避免访问域名指回回退源后 404",
                    input.public_hostname
                ),
            );
        }
    } else if restore_tunnel_ingress {
        service.logs.warn(
            "saas",
            "没有保存到 Tunnel ingress 原始配置，无法恢复 ingress",
        );
    }

    // 8. 尽力验证已回到回退源
    let chain =
        crate::speedtest::resolver::resolve_cname_chain(&service.http, &input.public_hostname)
            .await;
    if !chain
        .iter()
        .any(|item| item.eq_ignore_ascii_case(&input.fallback_origin))
    {
        service.logs.warn(
            "saas",
            format!(
                "回退后 {} 的 CNAME 链尚未指向 {}（当前：{}），可能仍在 DNS 缓存中",
                input.public_hostname,
                input.fallback_origin,
                if chain.is_empty() {
                    "无 CNAME".to_string()
                } else {
                    chain.join(" → ")
                }
            ),
        );
    }
    Ok(())
}

fn short_suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..6].to_string()
}

/// 供刷新 / 回滚复用：构建当前阶段快照。
#[allow(dead_code)]
pub(crate) async fn snapshot_for_config(
    service: &SaasService,
) -> AppResult<(SaasInput, SaasSnapshot)> {
    let cfg = service.config.snapshot().await;
    if cfg.saas.public_hostname.trim().is_empty() {
        return Err(AppError::bad_request("SaaS 尚未配置"));
    }
    let input = SaasInput::from_config(&cfg.saas);
    let snapshot = snapshot_resources(service, &input).await?;
    Ok((input, snapshot))
}

/// 读取指定 ID 的记录，用于诊断。
#[allow(dead_code)]
pub(crate) async fn fetch_records(
    client: &CfClient,
    zone_id: &str,
    ids: &[String],
) -> Vec<CfRecord> {
    let mut records = Vec::new();
    for id in ids {
        if let Ok(record) = client.get_record(zone_id, id).await {
            records.push(record);
        }
    }
    records
}
