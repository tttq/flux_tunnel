//! TCP 延迟与丢包测速。

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PingResult {
    pub reachable: bool,
    pub avg_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    /// 丢包率，0.0 ~ 1.0
    pub loss_rate: f64,
    pub success: u32,
    pub total: u32,
}

/// 单次 TCP 握手探测，返回毫秒延迟。
pub async fn tcp_probe(ip: IpAddr, port: u16, timeout: Duration) -> Option<f64> {
    let addr = SocketAddr::new(ip, port);
    let start = Instant::now();
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => {
            drop(stream);
            Some(start.elapsed().as_secs_f64() * 1000.0)
        }
        _ => None,
    }
}

/// 连通性检测（带重试），用于健康守护和 DNS 二次校验。
pub async fn check_reachable(ip: IpAddr, port: u16, timeout: Duration, retries: u32) -> bool {
    for _ in 0..retries.max(1) {
        if tcp_probe(ip, port, timeout).await.is_some() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

/// 多次探测单个 IP，统计平均/最小/最大延迟与丢包率。
pub async fn ping_ip(ip: IpAddr, port: u16, count: u32, timeout: Duration) -> PingResult {
    let count = count.max(1);
    let mut latencies: Vec<f64> = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Some(ms) = tcp_probe(ip, port, timeout).await {
            latencies.push(ms);
        }
        if i + 1 < count {
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    }
    let success = latencies.len() as u32;
    let reachable = success > 0;
    let avg = if success > 0 {
        latencies.iter().sum::<f64>() / success as f64
    } else {
        0.0
    };
    let min = latencies.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = latencies.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    PingResult {
        reachable,
        avg_ms: round2(avg),
        min_ms: if reachable { round2(min) } else { 0.0 },
        max_ms: if reachable { round2(max) } else { 0.0 },
        loss_rate: round2(1.0 - success as f64 / count as f64),
        success,
        total: count,
    }
}

/// 并发测速 IP 池。
pub async fn ping_pool(
    ips: Vec<IpAddr>,
    port: u16,
    count: u32,
    timeout: Duration,
    threads: usize,
) -> Vec<(IpAddr, PingResult)> {
    let threads = threads.clamp(1, 128);
    stream::iter(ips.into_iter().map(|ip| async move {
        let result = ping_ip(ip, port, count, timeout).await;
        (ip, result)
    }))
    .buffer_unordered(threads)
    .collect()
    .await
}

pub fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
