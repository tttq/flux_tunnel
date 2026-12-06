//! 隧道启动参数生成。
//!
//! cloudflared 的参数分为「tunnel 父命令参数」和「run 子命令参数」。`--protocol`、
//! `--loglevel`、`--metrics` 必须放在 `run` 之前，否则 cloudflared 会直接报
//! `flag provided but not defined` 并退出。旧版本中的 `--edge` / `--connections`
//! 已在当前 cloudflared 中移除，不能继续注入，否则同样会导致隧道无法启动；
//! 边缘节点由 cloudflared 自动选择。

use crate::config::schema::TunnelConfig;
use crate::speedtest::history::NodeResult;

/// 将测速节点转换为 `IP:PORT` 形式，供界面展示或旧版兼容使用。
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
pub fn build_args(cfg: &TunnelConfig, _edges: &[String]) -> Vec<String> {
    // 父命令参数必须位于 run 之前。
    let mut args: Vec<String> = vec!["tunnel".to_string(), "--no-autoupdate".to_string()];

    let protocol = protocol_name(&cfg.protocol);
    if protocol != "auto" {
        args.push("--protocol".to_string());
        args.push(protocol.to_string());
    }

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

    for extra in &cfg.custom_args {
        let value = extra.trim();
        if value.is_empty() || is_managed_or_unsupported_arg(value) {
            continue;
        }
        args.push(value.to_string());
    }

    // 子命令必须最后出现，且只能有一个。
    args.push("run".to_string());
    args
}

/// 过滤会破坏托管参数或当前 cloudflared 已不再支持的参数。
fn is_managed_or_unsupported_arg(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    if lower.contains("token") {
        return true;
    }
    let flag = lower.split('=').next().unwrap_or("").trim();
    matches!(
        flag,
        "run" | "tunnel" | "--protocol" | "--edge" | "--connections" | "--token"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> TunnelConfig {
        TunnelConfig {
            protocol: "http2".to_string(),
            connections: 8,
            metrics_port: 47222,
            loglevel: "info".to_string(),
            ..TunnelConfig::default()
        }
    }

    #[test]
    fn parent_flags_come_before_run() {
        let args = build_args(&config(), &[]);
        let run = args.iter().position(|arg| arg == "run").expect("run");
        assert_eq!(run, args.len() - 1);
        assert!(args.iter().any(|arg| arg == "--protocol"));
        assert!(args.iter().any(|arg| arg == "--loglevel"));
        assert!(args.iter().any(|arg| arg == "--metrics"));
        assert!(!args.iter().any(|arg| arg == "--edge"));
        assert!(!args.iter().any(|arg| arg == "--connections"));
    }

    #[test]
    fn maps_http3_to_quic() {
        let mut cfg = config();
        cfg.protocol = "http3".to_string();
        let args = build_args(&cfg, &[]);
        let protocol = args.iter().position(|arg| arg == "--protocol").unwrap();
        assert_eq!(args[protocol + 1], "quic");
    }

    #[test]
    fn auto_protocol_omits_flag() {
        let mut cfg = config();
        cfg.protocol = "auto".to_string();
        let args = build_args(&cfg, &[]);
        assert!(!args.iter().any(|arg| arg == "--protocol"));
    }

    #[test]
    fn filters_dangerous_custom_args() {
        let mut cfg = config();
        cfg.custom_args = vec![
            "--retries=5".to_string(),
            "--protocol=quic".to_string(),
            "--edge=1.1.1.1:7844".to_string(),
            "--token=secret".to_string(),
        ];
        let args = build_args(&cfg, &[]);
        assert!(args.iter().any(|arg| arg == "--retries=5"));
        assert!(!args.iter().any(|arg| arg.starts_with("--edge")));
        assert!(!args.iter().any(|arg| arg.starts_with("--token")));
        assert_eq!(args.iter().filter(|arg| *arg == "--protocol").count(), 1);
    }
}
