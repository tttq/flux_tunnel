//! 按域名定向测速模块。
//!
//! 流程：域名解析 → TCP 延迟/丢包 → 节点元信息 → 下载测速 → 排序 → 历史归档。

pub mod download;
pub mod history;
pub mod ping;
pub mod rank;
pub mod resolver;
pub mod route;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::RwLock;

use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::common::utils::short_id;
use crate::config::schema::{AppConfig, DomainConfig};
use crate::config::ConfigManager;
use history::{NodeResult, RunSummary, SpeedtestRun};

#[derive(Debug, Clone, Serialize, Default)]
pub struct SpeedtestProgress {
    pub running: bool,
    pub stage: String,
    pub domain: String,
    pub done: usize,
    pub total: usize,
    pub message: String,
    pub started_at: Option<DateTime<Utc>>,
}

pub struct SpeedtestService {
    config: ConfigManager,
    logs: Arc<LogStore>,
    http: reqwest::Client,
    history_dir: PathBuf,
    running: AtomicBool,
    progress: RwLock<SpeedtestProgress>,
    latest: RwLock<HashMap<String, SpeedtestRun>>,
}

impl SpeedtestService {
    pub async fn new(config: ConfigManager, logs: Arc<LogStore>) -> Arc<Self> {
        let dir = history::history_dir(config.data_dir());
        let _ = tokio::fs::create_dir_all(&dir).await;
        let latest = history::load_latest_map(&dir).await;
        let http = reqwest::Client::builder()
            .user_agent("flux_tunnel/1.0")
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Arc::new(Self {
            config,
            logs,
            http,
            history_dir: dir,
            running: AtomicBool::new(false),
            progress: RwLock::new(SpeedtestProgress {
                stage: "idle".to_string(),
                ..Default::default()
            }),
            latest: RwLock::new(latest),
        })
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// 尝试获取执行权，避免定时任务与手动测速并发。
    pub async fn begin(&self, total: usize) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        let mut progress = self.progress.write().await;
        *progress = SpeedtestProgress {
            running: true,
            stage: "starting".to_string(),
            domain: String::new(),
            done: 0,
            total,
            message: "正在准备测速".to_string(),
            started_at: Some(Utc::now()),
        };
        true
    }

    pub async fn finish(&self) {
        self.running.store(false, Ordering::SeqCst);
        let mut progress = self.progress.write().await;
        progress.running = false;
        progress.stage = "idle".to_string();
        progress.domain.clear();
    }

    pub async fn status(&self) -> SpeedtestProgress {
        self.progress.read().await.clone()
    }

    async fn set_progress(
        &self,
        stage: &str,
        domain: &str,
        done: usize,
        total: usize,
        message: &str,
    ) {
        let mut progress = self.progress.write().await;
        progress.stage = stage.to_string();
        progress.domain = domain.to_string();
        progress.done = done;
        progress.total = total;
        progress.message = message.to_string();
    }

    /// 对指定域名执行一轮测速，返回成功产生的记录。调用前需先 `begin`。
    pub async fn run_targets(
        &self,
        domains: Vec<DomainConfig>,
        trigger: &str,
    ) -> Vec<SpeedtestRun> {
        let total = domains.len();
        let cfg = self.config.snapshot().await;
        let st = cfg.speedtest.clone();
        let mut runs = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for (index, domain) in domains.iter().enumerate() {
            if !domain.enabled {
                continue;
            }
            let started_at = Utc::now();
            let timer = Instant::now();
            self.set_progress(
                "resolving",
                &domain.domain,
                index,
                total,
                &format!("正在解析 {}", domain.domain),
            )
            .await;

            let ips =
                match resolver::resolve_domain(&self.http, &domain.domain, st.cf_ip_filter).await {
                    Ok(ips) => ips,
                    Err(err) => {
                        let msg = format!("{} 解析失败：{}", domain.domain, err);
                        self.logs.error("speedtest", &msg);
                        errors.push(msg);
                        continue;
                    }
                };

            self.set_progress(
                "ping",
                &domain.domain,
                index,
                total,
                &format!("正在探测 {} 个节点", ips.len()),
            )
            .await;
            let pinged = ping::ping_pool(
                ips.clone(),
                st.probe_port,
                st.ping_count,
                Duration::from_millis(st.timeout_ms),
                st.threads,
            )
            .await;

            let mut unreachable = 0usize;
            let mut nodes: Vec<NodeResult> = Vec::new();
            let mut metas: HashMap<std::net::IpAddr, download::NodeMeta> = HashMap::new();
            if st.meta_enabled {
                self.set_progress("meta", &domain.domain, index, total, "正在获取节点地区信息")
                    .await;
                let reachable_ips: Vec<std::net::IpAddr> = pinged
                    .iter()
                    .filter(|(_, result)| result.reachable)
                    .map(|(ip, _)| *ip)
                    .collect();
                metas = download::meta_pool(
                    reachable_ips,
                    domain.domain.clone(),
                    Duration::from_millis(st.timeout_ms.max(1500)),
                    st.threads.min(16),
                )
                .await;
            }

            for (ip, result) in &pinged {
                if !result.reachable {
                    unreachable += 1;
                    continue;
                }
                let meta = metas.get(ip);
                nodes.push(NodeResult {
                    rank: 0,
                    ip: ip.to_string(),
                    region: meta
                        .map(|m| m.colo.clone())
                        .unwrap_or_else(|| "UNKNOWN".to_string()),
                    location: meta
                        .map(|m| m.location.clone())
                        .unwrap_or_else(|| "未知".to_string()),
                    latency_avg: result.avg_ms,
                    latency_min: result.min_ms,
                    latency_max: result.max_ms,
                    loss_rate: result.loss_rate,
                    download_mbps: None,
                });
            }

            if nodes.is_empty() {
                let msg = format!(
                    "{} 没有可达节点（共探测 {} 个 IP）",
                    domain.domain,
                    pinged.len()
                );
                self.logs.error("speedtest", &msg);
                errors.push(msg);
                continue;
            }

            let mut filtered = 0usize;
            if !st.region_filter.is_empty() {
                let filters: Vec<String> = st
                    .region_filter
                    .iter()
                    .map(|s| s.trim().to_ascii_uppercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                let before = nodes.len();
                nodes.retain(|n| {
                    filters.iter().any(|f| {
                        n.region.eq_ignore_ascii_case(f)
                            || n.location.to_ascii_uppercase().contains(f)
                    })
                });
                filtered = before - nodes.len();
                if nodes.is_empty() {
                    let msg = format!("{} 的节点全部被地区过滤规则排除", domain.domain);
                    self.logs.warn("speedtest", &msg);
                    errors.push(msg);
                    continue;
                }
            }

            // 先按稳定性排序，仅对最有希望的候选节点做下载测速，控制总耗时。
            rank::sort_nodes(&mut nodes, false);
            let mut attempted_downloads = std::collections::HashSet::new();
            let mut global_download_fallback: Option<f64> = None;
            if st.download_enabled {
                let candidate_count = (st.top_n * 2).max(8).min(nodes.len());
                let candidates: Vec<std::net::IpAddr> = nodes[..candidate_count]
                    .iter()
                    .filter_map(|n| n.ip.parse().ok())
                    .collect();
                attempted_downloads.extend(candidates.iter().copied());
                self.set_progress(
                    "download",
                    &domain.domain,
                    index,
                    total,
                    &format!("正在对 {} 个候选节点下载测速", candidates.len()),
                )
                .await;
                let speeds = download::download_pool(
                    candidates,
                    &st.download_url,
                    st.download_duration_secs,
                    st.threads.min(4),
                )
                .await;
                if speeds.is_empty() {
                    // 官方 speed.cloudflare.com 不服务目标域名的边缘 IP（HTTP 1034），
                    // 此时退回一次全局参考下载，避免所有节点都显示下载失败。
                    if let Some(speed) = download::measure_download_global(
                        &st.download_url,
                        st.download_duration_secs,
                    )
                    .await
                    {
                        global_download_fallback = Some(speed);
                    }
                }
                for node in nodes.iter_mut() {
                    if let Ok(ip) = node.ip.parse::<std::net::IpAddr>() {
                        node.download_mbps = speeds.get(&ip).copied().or_else(|| {
                            if attempted_downloads.contains(&ip) {
                                global_download_fallback
                            } else {
                                None
                            }
                        });
                    }
                }
            }

            rank::sort_nodes(&mut nodes, st.download_enabled);
            let best = nodes.first().cloned();
            let avg_latency = nodes.iter().map(|n| n.latency_avg).sum::<f64>() / nodes.len() as f64;
            let speed_samples: Vec<f64> = nodes.iter().filter_map(|n| n.download_mbps).collect();
            let avg_speed = if speed_samples.is_empty() {
                0.0
            } else {
                speed_samples.iter().sum::<f64>() / speed_samples.len() as f64
            };
            let download_failed = if st.download_enabled {
                nodes
                    .iter()
                    .filter(|n| {
                        n.ip.parse::<std::net::IpAddr>()
                            .map(|ip| attempted_downloads.contains(&ip))
                            .unwrap_or(false)
                    })
                    .filter(|n| n.download_mbps.is_none())
                    .count()
            } else {
                0
            };

            let mut warnings = Vec::new();
            if unreachable > 0 {
                warnings.push(format!("{unreachable} 个节点不可达已排除"));
            }
            if filtered > 0 {
                warnings.push(format!("{filtered} 个节点被地区规则过滤"));
            }
            if download_failed > 0 {
                warnings.push(format!("{download_failed} 个节点下载测速失败"));
            }
            if let Some(speed) = global_download_fallback {
                warnings.push(format!(
                    "节点级下载不可用，已使用全局参考速度 {speed:.1} Mbps"
                ));
            }
            let warning = if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("；"))
            };

            let finished_at = Utc::now();
            let run = SpeedtestRun {
                id: format!("{}-{}", finished_at.format("%Y%m%dT%H%M%S"), short_id()),
                domain_id: domain.id.clone(),
                domain: domain.domain.clone(),
                group: domain.group.clone(),
                trigger: trigger.to_string(),
                started_at,
                finished_at,
                duration_ms: timer.elapsed().as_millis() as u64,
                node_count: nodes.len(),
                top_n: st.top_n,
                download_enabled: st.download_enabled,
                avg_latency_ms: (avg_latency * 100.0).round() / 100.0,
                avg_download_mbps: (avg_speed * 100.0).round() / 100.0,
                best: best.clone(),
                nodes,
                warning,
            };

            if let Err(err) = history::save_run(&self.history_dir, &run).await {
                self.logs
                    .error("speedtest", format!("测速历史保存失败：{err}"));
            }
            {
                let mut latest = self.latest.write().await;
                latest.insert(domain.id.clone(), run.clone());
            }
            if let Some(best) = &best {
                self.logs.info(
                    "speedtest",
                    format!(
                        "{} 测速完成：{} 个节点，最优 {}（{}，{:.0} ms）",
                        domain.domain, run.node_count, best.ip, best.location, best.latency_avg
                    ),
                );
            }
            runs.push(run);
            self.set_progress(
                "ranking",
                &domain.domain,
                index + 1,
                total,
                &format!("{} 测速完成", domain.domain),
            )
            .await;
        }

        // 回写域名的最近测速信息。
        if !runs.is_empty() {
            let updates: Vec<(String, DateTime<Utc>, Option<String>)> = runs
                .iter()
                .map(|r| {
                    (
                        r.domain_id.clone(),
                        r.finished_at,
                        r.best.as_ref().map(|b| b.ip.clone()),
                    )
                })
                .collect();
            let _ = self
                .config
                .mutate(|cfg| {
                    for (id, at, best_ip) in updates {
                        if let Some(domain) = cfg.domains.iter_mut().find(|d| d.id == id) {
                            domain.last_test_at = Some(at);
                            domain.last_best_ip = best_ip;
                        }
                    }
                })
                .await;
        }

        {
            let mut progress = self.progress.write().await;
            progress.done = total;
            progress.message = if errors.is_empty() {
                format!("已完成 {total} 个域名测速")
            } else {
                format!(
                    "测速结束，{} 个域名失败：{}",
                    errors.len(),
                    errors.join("；")
                )
            };
        }
        runs
    }

    pub async fn latest(&self, domain_id: Option<&str>) -> Option<SpeedtestRun> {
        let latest = self.latest.read().await;
        if let Some(id) = domain_id {
            latest.get(id).cloned()
        } else {
            latest.values().max_by_key(|r| r.finished_at).cloned()
        }
    }

    /// 删除域名时同步清理内存中的最新结果。
    pub async fn forget_domain(&self, domain_id: &str) {
        self.latest.write().await.remove(domain_id);
    }

    pub async fn latest_all(&self) -> Vec<SpeedtestRun> {
        let latest = self.latest.read().await;
        let mut runs: Vec<SpeedtestRun> = latest.values().cloned().collect();
        runs.sort_by(|a, b| b.finished_at.cmp(&a.finished_at));
        runs
    }

    /// 汇总所有域名最近结果中的最优节点，供隧道 --edge 与 DNS 更新使用。
    pub async fn best_nodes(&self, limit: usize) -> Vec<NodeResult> {
        let cfg = self.config.snapshot().await;
        let enabled: std::collections::HashSet<String> = cfg
            .domains
            .iter()
            .filter(|d| d.enabled)
            .map(|d| d.id.clone())
            .collect();
        let latest = self.latest.read().await;
        let mut all: Vec<NodeResult> = Vec::new();
        for run in latest.values() {
            if !enabled.contains(&run.domain_id) {
                continue;
            }
            all.extend(run.nodes.iter().take(limit.max(1) * 2).cloned());
        }
        all.sort_by(|a, b| {
            a.rank.cmp(&b.rank).then_with(|| {
                a.latency_avg
                    .partial_cmp(&b.latency_avg)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        let mut seen = std::collections::HashSet::new();
        all.into_iter()
            .filter(|n| seen.insert(n.ip.clone()))
            .take(limit.max(1))
            .collect()
    }

    pub async fn history(&self, filter: Option<&str>, limit: usize) -> Vec<RunSummary> {
        history::list_runs(&self.history_dir, filter, limit).await
    }

    pub async fn load_history(&self, id: &str) -> AppResult<SpeedtestRun> {
        history::load_run(&self.history_dir, id).await
    }

    pub async fn export_history_csv(&self, id: &str) -> AppResult<(String, String)> {
        let run = history::load_run(&self.history_dir, id).await?;
        let csv = history::export_csv(&run);
        let filename = format!("speedtest_{}_{}.csv", run.domain, run.id);
        Ok((filename, csv))
    }

    /// 判断某域名本轮是否可执行 DNS 更新：支持关联其它域名的测速源。
    pub async fn best_ips(&self, domain_id: &str) -> AppResult<(Vec<String>, usize)> {
        let cfg: AppConfig = self.config.snapshot().await;
        let domain = cfg
            .find_domain(domain_id)
            .ok_or_else(|| AppError::not_found("域名不存在"))?;
        let source_id = domain
            .source_domain_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(domain_id);
        if source_id != domain_id && cfg.find_domain(source_id).is_none() {
            return Err(AppError::bad_request("关联的测速源域名不存在"));
        }
        let run = self.latest(Some(source_id)).await.ok_or_else(|| {
            if source_id == domain_id {
                AppError::bad_request("该域名还没有测速结果，请先执行测速")
            } else {
                AppError::bad_request("关联的测速源还没有测速结果，请先执行测速")
            }
        })?;
        let limit = domain
            .record_count
            .unwrap_or(cfg.dns.record_count)
            .clamp(1, 10)
            .min(run.top_n.max(1));
        let ips: Vec<String> = run.nodes.iter().take(limit).map(|n| n.ip.clone()).collect();
        if ips.is_empty() {
            return Err(AppError::bad_request("最新测速结果没有可用节点"));
        }
        Ok((ips, run.nodes.len()))
    }
}
