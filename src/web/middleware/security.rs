//! 基础安全响应头。
//!
//! 飞牛 fnOS 桌面使用 iframe 加载应用。应用与 fnOS 桌面通常同主机、不同端口，
//! 因此默认允许同主机的 HTTP/HTTPS 任意端口作为 frame-ancestor；如需反向代理
//! 或自定义域名，可通过 `CFT_FRAME_ANCESTORS` 覆盖（空格分隔的 CSP source list）。

use std::env;

use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

const CSP_TEMPLATE: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors {frame_ancestors}; base-uri 'self'; form-action 'self'";
const CSP_FALLBACK: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'self'; base-uri 'self'; form-action 'self'";

fn sanitize_frame_ancestors(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 4096
        || value
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ';' | '\r' | '\n'))
    {
        return None;
    }
    Some(value.to_string())
}

fn host_without_port(host: &str) -> Option<&str> {
    let host = host.trim();
    if host.is_empty() {
        return None;
    }

    if host.starts_with('[') {
        let end = host.find(']')?;
        let candidate = &host[..=end];
        let rest = &host[end + 1..];
        if rest.is_empty() || rest.starts_with(':') {
            return Some(candidate);
        }
        return None;
    }

    match host.rsplit_once(':') {
        Some((name, port)) if !name.is_empty() && port.chars().all(|ch| ch.is_ascii_digit()) => {
            Some(name)
        }
        Some(_) => None,
        None => Some(host),
    }
}

fn is_valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '[' | ']' | ':'))
}

fn default_frame_ancestors(host: Option<&str>) -> String {
    match host.filter(|host| is_valid_host(host)) {
        // fnOS 默认 HTTP/HTTPS 端口为 5666/5667，但用户可以在设置中修改端口。
        // 端口通配可以覆盖这些自定义端口，同时仍把嵌入者限制在访问本应用的主机上。
        Some(host) => format!("'self' http://{host}:* https://{host}:*"),
        None => "'self'".to_string(),
    }
}

fn frame_ancestors_for_request(req: &Request) -> String {
    if let Ok(value) = env::var("CFT_FRAME_ANCESTORS") {
        if let Some(value) = sanitize_frame_ancestors(&value) {
            return value;
        }
    }

    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(host_without_port);
    default_frame_ancestors(host)
}

pub async fn security_headers(req: Request, next: Next) -> Response {
    let frame_ancestors = frame_ancestors_for_request(&req);
    let mut response = next.run(req).await;
    let headers = response.headers_mut();

    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // 不再设置 X-Frame-Options：fnOS 桌面 iframe 与 8710 端口属于跨源，
    // SAMEORIGIN/DENY 都会阻止加载。改用可精确表达来源的 CSP frame-ancestors。
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );

    let csp = CSP_TEMPLATE.replace("{frame_ancestors}", &frame_ancestors);
    let csp =
        HeaderValue::from_str(&csp).unwrap_or_else(|_| HeaderValue::from_static(CSP_FALLBACK));
    headers.insert(header::CONTENT_SECURITY_POLICY, csp);

    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ipv4_and_hostname_ports() {
        assert_eq!(host_without_port("192.168.1.5:8710"), Some("192.168.1.5"));
        assert_eq!(
            host_without_port("nas.example.com:5666"),
            Some("nas.example.com")
        );
        assert_eq!(
            host_without_port("NAS.EXAMPLE.COM"),
            Some("NAS.EXAMPLE.COM")
        );
    }

    #[test]
    fn keeps_ipv6_brackets() {
        assert_eq!(host_without_port("[fd00::1]:8710"), Some("[fd00::1]"));
        assert_eq!(host_without_port("[fd00::1]"), Some("[fd00::1]"));
        assert_eq!(host_without_port("[fd00::1]extra"), None);
    }

    #[test]
    fn rejects_malformed_hosts() {
        assert_eq!(host_without_port("nas.example.com:not-a-port"), None);
        assert_eq!(host_without_port(""), None);
        assert!(!is_valid_host("evil.example.com;frame-src *"));
        assert!(!is_valid_host(""));
    }

    #[test]
    fn default_frame_ancestors_allows_same_host_any_port() {
        let value = default_frame_ancestors(Some("192.168.1.5"));
        assert_eq!(value, "'self' http://192.168.1.5:* https://192.168.1.5:*");
        assert!(HeaderValue::from_str(&value).is_ok());
        assert_eq!(default_frame_ancestors(None), "'self'");
    }

    #[test]
    fn sanitizes_env_override() {
        assert_eq!(
            sanitize_frame_ancestors("https://nas.example.com:5667"),
            Some("https://nas.example.com:5667".to_string())
        );
        assert_eq!(sanitize_frame_ancestors("'self'; script-src *"), None);
        assert_eq!(sanitize_frame_ancestors("  "), None);
    }
}
