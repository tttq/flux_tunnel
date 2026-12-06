//! 下载速度测速与节点地区信息获取。
//!
//! 地区信息通过节点 IP 访问目标域名的 `/cdn-cgi/trace` 获取 `colo`
//! 三字码。相比第三方 IP 库，这种方式无需外部依赖，且能反映当前线路
//! 实际落地到哪个 Cloudflare 机房。

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeMeta {
    pub colo: String,
    pub location: String,
}

fn client_for(host: &str, ip: IpAddr, timeout: Duration) -> Option<Client> {
    Client::builder()
        .resolve(host, SocketAddr::new(ip, 443))
        .connect_timeout(timeout)
        .timeout(timeout)
        .build()
        .ok()
}

/// 通过目标域名的 Cloudflare `/cdn-cgi/trace` 获取落地机房。
pub async fn fetch_meta(ip: IpAddr, host: &str, timeout: Duration) -> Option<NodeMeta> {
    let client = client_for(host, ip, timeout)?;
    let resp = client
        .get(format!("https://{host}/cdn-cgi/trace"))
        .timeout(timeout)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    let mut colo = String::new();
    let mut loc = String::new();
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("colo=") {
            colo = value.trim().to_uppercase();
        } else if let Some(value) = line.strip_prefix("loc=") {
            loc = value.trim().to_uppercase();
        }
    }
    if colo.is_empty() {
        return None;
    }
    Some(NodeMeta {
        location: location_name(&colo, &loc),
        colo,
    })
}

pub async fn meta_pool(
    ips: Vec<IpAddr>,
    host: String,
    timeout: Duration,
    threads: usize,
) -> HashMap<IpAddr, NodeMeta> {
    let threads = threads.clamp(1, 32);
    let results: Vec<(IpAddr, Option<NodeMeta>)> = stream::iter(ips.into_iter().map(|ip| {
        let host = host.clone();
        async move {
            let meta = fetch_meta(ip, &host, timeout).await;
            (ip, meta)
        }
    }))
    .buffer_unordered(threads)
    .collect()
    .await;

    results
        .into_iter()
        .filter_map(|(ip, meta)| meta.map(|m| (ip, m)))
        .collect()
}

fn location_name(colo: &str, country: &str) -> String {
    let cn = match colo {
        "HKG" => Some("香港"),
        "NRT" => Some("东京"),
        "KIX" => Some("大阪"),
        "ICN" => Some("首尔"),
        "SIN" => Some("新加坡"),
        "TPE" => Some("台北"),
        "BKK" => Some("曼谷"),
        "KUL" => Some("吉隆坡"),
        "MNL" => Some("马尼拉"),
        "CGK" => Some("雅加达"),
        "HAN" => Some("河内"),
        "SGN" => Some("胡志明市"),
        "DEL" => Some("新德里"),
        "BOM" => Some("孟买"),
        "SYD" => Some("悉尼"),
        "MEL" => Some("墨尔本"),
        "AKL" => Some("奥克兰"),
        "LAX" => Some("洛杉矶"),
        "SFO" => Some("旧金山"),
        "SJC" => Some("圣何塞"),
        "SEA" => Some("西雅图"),
        "PDX" => Some("波特兰"),
        "DEN" => Some("丹佛"),
        "DFW" => Some("达拉斯"),
        "ORD" => Some("芝加哥"),
        "MSP" => Some("明尼阿波利斯"),
        "ATL" => Some("亚特兰大"),
        "MIA" => Some("迈阿密"),
        "IAD" => Some("华盛顿"),
        "EWR" => Some("纽瓦克"),
        "BOS" => Some("波士顿"),
        "YYZ" => Some("多伦多"),
        "YVR" => Some("温哥华"),
        "LHR" => Some("伦敦"),
        "MAN" => Some("曼彻斯特"),
        "AMS" => Some("阿姆斯特丹"),
        "FRA" => Some("法兰克福"),
        "DUS" => Some("杜塞尔多夫"),
        "CDG" => Some("巴黎"),
        "MAD" => Some("马德里"),
        "BCN" => Some("巴塞罗那"),
        "MXP" => Some("米兰"),
        "FCO" => Some("罗马"),
        "WAW" => Some("华沙"),
        "PRG" => Some("布拉格"),
        "VIE" => Some("维也纳"),
        "ZRH" => Some("苏黎世"),
        "ARN" => Some("斯德哥尔摩"),
        "OSL" => Some("奥斯陆"),
        "HEL" => Some("赫尔辛基"),
        "CPH" => Some("哥本哈根"),
        "DUB" => Some("都柏林"),
        "BRU" => Some("布鲁塞尔"),
        "IST" => Some("伊斯坦布尔"),
        "DXB" => Some("迪拜"),
        "TLV" => Some("特拉维夫"),
        "JNB" => Some("约翰内斯堡"),
        "GRU" => Some("圣保罗"),
        "EZE" => Some("布宜诺斯艾利斯"),
        "MEX" => Some("墨西哥城"),
        "BOG" => Some("波哥大"),
        "SCL" => Some("圣地亚哥"),
        "LIM" => Some("利马"),
        _ => None,
    };
    if let Some(name) = cn {
        return format!("{name} · {colo}");
    }
    if !country.is_empty() {
        return format!("{country} · {colo}");
    }
    colo.to_string()
}

/// 单节点下载测速：限定时间内持续读取响应流并计算 Mbps。
pub async fn measure_download(ip: IpAddr, url: &str, duration_secs: u64) -> Option<f64> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_string();
    let client = Client::builder()
        .resolve(&host, SocketAddr::new(ip, 443))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(duration_secs + 8))
        .build()
        .ok()?;
    read_download_speed(&client, url, duration_secs).await
}

/// 全局参考下载测速：按系统 DNS 访问下载地址，不绑定候选边缘 IP。
/// Cloudflare 官方测速域名只在自己的 Anycast 地址上提供 `__down`，
/// 强行绑定目标域名的边缘 IP 会返回 1034，因此需要此回退路径。
pub async fn measure_download_global(url: &str, duration_secs: u64) -> Option<f64> {
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(duration_secs + 8))
        .build()
        .ok()?;
    read_download_speed(&client, url, duration_secs).await
}

async fn read_download_speed(client: &Client, url: &str, duration_secs: u64) -> Option<f64> {
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }

    let started = Instant::now();
    let deadline = started + Duration::from_secs(duration_secs.max(1));
    let mut stream = resp.bytes_stream();
    let mut bytes: u64 = 0;
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remain = deadline - now;
        match tokio::time::timeout(remain, stream.next()).await {
            Ok(Some(Ok(chunk))) => bytes += chunk.len() as u64,
            _ => break,
        }
    }
    if bytes == 0 {
        return None;
    }
    let elapsed = started
        .elapsed()
        .as_secs_f64()
        .min(duration_secs as f64)
        .max(0.2);
    let mbps = (bytes as f64 * 8.0) / elapsed / 1_000_000.0;
    Some((mbps * 100.0).round() / 100.0)
}

pub async fn download_pool(
    ips: Vec<IpAddr>,
    url: &str,
    duration_secs: u64,
    threads: usize,
) -> HashMap<IpAddr, f64> {
    let threads = threads.clamp(1, 16);
    let url = url.to_string();
    let results: Vec<(IpAddr, Option<f64>)> = stream::iter(ips.into_iter().map(|ip| {
        let url = url.clone();
        async move {
            let speed = measure_download(ip, &url, duration_secs).await;
            (ip, speed)
        }
    }))
    .buffer_unordered(threads)
    .collect()
    .await;
    results
        .into_iter()
        .filter_map(|(ip, speed)| speed.map(|s| (ip, s)))
        .collect()
}
