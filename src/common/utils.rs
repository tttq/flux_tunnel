//! 通用工具函数。

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, Utc};
use ipnet::IpNet;
use rand::distributions::Alphanumeric;
use rand::Rng;

use crate::common::error::{AppError, AppResult};

/// 原子写入文件：先写同目录临时文件并落盘，再重命名覆盖目标文件。
pub async fn atomic_write(path: &Path, contents: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("json")
    ));
    {
        use tokio::io::AsyncWriteExt;
        let mut file = tokio::fs::File::create(&tmp).await?;
        file.write_all(contents).await?;
        file.flush().await?;
        file.sync_all().await?;
    }
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}

pub fn random_password(len: usize) -> String {
    // 去掉易混淆字符，保证可抄写；同时保证至少包含一个字母和一个数字，
    // 避免随机结果无法通过 validate_password 而导致首次启动失败。
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    loop {
        let password: String = (0..len)
            .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
            .collect();
        let has_letter = password.chars().any(|c| c.is_ascii_alphabetic());
        let has_digit = password.chars().any(|c| c.is_ascii_digit());
        if has_letter && has_digit {
            return password;
        }
    }
}

pub fn random_token(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

pub fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

/// 脱敏展示，例如 `abcd****wxyz`。
pub fn mask_secret(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 8 {
        return "********".to_string();
    }
    format!(
        "{}****{}",
        chars[..4].iter().collect::<String>(),
        chars[chars.len() - 4..].iter().collect::<String>()
    )
}

pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn escape_csv(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub fn local_time_string(dt: DateTime<Utc>) -> String {
    dt.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// 未配置白名单时，默认允许回环与局域网地址。
pub fn is_private_or_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_v4(v4),
        IpAddr::V6(v6) => is_private_v6(v6),
    }
}

fn is_private_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])) // CGNAT 100.64/10
}

fn is_private_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local()
}

pub fn parse_cidrs(items: &[String]) -> Vec<IpNet> {
    items
        .iter()
        .filter_map(|s| s.trim().parse::<IpNet>().ok())
        .collect()
}

pub fn ip_in_nets(ip: IpAddr, nets: &[IpNet]) -> bool {
    nets.iter().any(|net| net.contains(&ip))
}

/// 在 PATH 中查找可执行文件（兼容 Windows 的 PATHEXT）。
pub fn find_binary_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_string())
            .split(';')
            .map(|s| s.to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// cron 表达式归一化：兼容 5 段（分 时 日 月 周），统一成 6 段。
pub fn normalize_cron(expr: &str) -> AppResult<String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    match parts.len() {
        5 => Ok(format!("0 {}", parts.join(" "))),
        6 => Ok(parts.join(" ")),
        _ => Err(AppError::bad_request(
            "cron 表达式需为 5 段或 6 段格式，例如 0 30 */6 * * *",
        )),
    }
}

pub fn normalize_domain(input: &str) -> AppResult<String> {
    let domain = input
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let valid = !domain.is_empty()
        && domain.len() <= 253
        && domain.contains('.')
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !domain.starts_with('-')
        && !domain.ends_with('-');
    if !valid {
        return Err(AppError::bad_request(format!("域名格式不正确：{input}")));
    }
    Ok(domain)
}

/// 计算两个 IP 集合的差异数量。
pub fn ip_diff_count(before: &[String], after: &[String]) -> usize {
    let before: std::collections::HashSet<&String> = before.iter().collect();
    let after_set: std::collections::HashSet<&String> = after.iter().collect();
    before.symmetric_difference(&after_set).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_password_always_has_letter_and_digit() {
        for _ in 0..200 {
            let password = random_password(16);
            assert_eq!(password.chars().count(), 16);
            assert!(password.chars().any(|c| c.is_ascii_alphabetic()));
            assert!(password.chars().any(|c| c.is_ascii_digit()));
        }
    }
}
