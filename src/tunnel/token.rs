//! Cloudflare Tunnel Token 解析。
//!
//! Tunnel Token 是 cloudflared 连接器凭证，形如 `eyJhIjoi...` 的 base64url
//! 编码 JSON，包含账号 ID（`a`）、隧道 ID（`t`）和密钥（`s`）。它和
//! Cloudflare API Token 是两种完全不同的凭证：前者用于建立隧道连接，后者
//! 用于调用 Cloudflare API 读取隧道名称、配置和账号下的资源。

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::common::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelTokenClaims {
    /// Cloudflare Account ID。
    pub a: String,
    /// Tunnel UUID。
    pub t: String,
    /// Connector secret；只在需要判断 Token 是否完整时使用，绝不回显。
    #[serde(default)]
    pub s: String,
}

/// 解析 Tunnel Token，兼容无 padding 与带 padding 的 base64url。
pub fn parse_tunnel_token(token: &str) -> AppResult<TunnelTokenClaims> {
    let token = token.trim();
    if token.is_empty() {
        return Err(AppError::bad_request("隧道 Token 为空"));
    }
    // 标准 Tunnel Token 是单段 base64url；若用户误贴 JWT，也取第一段尝试。
    let payload = token.split('.').next().unwrap_or(token);
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| URL_SAFE.decode(payload))
        .map_err(|_| {
            AppError::bad_request(
                "隧道 Token 格式不正确：应为 Cloudflare 控制台生成的 eyJ... 连接器 Token，而不是 API Token",
            )
        })?;
    let claims: TunnelTokenClaims = serde_json::from_slice(&bytes).map_err(|_| {
        AppError::bad_request(
            "隧道 Token 内容无法识别：请确认复制的是 Cloudflare Tunnel 的安装/连接 Token",
        )
    })?;
    if claims.a.trim().is_empty() || claims.t.trim().is_empty() {
        return Err(AppError::bad_request(
            "隧道 Token 缺少账号 ID 或隧道 ID，请重新从 Cloudflare 控制台复制",
        ));
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_tunnel_token() {
        let raw = br#"{"a":"account-id","t":"tunnel-id","s":"secret"}"#;
        let token = URL_SAFE_NO_PAD.encode(raw);
        let claims = parse_tunnel_token(&token).unwrap();
        assert_eq!(claims.a, "account-id");
        assert_eq!(claims.t, "tunnel-id");
    }

    #[test]
    fn rejects_api_token() {
        let error = parse_tunnel_token("plain-api-token").unwrap_err();
        assert!(error.to_string().contains("格式不正确"));
    }
}
