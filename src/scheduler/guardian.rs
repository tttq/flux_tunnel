//! 健康守护与故障自动切换。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use tokio::sync::Mutex;

use crate::cloudflare_dns::DnsService;
use crate::common::log::LogStore;
use crate::config::schema::AppConfig;
use crate::config::ConfigManager;
use crate::speedtest::ping::check_reachable;
use crate::speedtest::SpeedtestService;
use crate::tunnel::{health, TunnelManager};

use super::alert::AlertDispatcher;

#[derive(Default)]
struct GuardianState {
    failures: u32,
    next_retry_at: Option<chrono::DateTime<Utc>>,
    emergency_running: bool,
    saas_failures: u32,
}

pub struct Guardian {
    config: ConfigManager,
    speedtest: Arc<SpeedtestService>,
    dns: Arc<DnsService>,
    tunnel: Arc<TunnelManager>,
    logs: Arc<LogStore>,
    alerts: Arc<AlertDispatcher>,
    saas: Arc<crate::saas::SaasService>,
    state: Mutex<GuardianState>,
}

impl Guardian {
    pub fn new(
        config: ConfigManager,
        speedtest: Arc<SpeedtestService>,
        dns: Arc<DnsService>,
        tunnel: Arc<TunnelManager>,
        logs: Arc<LogStore>,
        alerts: Arc<AlertDispatcher>,
        saas: Arc<crate::saas::SaasService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            speedtest,
            dns,
            tunnel,
            logs,
            alerts,
            saas,
            state: Mutex::new(GuardianState::default()),
        })
    }

    pub async fn check(self: &Arc<Self>) {
        let cfg = self.config.snapshot().await;
        if !cfg.scheduler.guardian_enabled {
            return;
        }
        let timeout = Duration::from_millis(cfg.tunnel.health_timeout_ms.clamp(500, 10_000));
        let port = cfg.speedtest.probe_port;
        let mut total_failure = false;
        let mut checked_any = false;
        // 只有启用了自动 DNS、且已配置 Token 的域名才归健康守护轮换，
        // 避免对未托管的解析或无凭证环境反复触发失败与紧急测速。
        let dns_managed = cfg.dns.enabled
            && cfg.dns.auto_update
            && !cfg.cloudflare.api_token_enc.trim().is_empty();

        for domain in cfg
            .domains
            .iter()
            .filter(|d| d.enabled && d.auto_dns && dns_managed)
        {
            let source_id = domain
                .source_domain_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(&domain.id);
            let Some(run) = self.speedtest.latest(Some(source_id)).await else {
                continue;
            };
            if run.nodes.is_empty() {
                continue;
            }
            checked_any = true;
            let top = &run.nodes[0];
            let top_alive = match top.ip.parse() {
                Ok(ip) => check_reachable(ip, port, timeout, 1).await,
                Err(_) => false,
            };
            if top_alive {
                continue;
            }

            self.logs.warn(
                "system",
                format!(
                    "{} 当前最优节点 {} 不可达，开始轮换备选节点",
                    domain.domain, top.ip
                ),
            );
            let mut chosen: Option<usize> = None;
            for (index, node) in run.nodes.iter().enumerate().skip(1) {
                if let Ok(ip) = node.ip.parse() {
                    if check_reachable(ip, port, timeout, 1).await {
                        chosen = Some(index);
                        break;
                    }
                }
            }

            match chosen {
                Some(index) => {
                    let take = domain
                        .record_count
                        .unwrap_or(cfg.dns.record_count)
                        .clamp(1, 10)
                        .min(run.nodes.len() - index)
                        .max(1);
                    let ips: Vec<String> = run
                        .nodes
                        .iter()
                        .skip(index)
                        .take(take)
                        .map(|n| n.ip.clone())
                        .collect();
                    match self
                        .dns
                        .update_domain(&domain.id, ips.clone(), "guardian", "guardian", true)
                        .await
                    {
                        Ok(result) if result.skipped => {
                            self.logs.info(
                                "system",
                                format!(
                                    "{} 由 CNAME 托管，节点轮换跳过：{}",
                                    domain.domain, result.message
                                ),
                            );
                        }
                        Ok(result) if !result.ips.is_empty() => {
                            self.logs.info(
                                "system",
                                format!("{} 已切换到备选节点 {}", domain.domain, result.ips[0]),
                            );
                            self.alerts
                                .dispatch(
                                    "node_switch",
                                    format!(
                                        "{} 最优节点失效，已切换至 {}",
                                        domain.domain,
                                        result.ips.join(", ")
                                    ),
                                )
                                .await;
                        }
                        Ok(_) => {
                            self.logs.warn(
                                "system",
                                format!("{} 节点轮换未写入任何 IP，保持当前解析", domain.domain),
                            );
                        }
                        Err(err) => {
                            self.logs
                                .error("system", format!("{} 节点轮换失败：{err}", domain.domain));
                            total_failure = true;
                        }
                    }
                }
                None => {
                    self.logs
                        .error("system", format!("{} 全部备选节点均不可达", domain.domain));
                    total_failure = true;
                }
            }
        }

        if cfg.tunnel.enabled {
            let status = self.tunnel.status().await;
            if !status.running && status.desired_running {
                self.logs
                    .warn("system", "隧道进程异常退出，supervisor 正在自动重启");
                self.alerts
                    .dispatch(
                        "tunnel_down",
                        format!(
                            "隧道进程异常退出，正在自动重启{}",
                            status
                                .last_error
                                .as_deref()
                                .map(|err| format!("：{err}"))
                                .unwrap_or_default()
                        ),
                    )
                    .await;
            }
            if status.running && !status.edges.is_empty() {
                checked_any = true;
                let bad = health::check_edges(&status.edges, cfg.tunnel.health_timeout_ms).await;
                if !bad.is_empty() {
                    self.logs.warn(
                        "system",
                        format!("隧道边缘节点不可达：{}，尝试切换到备选节点", bad.join(", ")),
                    );
                    let all_nodes = self
                        .speedtest
                        .best_nodes(cfg.tunnel.edge_count.max(1) + bad.len())
                        .await;
                    let dead: HashSet<&str> = bad.iter().map(|s| s.as_str()).collect();
                    let candidates: Vec<_> = all_nodes
                        .into_iter()
                        .filter(|node| {
                            !dead
                                .iter()
                                .any(|edge| edge.starts_with(&format!("{}:", node.ip)))
                        })
                        .take(cfg.tunnel.edge_count.max(1))
                        .collect();
                    if candidates.is_empty() {
                        self.logs.error("system", "没有可用的隧道备选边缘节点");
                        total_failure = true;
                    } else {
                        match self
                            .tunnel
                            .optimize_with_nodes(&candidates, "健康守护切换")
                            .await
                        {
                            Ok(new_status) => {
                                self.logs.info(
                                    "system",
                                    format!(
                                        "隧道已切换边缘节点：{}",
                                        if new_status.edges.is_empty() {
                                            "自动选择".to_string()
                                        } else {
                                            new_status.edges.join(", ")
                                        }
                                    ),
                                );
                                self.alerts
                                    .dispatch(
                                        "node_switch",
                                        format!(
                                            "隧道边缘节点失效，已切换至 {}",
                                            new_status.edges.join(", ")
                                        ),
                                    )
                                    .await;
                            }
                            Err(err) => {
                                self.logs
                                    .error("system", format!("隧道健康切换失败：{err}"));
                                total_failure = true;
                            }
                        }
                    }
                }
            }
        }

        // SaaS 链路：只做轻量 DNS + 本地隧道检查，连续失败才回退，避免抖动。
        if cfg.saas.enabled {
            let health = self.saas.guardian_check().await;
            if health.ok {
                let mut state = self.state.lock().await;
                if state.saas_failures > 0 {
                    state.saas_failures = 0;
                    drop(state);
                    self.alerts
                        .dispatch("saas_recovered", "SaaS 链路已恢复")
                        .await;
                }
            } else {
                let failures = {
                    let mut state = self.state.lock().await;
                    state.saas_failures += 1;
                    state.saas_failures
                };
                self.logs.warn(
                    "saas",
                    format!(
                        "SaaS 健康检查失败（第 {failures} 次）：{}",
                        health.messages.join("；")
                    ),
                );
                if failures == 3 {
                    self.alerts
                        .dispatch(
                            "saas_verify_failed",
                            format!("SaaS 链路连续 3 次检查失败：{}", health.messages.join("；")),
                        )
                        .await;
                } else if failures >= 6 && cfg.saas.rollback_on_failure {
                    let path_ok = health.tunnel_ok;
                    if self.saas.is_busy() {
                        self.logs
                            .warn("saas", "SaaS 正在执行任务，暂不自动回退，等待任务结束");
                    } else if path_ok {
                        if let Err(err) = self.saas.auto_fallback(&health.messages.join("；")).await
                        {
                            self.logs.error("saas", format!("SaaS 自动回退失败：{err}"));
                        }
                        let mut state = self.state.lock().await;
                        state.saas_failures = 0;
                    } else {
                        self.logs.warn(
                            "saas",
                            "Tunnel 本身不健康，暂不执行 SaaS 自动回退，等待隧道恢复",
                        );
                    }
                }
            }
        }

        if checked_any && !total_failure {
            let mut state = self.state.lock().await;
            state.failures = 0;
            state.next_retry_at = None;
        }
        if total_failure {
            self.trigger_emergency(&cfg).await;
        }
    }

    async fn trigger_emergency(self: &Arc<Self>, cfg: &AppConfig) {
        let mut state = self.state.lock().await;
        if state.emergency_running {
            return;
        }
        let now = Utc::now();
        if let Some(next) = state.next_retry_at {
            if now < next {
                return;
            }
        }
        let backoff = &cfg.scheduler.emergency_backoff;
        let index = (state.failures as usize).min(backoff.len().saturating_sub(1));
        let minutes = backoff.get(index).copied().unwrap_or(60);
        state.failures = state.failures.saturating_add(1);
        state.next_retry_at = Some(now + ChronoDuration::minutes(minutes as i64));
        state.emergency_running = true;
        drop(state);

        self.logs.error(
            "system",
            format!(
                "节点健康检查发现全部备选失效，立即触发紧急定向测速（下次退避 {} 分钟）",
                minutes
            ),
        );

        let this = self.clone();
        tokio::spawn(async move {
            let cfg = this.config.snapshot().await;
            let domains: Vec<_> = cfg.domains.iter().filter(|d| d.enabled).cloned().collect();
            if domains.is_empty() {
                let mut state = this.state.lock().await;
                state.emergency_running = false;
                return;
            }
            if !this.speedtest.begin(domains.len()).await {
                let mut state = this.state.lock().await;
                state.emergency_running = false;
                return;
            }
            let runs = this
                .speedtest
                .run_targets(domains.clone(), "guardian-emergency")
                .await;
            this.speedtest.finish().await;

            let mut applied = 0usize;
            for run in &runs {
                if !domain_auto_dns(&cfg, &run.domain_id) {
                    continue;
                }
                let ips: Vec<String> = run
                    .nodes
                    .iter()
                    .take(cfg.dns.record_count.max(1))
                    .map(|n| n.ip.clone())
                    .collect();
                if ips.is_empty() {
                    continue;
                }
                match this
                    .dns
                    .update_domain(&run.domain_id, ips, "guardian", "guardian-emergency", true)
                    .await
                {
                    Ok(result) if result.skipped => this.logs.info(
                        "system",
                        format!(
                            "{} 由 CNAME 托管，紧急更新跳过：{}",
                            run.domain, result.message
                        ),
                    ),
                    Ok(_) => applied += 1,
                    Err(err) => this.logs.error(
                        "system",
                        format!("{} 紧急测速后更新失败：{err}", run.domain),
                    ),
                }
            }
            if !runs.is_empty() && cfg.tunnel.enabled && cfg.tunnel.auto_optimize {
                let nodes = this
                    .speedtest
                    .best_nodes(cfg.tunnel.edge_count.max(1))
                    .await;
                if !nodes.is_empty() {
                    let _ = this
                        .tunnel
                        .optimize_with_nodes(&nodes, "紧急测速优化")
                        .await;
                }
            }

            let mut state = this.state.lock().await;
            state.emergency_running = false;
            if !runs.is_empty() {
                state.failures = 0;
                state.next_retry_at = None;
            }
            drop(state);
            if !runs.is_empty() {
                this.alerts
                    .dispatch(
                        "node_switch",
                        format!("紧急测速完成，{} 个域名已更新解析", applied),
                    )
                    .await;
            } else {
                this.alerts
                    .dispatch("speedtest_error", "紧急定向测速失败，将按指数退避重试")
                    .await;
            }
        });
    }
}

fn domain_auto_dns(cfg: &AppConfig, domain_id: &str) -> bool {
    cfg.dns.enabled
        && cfg.dns.auto_update
        && cfg
            .domains
            .iter()
            .find(|d| d.id == domain_id)
            .map(|d| d.auto_dns)
            .unwrap_or(false)
}
