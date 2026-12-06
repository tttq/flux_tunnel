//! 隧道启动参数生成。

use crate::config::schema::TunnelConfig;
use crate::speedtest::history::NodeResult;

/// 将最优节点转换为 `IP:PORT` 形式的 --edge 参数。
pub fn edge_list(cfg: &TunnelConfig, nodes: &[NodeResult]) -> Vec<String> {
    let mut edges = Vec::new();
    for node in nodes {
        let ip = node.ip.trim();
        if ip.is_empty() {
            continue;
        }
        let edge = if ip.contains(':') && !ip.starts_with('[') {
            format!("[{ip}]:{}", cfg.edge_port)
        } else {
            format!("{ip}:{}", cfg.edge_port)
        };
        if !edges.contains(&edge) {
            edges.push(edge);
        }
        if edges.len() >= cfg.edge_count.clamp(1, 4) {
            break;
        }
    }
    edges
}

fn protocol_name(protocol: &str) -> &str {
    match protocol {
        "quic" => "quic",
        // cloudflared 的 HTTP/3 传输即 QUIC。
        "http3" => "quic",
        "auto" => "auto",
        _ => "http2",
    }
}

/// 生成 cloudflared 参数。Token 通过环境变量 `TUNNEL_TOKEN` 注入，不出现在进程列表中。
pub fn build_args(cfg: &TunnelConfig, edges: &[String]) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "tunnel".to_string(),
        "--no-autoupdate".to_string(),
        "run".to_string(),
    ];
    let protocol = protocol_name(&cfg.protocol);
    if protocol != "auto" {
        args.push("--protocol".to_string());
        args.push(protocol.to_string());
    }
    args.push("--connections".to_string());
    args.push(cfg.connections.clamp(1, 16).to_string());
    let level = match cfg.loglevel.as_str() {
        "debug" | "warn" | "error" | "fatal" => cfg.loglevel.clone(),
        _ => "info".to_string(),
    };
    args.push("--loglevel".to_string());
    args.push(level);
    if cfg.metrics_port > 0 {
        args.push("--metrics".to_string());
        args.push(format!("127.0.0.1:{}", cfg.metrics_port));
    }
    for edge in edges {
        args.push("--edge".to_string());
        args.push(edge.clone());
    }
    for extra in &cfg.custom_args {
        let value = extra.trim();
        if value.is_empty() || value.to_ascii_lowercase().contains("token") {
            continue;
        }
        args.push(value.to_string());
    }
    args
}
