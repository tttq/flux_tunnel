//! 域名路由跳点测试：调用系统路由追踪工具并解析每一跳。

use std::collections::HashMap;
use std::net::IpAddr;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use serde::Serialize;
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::common::error::{AppError, AppResult};
use crate::common::utils::normalize_domain;

#[derive(Debug, Clone, Serialize)]
pub struct RouteHop {
    pub ttl: usize,
    pub ip: Option<String>,
    pub latency_ms: Option<u64>,
    /// 国家/地区名称，例如「中国」「美国」。
    pub country: Option<String>,
    /// 省/州名称。
    pub region: Option<String>,
    /// 城市名称。
    pub city: Option<String>,
    /// 可直接展示的地理位置描述；私网显示「局域网」。
    pub location: Option<String>,
    pub raw: String,
}

#[derive(Debug, Clone)]
struct GeoInfo {
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
}

static GEO_CACHE: OnceLock<Mutex<HashMap<String, Option<GeoInfo>>>> = OnceLock::new();

#[derive(Debug, Clone, Serialize)]
pub struct RouteTrace {
    pub domain: String,
    pub target_ips: Vec<String>,
    pub tool: String,
    pub hops: Vec<RouteHop>,
    pub raw: String,
    pub reached: bool,
    pub ok: bool,
    pub elapsed_ms: u64,
    pub message: String,
}

pub async fn trace_domain(domain: &str) -> AppResult<RouteTrace> {
    let domain = normalize_domain(domain)?;
    if domain.is_empty() {
        return Err(AppError::bad_request("域名不能为空"));
    }
    let started = Instant::now();
    let target_ips: Vec<String> = tokio::net::lookup_host((domain.as_str(), 443))
        .await
        .map(|items| {
            items
                .map(|addr| addr.ip().to_string())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default();

    let (tool, raw, mut hops, reached) = match run_traceroute(&domain, &target_ips).await {
        Ok(result) => result,
        Err(_) => run_ping_ttl(&domain, &target_ips)
            .await
            .map_err(|err| AppError::upstream(format!("路由跳点测试失败：{err}")))?,
    };
    enrich_hop_locations(&mut hops).await;
    let ok = !hops.is_empty() && hops.iter().any(|hop| hop.ip.is_some());
    let message = if reached {
        format!(
            "已到达目标，共 {} 跳，目标 {}",
            hops.len(),
            target_ips.join(" / ")
        )
    } else if ok {
        format!("追踪到 {} 跳；目标可能限制 ICMP/TTL 探测", hops.len())
    } else {
        "没有获取到有效跳点；当前网络可能屏蔽 ICMP 或系统缺少 tracert/traceroute".to_string()
    };
    Ok(RouteTrace {
        domain,
        target_ips,
        tool,
        hops,
        raw: truncate(&raw, 16_000),
        reached,
        ok,
        elapsed_ms: started.elapsed().as_millis() as u64,
        message,
    })
}

async fn run_traceroute(
    domain: &str,
    target_ips: &[String],
) -> Result<(String, String, Vec<RouteHop>, bool), String> {
    let (program, args, label): (&str, Vec<&str>, &str) = if cfg!(windows) {
        (
            "tracert",
            vec!["-d", "-h", "14", "-w", "700", domain],
            "tracert",
        )
    } else {
        (
            "traceroute",
            vec!["-n", "-m", "14", "-w", "1", "-q", "1", domain],
            "traceroute",
        )
    };
    let output = tokio::time::timeout(
        Duration::from_secs(40),
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| "traceroute 执行超时".to_string())?
    .map_err(|err| format!("无法执行 {program}：{err}"))?;
    let raw = decode_output(&output.stdout);
    let hops = parse_trace_output(&raw);
    let reached = raw.contains("跟踪完成")
        || raw.contains("Trace complete")
        || hops
            .iter()
            .filter_map(|hop| hop.ip.as_deref())
            .next_back()
            .is_some_and(|ip| target_ips.iter().any(|target| target == ip));
    if hops.is_empty() {
        // 某些系统把错误写到 stderr，一并返回便于定位。
        let stderr = decode_output(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "traceroute 没有返回有效跳点".to_string()
        } else {
            stderr
        });
    }
    Ok((label.to_string(), raw, hops, reached))
}

async fn run_ping_ttl(
    domain: &str,
    target_ips: &[String],
) -> Result<(String, String, Vec<RouteHop>, bool), String> {
    let max_hops = 14usize;
    let mut hops = Vec::new();
    let mut raw = String::new();
    for ttl in 1..=max_hops {
        let mut command = Command::new("ping");
        if cfg!(windows) {
            command.args(["-n", "1", "-i", &ttl.to_string(), "-w", "700", domain]);
        } else if cfg!(target_os = "macos") {
            command.args(["-c", "1", "-W", "1000", "-m", &ttl.to_string(), domain]);
        } else {
            command.args(["-c", "1", "-W", "1", "-t", &ttl.to_string(), domain]);
        }
        let output = tokio::time::timeout(Duration::from_secs(3), command.output())
            .await
            .map_err(|_| "ping TTL 探测超时".to_string())?
            .map_err(|err| format!("无法执行 ping：{err}"))?;
        let text = format!(
            "{}{}",
            decode_output(&output.stdout),
            decode_output(&output.stderr)
        );
        raw.push_str(&text);
        let ip = find_ipv4(&text);
        let line = text
            .lines()
            .find(|line| line.contains('.'))
            .unwrap_or("")
            .trim();
        hops.push(RouteHop {
            ttl,
            ip: ip.clone(),
            latency_ms: find_latency_ms(&text),
            country: None,
            region: None,
            city: None,
            location: None,
            raw: truncate(line, 500),
        });
        let reached = ip
            .as_deref()
            .is_some_and(|value| target_ips.iter().any(|target| target == value));
        if reached {
            return Ok(("ping-ttl".to_string(), raw, hops, true));
        }
    }
    Ok(("ping-ttl".to_string(), raw, hops, false))
}

/// Windows 的 tracert/ping 通常输出 GBK（CP936），而 Unix 输出 UTF-8。
/// 先按 UTF-8 解码，失败时回退到 GBK，避免中文“请求超时”等提示乱码。
fn decode_output(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    encoding_rs::GBK.decode(bytes).0.into_owned()
}

fn parse_trace_output(raw: &str) -> Vec<RouteHop> {
    let mut hops = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(split_at) = trimmed.find(char::is_whitespace) else {
            continue;
        };
        let (ttl, rest) = trimmed.split_at(split_at);
        let Ok(ttl) = ttl.trim_end_matches('.').parse::<usize>() else {
            continue;
        };
        if !(1..=64).contains(&ttl) {
            continue;
        }
        let ip = find_ipv4(rest);
        hops.push(RouteHop {
            ttl,
            ip,
            latency_ms: find_latency_ms(rest),
            country: None,
            region: None,
            city: None,
            location: None,
            raw: truncate(trimmed, 500),
        });
    }
    hops
}

fn find_ipv4(text: &str) -> Option<String> {
    for token in text.split(|ch: char| !(ch.is_ascii_digit() || ch == '.')) {
        let token = token.trim_matches('.');
        if token.is_empty() || token.matches('.').count() != 3 {
            continue;
        }
        if token.parse::<std::net::Ipv4Addr>().is_ok() {
            return Some(token.to_string());
        }
    }
    None
}

fn find_latency_ms(text: &str) -> Option<u64> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut values = Vec::new();
    for pair in tokens.windows(2) {
        if !pair[1].eq_ignore_ascii_case("ms") {
            continue;
        }
        let value = pair[0].trim_matches(|ch: char| !ch.is_ascii_digit());
        if let Ok(ms) = value.parse::<u64>() {
            if ms <= 60_000 {
                values.push(ms);
            }
        }
    }
    values.into_iter().min()
}

/// 并发查询公网跳点的国家/城市信息；私网地址直接标记为局域网。
async fn enrich_hop_locations(hops: &mut [RouteHop]) {
    let jobs: Vec<(usize, String)> = hops
        .iter()
        .enumerate()
        .filter_map(|(index, hop)| {
            let ip = hop.ip.clone()?;
            if is_private_ip(&ip) {
                Some((index, format!("local:{ip}")))
            } else {
                Some((index, ip))
            }
        })
        .collect();
    if jobs.is_empty() {
        return;
    }
    let results = stream::iter(jobs)
        .map(|(index, token)| async move {
            if let Some(ip) = token.strip_prefix("local:") {
                return (
                    index,
                    Some(GeoInfo {
                        country: None,
                        region: None,
                        city: None,
                    }),
                    ip.to_string(),
                );
            }
            let info = lookup_ip_location(&token).await;
            (index, info, token)
        })
        .buffer_unordered(4)
        .collect::<Vec<_>>()
        .await;
    for (index, info, ip) in results {
        let Some(hop) = hops.get_mut(index) else {
            continue;
        };
        if ip.starts_with("local:") || is_private_ip(&ip) {
            hop.location = Some("局域网".to_string());
            continue;
        }
        if let Some(info) = info {
            let mut parts = Vec::new();
            if let Some(country) = info.country.as_deref().filter(|value| !value.is_empty()) {
                parts.push(country.to_string());
            }
            if let Some(region) = info.region.as_deref().filter(|value| !value.is_empty()) {
                if !parts.iter().any(|part| part == region) {
                    parts.push(region.to_string());
                }
            }
            if let Some(city) = info.city.as_deref().filter(|value| !value.is_empty()) {
                if !parts.iter().any(|part| part == city) {
                    parts.push(city.to_string());
                }
            }
            hop.country = info.country;
            hop.region = info.region;
            hop.city = info.city;
            hop.location = if parts.is_empty() {
                Some("未知".to_string())
            } else {
                Some(parts.join(" · "))
            };
        } else {
            hop.location = Some("未知".to_string());
        }
    }
}

async fn lookup_ip_location(ip: &str) -> Option<GeoInfo> {
    let cache = GEO_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(cached) = cache.lock().await.get(ip).cloned() {
        return cached;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .user_agent("flux_tunnel/route-trace")
        .build()
        .ok()?;
    let response = client
        .get(format!("https://ipwho.is/{ip}"))
        .query(&[("lang", "zh-CN")])
        .send()
        .await
        .ok()?;
    let value = response.json::<serde_json::Value>().await.ok()?;
    let info = if value.get("success").and_then(serde_json::Value::as_bool) == Some(true) {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        Some(GeoInfo {
            country: text("country"),
            region: text("region"),
            city: text("city"),
        })
    } else {
        None
    };
    cache.lock().await.insert(ip.to_string(), info.clone());
    info
}

fn is_private_ip(value: &str) -> bool {
    let Ok(ip) = value.parse::<IpAddr>() else {
        return false;
    };
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_unspecified()
                || ip.octets()[0] == 0
                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
                || (ip.octets()[0] == 198 && (18..20).contains(&ip.octets()[1]))
                || ip.is_documentation()
        }
        IpAddr::V6(ip) => {
            let octets = ip.octets();
            ip.is_loopback()
                || ip.is_unspecified()
                || (octets[0] & 0xfe) == 0xfc
                || (octets[0] == 0xfe && (octets[1] & 0xc0) == 0x80)
        }
    }
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        value.to_string()
    } else {
        value.chars().take(limit).collect::<String>() + "…"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_and_unix_trace_lines() {
        let raw = "  1     1 ms     1 ms     1 ms  192.168.1.1\n  2     *        *        *     请求超时。\n  3     6 ms     5 ms     5 ms  104.16.0.1\n";
        let hops = parse_trace_output(raw);
        assert_eq!(hops.len(), 3);
        assert_eq!(hops[0].ip.as_deref(), Some("192.168.1.1"));
        assert_eq!(hops[0].latency_ms, Some(1));
        assert_eq!(hops[1].ip, None);
        assert_eq!(hops[2].ip.as_deref(), Some("104.16.0.1"));
    }

    #[test]
    fn uses_minimum_rtt_when_trace_line_has_multiple_probes() {
        assert_eq!(
            find_latency_ms("  3    18 ms    12 ms    15 ms  104.16.0.1"),
            Some(12)
        );
        assert_eq!(
            find_latency_ms("  4     *        *        *     请求超时。"),
            None
        );
    }

    #[test]
    fn finds_ipv4_without_matching_version_numbers() {
        assert_eq!(
            find_ipv4("  2  * * * 10.0.0.1"),
            Some("10.0.0.1".to_string())
        );
        assert_eq!(find_ipv4("Trace complete."), None);
    }

    #[test]
    fn decodes_windows_gbk_trace_output() {
        let (bytes, _, _) = encoding_rs::GBK.encode("请求超时。");
        assert_eq!(decode_output(&bytes), "请求超时。");
        assert_eq!(
            decode_output("Trace complete.".as_bytes()),
            "Trace complete."
        );
    }
}
