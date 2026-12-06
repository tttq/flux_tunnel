//! 隧道健康检测：边缘节点连通性与 metrics 指标采集。

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use crate::speedtest::ping::tcp_probe;

pub fn parse_edge(edge: &str, default_port: u16) -> Option<SocketAddr> {
    let edge = edge.trim();
    if let Some(rest) = edge.strip_prefix('[') {
        let (ip, port) = rest.split_once("]:")?;
        let ip: IpAddr = ip.parse().ok()?;
        let port: u16 = port.parse().ok()?;
        return Some(SocketAddr::new(ip, port));
    }
    if let Some((ip, port)) = edge.rsplit_once(':') {
        if let (Ok(ip), Ok(port)) = (ip.parse::<IpAddr>(), port.parse::<u16>()) {
            return Some(SocketAddr::new(ip, port));
        }
    }
    edge.parse::<IpAddr>()
        .ok()
        .map(|ip| SocketAddr::new(ip, default_port))
}

/// 返回不可达的边缘节点列表。
pub async fn check_edges(edges: &[String], timeout_ms: u64) -> Vec<String> {
    let mut bad = Vec::new();
    for edge in edges {
        match parse_edge(edge, 7844) {
            Some(addr) => {
                if tcp_probe(addr.ip(), addr.port(), Duration::from_millis(timeout_ms))
                    .await
                    .is_none()
                {
                    bad.push(edge.clone());
                }
            }
            None => bad.push(edge.clone()),
        }
    }
    bad
}

/// 从 cloudflared Prometheus 文本指标中累计请求数。
pub fn parse_metrics_total(text: &str) -> Option<u64> {
    let mut total: Option<u64> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with("cloudflared_tunnel_total_requests") {
            if let Some(value) = line.split_whitespace().last() {
                if let Ok(number) = value.parse::<f64>() {
                    let count = number.max(0.0) as u64;
                    total = Some(total.unwrap_or(0) + count);
                }
            }
        }
    }
    total
}

pub async fn fetch_metrics_total(port: u16) -> Option<u64> {
    if port == 0 {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1200))
        .build()
        .ok()?;
    let text = client
        .get(format!("http://127.0.0.1:{port}/metrics"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    parse_metrics_total(&text)
}
