//! IP 白名单与真实客户端 IP 解析。

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::common::utils::{ip_in_nets, is_private_or_loopback, parse_cidrs};
use crate::web::AppState;

#[derive(Debug, Clone)]
pub struct RequestMeta {
    pub client_ip: IpAddr,
    pub secure: bool,
}

/// 未配置白名单时默认仅允许回环/局域网；命中可信反代网段时读取 X-Forwarded-For。
pub async fn whitelist_middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let cfg = state.config.snapshot().await;
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    let trusted = parse_cidrs(&cfg.server.trust_proxy);
    let mut client_ip = peer
        .map(|addr| addr.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let mut secure = false;

    if let Some(peer_addr) = peer {
        if ip_in_nets(normalize_mapped(peer_addr.ip()), &trusted) {
            if let Some(value) = req
                .headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
            {
                if let Some(first) = value.split(',').next() {
                    if let Ok(ip) = first.trim().parse::<IpAddr>() {
                        client_ip = normalize_mapped(ip);
                    }
                }
            }
            if let Some(proto) = req
                .headers()
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
            {
                secure = proto.eq_ignore_ascii_case("https");
            }
        }
    }
    client_ip = normalize_mapped(client_ip);

    let whitelist = parse_cidrs(&cfg.server.whitelist);
    let allowed = if whitelist.is_empty() {
        is_private_or_loopback(client_ip)
    } else {
        client_ip.is_loopback() || ip_in_nets(client_ip, &whitelist)
    };
    if !allowed {
        state.logs.warn(
            "system",
            format!("拒绝来自 {client_ip} 的访问：IP 不在白名单内"),
        );
        return (StatusCode::FORBIDDEN, "访问被拒绝：当前 IP 不在白名单内").into_response();
    }

    req.extensions_mut()
        .insert(RequestMeta { client_ip, secure });
    next.run(req).await
}

fn normalize_mapped(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        other => other,
    }
}
