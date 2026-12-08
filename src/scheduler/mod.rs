//! 调度与健康守护模块。

pub mod alert;
pub mod cron;
pub mod guardian;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::config::schema::DomainConfig;
use crate::speedtest::history::SpeedtestRun;
use crate::web::AppState;

use cron::CronJob;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScheduleSnapshot {
    pub enabled: bool,
    pub guardian_enabled: bool,
    pub speedtest_next: Option<DateTime<Utc>>,
    pub dns_next: Option<DateTime<Utc>>,
    pub tunnel_next: Option<DateTime<Utc>>,
    pub saas_next: Option<DateTime<Utc>>,
}

pub async fn scheduler_loop(state: Arc<AppState>) {
    let cfg = state.config.snapshot().await;
    let mut speed_job = match CronJob::new(&cfg.speedtest.cron) {
        Ok(job) => job,
        Err(err) => {
            state
                .logs
                .error("system", format!("测速 cron 配置无效，使用默认值：{err}"));
            CronJob::new("0 30 */6 * * *").expect("default cron must be valid")
        }
    };
    let mut dns_job = match CronJob::new(&cfg.dns.cron) {
        Ok(job) => job,
        Err(err) => {
            state
                .logs
                .error("system", format!("DNS cron 配置无效，使用默认值：{err}"));
            CronJob::new("0 40 */6 * * *").expect("default cron must be valid")
        }
    };
    let mut tunnel_job = match CronJob::new(&cfg.tunnel.cron) {
        Ok(job) => job,
        Err(err) => {
            state.logs.error(
                "system",
                format!("隧道优化 cron 配置无效，使用默认值：{err}"),
            );
            CronJob::new("0 50 */6 * * *").expect("default cron must be valid")
        }
    };
    let mut saas_job = match CronJob::new(&cfg.saas.refresh_cron) {
        Ok(job) => job,
        Err(err) => {
            state.logs.error(
                "system",
                format!("SaaS 刷新 cron 配置无效，使用默认值：{err}"),
            );
            CronJob::new("0 55 */6 * * *").expect("default cron must be valid")
        }
    };

    let mut ticker = tokio::time::interval(Duration::from_secs(15));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        ticker.tick().await;
        let cfg = state.config.snapshot().await;
        if let Err(err) = speed_job.reload_if_changed(&cfg.speedtest.cron) {
            state
                .logs
                .warn("system", format!("测速 cron 更新失败：{err}"));
        }
        if let Err(err) = dns_job.reload_if_changed(&cfg.dns.cron) {
            state
                .logs
                .warn("system", format!("DNS cron 更新失败：{err}"));
        }
        if let Err(err) = tunnel_job.reload_if_changed(&cfg.tunnel.cron) {
            state
                .logs
                .warn("system", format!("隧道优化 cron 更新失败：{err}"));
        }
        if let Err(err) = saas_job.reload_if_changed(&cfg.saas.refresh_cron) {
            state
                .logs
                .warn("system", format!("SaaS 刷新 cron 更新失败：{err}"));
        }
        if let Ok(mut snapshot) = state.schedule.lock() {
            snapshot.enabled = cfg.scheduler.enabled;
            snapshot.guardian_enabled = cfg.scheduler.guardian_enabled;
            snapshot.speedtest_next = Some(speed_job.next_at());
            snapshot.dns_next = Some(dns_job.next_at());
            snapshot.tunnel_next = Some(tunnel_job.next_at());
            snapshot.saas_next = Some(saas_job.next_at());
        }
        if !cfg.scheduler.enabled {
            continue;
        }
        let now = Utc::now();
        if speed_job.due(now) && cfg.speedtest.enabled {
            let state = state.clone();
            tokio::spawn(async move {
                run_cycle_all(state, "schedule").await;
            });
        }
        if dns_job.due(now) && cfg.dns.enabled {
            let state = state.clone();
            tokio::spawn(async move {
                apply_latest_all(state, "schedule").await;
            });
        }
        if tunnel_job.due(now) {
            let state = state.clone();
            let cfg = cfg.clone();
            tokio::spawn(async move {
                optimize_tunnel(&state, &cfg, "schedule").await;
            });
        }
        if saas_job.due(now) && cfg.saas.enabled && cfg.saas.auto_refresh {
            let state = state.clone();
            tokio::spawn(async move {
                match state.saas.refresh("schedule").await {
                    Ok(result) => state
                        .logs
                        .info("saas", format!("SaaS 定时优选刷新完成：{}", result.message)),
                    Err(err) => state
                        .logs
                        .warn("system", format!("SaaS 定时优选刷新失败：{err}")),
                }
            });
        }
    }
}

pub async fn run_cycle_all(state: Arc<AppState>, trigger: &str) {
    let cfg = state.config.snapshot().await;
    let domains: Vec<DomainConfig> = cfg.domains.iter().filter(|d| d.enabled).cloned().collect();
    if domains.is_empty() {
        state.logs.warn("system", "没有启用的域名，跳过本轮测速");
        return;
    }
    run_cycle(state, domains, trigger).await;
}

/// 完整一轮：测速 → 自动写 DNS → 隧道节点优化。
pub async fn run_cycle(
    state: Arc<AppState>,
    domains: Vec<DomainConfig>,
    trigger: &str,
) -> Vec<SpeedtestRun> {
    if domains.is_empty() {
        return Vec::new();
    }
    if !state.speedtest.begin(domains.len()).await {
        state
            .logs
            .warn("speedtest", "已有测速任务正在执行，本次触发已忽略");
        return Vec::new();
    }
    let names = domains
        .iter()
        .map(|d| d.domain.clone())
        .collect::<Vec<_>>()
        .join(", ");
    state
        .logs
        .info("speedtest", format!("开始测速（{trigger}）：{names}"));
    let runs = state.speedtest.run_targets(domains, trigger).await;
    state.speedtest.finish().await;
    // 手动触发时立即应用结果；定时触发由独立的 DNS / 隧道 Cron 解耦应用，
    // 便于分别配置测速、DNS 生效与隧道优化频率。
    if trigger == "manual" || trigger.starts_with("guardian") {
        apply_runs(&state, &runs, trigger).await;
    } else {
        state.logs.info(
            "speedtest",
            "定时测速完成，等待 DNS / 隧道定时任务应用最新结果",
        );
    }
    runs
}

/// 使用已有测速结果执行 DNS 更新与隧道优化，不重新测速。
pub async fn apply_latest_all(state: Arc<AppState>, trigger: &str) {
    if state.speedtest.is_running() {
        state
            .logs
            .info("system", "测速进行中，本次 DNS 定时更新顺延到下一周期");
        return;
    }
    let cfg = state.config.snapshot().await;
    let mut applied = 0usize;
    if cfg.dns.enabled && cfg.dns.auto_update {
        for domain in cfg.domains.iter().filter(|d| d.enabled && d.auto_dns) {
            let ips = match state.speedtest.best_ips(&domain.id).await {
                Ok((ips, _)) => ips,
                Err(err) => {
                    state.logs.warn(
                        "dns",
                        format!("{} 无可用测速结果，跳过：{err}", domain.domain),
                    );
                    continue;
                }
            };
            match state
                .dns
                .update_domain(&domain.id, ips, "scheduler", trigger, false)
                .await
            {
                Ok(result) if result.skipped => {
                    state.logs.info(
                        "dns",
                        format!("{} 跳过定时解析更新：{}", domain.domain, result.message),
                    );
                }
                Ok(_) => applied += 1,
                Err(err) => {
                    state
                        .logs
                        .error("dns", format!("{} 定时更新解析失败：{err}", domain.domain));
                    state
                        .alerts
                        .dispatch(
                            "update_failed",
                            format!("{} 定时更新解析失败：{}", domain.domain, err),
                        )
                        .await;
                }
            }
        }
    }
    state.logs.info(
        "system",
        format!("定时 DNS 应用完成（{trigger}）：{applied} 个域名更新解析"),
    );
}

/// 将测速结果应用到 DNS 与隧道。
pub async fn apply_runs(state: &Arc<AppState>, runs: &[SpeedtestRun], trigger: &str) {
    if runs.is_empty() {
        return;
    }
    let cfg = state.config.snapshot().await;
    let mut dns_ok = 0usize;
    let mut dns_attempted = 0usize;
    if cfg.dns.enabled && cfg.dns.auto_update {
        let tested: HashSet<&str> = runs.iter().map(|run| run.domain_id.as_str()).collect();
        for domain in cfg.domains.iter().filter(|d| d.enabled && d.auto_dns) {
            let source = domain
                .source_domain_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(&domain.id);
            if !tested.contains(source) {
                continue;
            }
            dns_attempted += 1;
            let ips = match state.speedtest.best_ips(&domain.id).await {
                Ok((ips, _)) => ips,
                Err(err) => {
                    state.logs.warn(
                        "dns",
                        format!("{} 无可用测速结果，跳过：{err}", domain.domain),
                    );
                    continue;
                }
            };
            let operator = if trigger.starts_with("guardian") {
                "guardian"
            } else if trigger == "manual" {
                "admin"
            } else {
                "scheduler"
            };
            match state
                .dns
                .update_domain(&domain.id, ips, operator, trigger, false)
                .await
            {
                Ok(result) if result.skipped => {
                    state.logs.info(
                        "dns",
                        format!("{} 跳过自动解析更新：{}", domain.domain, result.message),
                    );
                }
                Ok(_) => dns_ok += 1,
                Err(err) => {
                    state
                        .logs
                        .error("dns", format!("{} 自动更新解析失败：{err}", domain.domain));
                    state
                        .alerts
                        .dispatch(
                            "update_failed",
                            format!("{} 自动更新解析失败：{}", domain.domain, err),
                        )
                        .await;
                }
            }
        }
    }
    optimize_tunnel(state, &cfg, trigger).await;
    state.logs.info(
        "speedtest",
        format!("测速结果应用完成：{dns_ok}/{dns_attempted} 个域名更新解析"),
    );
}

async fn optimize_tunnel(
    state: &Arc<AppState>,
    cfg: &crate::config::schema::AppConfig,
    trigger: &str,
) {
    if !cfg.tunnel.enabled || !cfg.tunnel.auto_optimize {
        return;
    }
    let status = state.tunnel.status().await;
    if !status.running && !status.desired_running {
        return;
    }
    let nodes = state
        .speedtest
        .best_nodes(cfg.tunnel.edge_count.max(1))
        .await;
    if nodes.is_empty() {
        return;
    }
    // 当前 cloudflared 已不接受 --edge，隧道边缘由官方自动调度。这里只记录
    // 测速优选结果（DNS 模块已按平均延迟升序写入 A 记录），不再重启隧道，
    // 避免每次定时任务都造成一次无意义的连接中断。
    state.logs.info(
        "tunnel",
        format!(
            "测速优选已记录（{trigger}）：{}；Cloudflare 边缘由 cloudflared 自动选择，不重启隧道",
            nodes
                .iter()
                .map(|node| node.ip.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    );
}
