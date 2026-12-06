//! cloudflared 二进制定位、下载与版本检查。
//!
//! 优先级：`CFT_CLOUDFLARED_PATH` > 数据目录中已更新的二进制 > 安装包内置
//! 二进制 > 系统 PATH。安装包会带上与平台匹配的 cloudflared，首次启动无需
//! 联网下载；用户主动更新后，新版本写入数据目录并覆盖内置版本。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde::Serialize;
use tokio::io::AsyncWriteExt;

use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::common::utils::find_binary_in_path;
use crate::config::ConfigManager;

const LATEST_CACHE_TTL: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug, Clone, Serialize)]
pub struct BinaryInfo {
    pub path: Option<String>,
    pub version: Option<String>,
    /// bundled / managed / system / custom / missing
    pub source: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub check_error: Option<String>,
}

fn platform_asset() -> AppResult<String> {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        return Err(AppError::internal("当前操作系统不受支持"));
    };
    let arch = if cfg!(target_arch = "x86_64") {
        "amd64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86") {
        "386"
    } else if cfg!(target_arch = "arm") {
        "arm"
    } else {
        return Err(AppError::internal("当前 CPU 架构不受支持"));
    };
    let mut asset = format!("cloudflared-{os}-{arch}");
    if cfg!(windows) {
        asset.push_str(".exe");
    }
    Ok(asset)
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    }
}

pub fn local_path(data_dir: &Path) -> PathBuf {
    data_dir.join("bin").join(binary_name())
}

/// 安装包内置的 cloudflared，与主程序放在同一目录。
pub fn bundled_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for candidate in [
        dir.join(binary_name()),
        dir.join("bin").join(binary_name()),
        dir.join("resources").join(binary_name()),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn env_path() -> Option<PathBuf> {
    let value = std::env::var("CFT_CLOUDFLARED_PATH").ok()?;
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_file().then_some(path)
}

/// 返回当前可用的二进制及来源。
pub fn resolve_existing(config: &ConfigManager) -> Option<(PathBuf, &'static str)> {
    if let Some(path) = env_path() {
        return Some((path, "custom"));
    }
    let managed = local_path(&config.data_dir());
    if managed.is_file() {
        return Some((managed, "managed"));
    }
    if let Some(path) = bundled_path() {
        return Some((path, "bundled"));
    }
    find_binary_in_path("cloudflared").map(|path| (path, "system"))
}

pub fn source_for_path(config: &ConfigManager, path: &Path) -> &'static str {
    if env_path().as_deref() == Some(path) {
        "custom"
    } else if local_path(&config.data_dir()) == path {
        "managed"
    } else if bundled_path().as_deref() == Some(path) {
        "bundled"
    } else {
        "system"
    }
}

fn download_url(asset: &str, version: &str) -> String {
    if let Ok(mirror) = std::env::var("CFT_CLOUDFLARED_MIRROR") {
        let mirror = mirror.trim();
        if !mirror.is_empty() {
            return format!("{}/{}", mirror.trim_end_matches('/'), asset);
        }
    }
    if version.trim().is_empty() || version == "latest" {
        format!("https://github.com/cloudflare/cloudflared/releases/latest/download/{asset}")
    } else {
        format!(
            "https://github.com/cloudflare/cloudflared/releases/download/{}/{asset}",
            version.trim()
        )
    }
}

/// 获取可用的 cloudflared 可执行文件，缺失时自动下载。
pub async fn ensure_binary(
    config: &ConfigManager,
    logs: &Arc<LogStore>,
    force_download: bool,
) -> AppResult<PathBuf> {
    let cfg = config.snapshot().await;
    let data_dir = config.data_dir().to_path_buf();
    let path = local_path(&data_dir);
    let version = cfg.tunnel.binary_version.trim().to_string();
    let version_file = data_dir.join("bin").join("version.txt");
    let recorded = tokio::fs::read_to_string(&version_file)
        .await
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    if !force_download {
        if let Some((existing, _)) = resolve_existing(config) {
            // 数据目录中的托管版本可以被自动更新；内置版本保持只读，避免
            // 安装包文件被覆盖，也避免离线环境启动时访问 GitHub。
            if existing == path && cfg.tunnel.auto_update {
                let needs_update = if version.is_empty() || version == "latest" {
                    let stale = tokio::fs::metadata(&version_file)
                        .await
                        .ok()
                        .and_then(|meta| meta.modified().ok())
                        .and_then(|mtime| mtime.elapsed().ok())
                        .map(|age| age >= LATEST_CACHE_TTL)
                        .unwrap_or(true);
                    if stale {
                        latest_remote_version_cached()
                            .await
                            .0
                            .map(|remote| version_is_newer(&remote, &recorded))
                            .unwrap_or(false)
                    } else {
                        false
                    }
                } else {
                    recorded != version
                };
                if needs_update {
                    logs.info(
                        "tunnel",
                        format!("检测到 cloudflared 可更新（当前 {recorded}，目标 {version}）"),
                    );
                } else {
                    return Ok(existing);
                }
            } else {
                return Ok(existing);
            }
        }
    }

    let asset = platform_asset()?;
    // macOS 官方只提供 .tgz 压缩包，Linux / Windows 为裸二进制。
    let download_asset = if cfg!(target_os = "macos") {
        format!("{asset}.tgz")
    } else {
        asset
    };
    let url = download_url(&download_asset, &version);
    logs.info("tunnel", format!("开始下载 cloudflared {version}：{url}"));

    match download_binary(&url, &path, logs).await {
        Ok(()) => {
            let installed = detect_version(&path)
                .await
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| version.clone());
            let _ = tokio::fs::write(&version_file, installed.as_bytes()).await;
            logs.info("tunnel", format!("cloudflared 已安装到 {}", path.display()));
            Ok(path)
        }
        Err(err) => {
            if let Some((fallback, source)) = resolve_existing(config) {
                logs.warn(
                    "tunnel",
                    format!(
                        "cloudflared 下载失败，继续使用{source}版本 {}：{err}",
                        fallback.display()
                    ),
                );
                return Ok(fallback);
            }
            Err(AppError::upstream(format!(
                "cloudflared 下载失败：{err}。安装包应内置 cloudflared；也可手动将二进制放入 {}，或设置 CFT_CLOUDFLARED_MIRROR 使用镜像",
                path.display()
            )))
        }
    }
}

/// 生成带版本检查的二进制信息，供隧道页展示更新提醒。
pub async fn binary_info(config: &ConfigManager, logs: &Arc<LogStore>) -> AppResult<BinaryInfo> {
    let path = ensure_binary(config, logs, false).await?;
    let version = detect_version(&path).await.or_else(|| {
        let version_file = config.data_dir().join("bin").join("version.txt");
        std::fs::read_to_string(version_file)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    });
    let source = source_for_path(config, &path).to_string();
    let (latest, check_error) = latest_remote_version_cached().await;
    let update_available = latest
        .as_deref()
        .map(|latest| {
            version
                .as_deref()
                .map(|current| version_is_newer(latest, current))
                .unwrap_or(true)
        })
        .unwrap_or(false);
    Ok(BinaryInfo {
        path: Some(path.display().to_string()),
        version,
        source,
        latest_version: latest,
        update_available,
        check_error,
    })
}

type CacheValue = Result<String, String>;
static LATEST_CACHE: OnceLock<Mutex<Option<(Instant, CacheValue)>>> = OnceLock::new();

fn latest_cache() -> &'static Mutex<Option<(Instant, CacheValue)>> {
    LATEST_CACHE.get_or_init(|| Mutex::new(None))
}

/// 同步读取缓存的最远版本；保留给后续状态接口使用。
#[allow(dead_code)]
pub fn cached_latest_version() -> Option<String> {
    let guard = latest_cache().lock().ok()?;
    let (at, value) = guard.as_ref()?;
    if at.elapsed() > LATEST_CACHE_TTL {
        return None;
    }
    value.as_ref().ok().cloned()
}

async fn latest_remote_version_cached() -> (Option<String>, Option<String>) {
    if let Ok(guard) = latest_cache().lock() {
        if let Some((at, value)) = guard.as_ref() {
            if at.elapsed() <= LATEST_CACHE_TTL {
                return match value {
                    Ok(version) => (Some(version.clone()), None),
                    Err(error) => (None, Some(error.clone())),
                };
            }
        }
    }

    let result = fetch_latest_remote_version().await;
    let (latest, error) = match &result {
        Ok(version) => (Some(version.clone()), None),
        Err(error) => (None, Some(error.clone())),
    };
    if let Ok(mut guard) = latest_cache().lock() {
        *guard = Some((Instant::now(), result));
    }
    (latest, error)
}

#[derive(serde::Deserialize)]
struct LatestRelease {
    tag_name: String,
}

async fn fetch_latest_remote_version() -> Result<String, String> {
    let url = std::env::var("CFT_CLOUDFLARED_VERSION_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            "https://api.github.com/repos/cloudflare/cloudflared/releases/latest".to_string()
        });
    let client = reqwest::Client::builder()
        .user_agent("flux_tunnel/1.0")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| format!("HTTP 客户端初始化失败：{error}"))?;
    let resp = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| format!("无法连接 GitHub：{error}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub 返回 HTTP {}", resp.status()));
    }
    let release: LatestRelease = resp
        .json()
        .await
        .map_err(|error| format!("无法解析版本信息：{error}"))?;
    Ok(release.tag_name.trim().trim_start_matches('v').to_string())
}

async fn download_binary(url: &str, path: &Path, logs: &Arc<LogStore>) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = path.with_extension(if cfg!(target_os = "macos") {
        "download.tgz"
    } else {
        "download"
    });
    download_to_file(url, &tmp, logs).await?;

    if cfg!(target_os = "macos") {
        let extract_dir = path
            .parent()
            .map(|parent| parent.join("cloudflared-extract"))
            .unwrap_or_else(|| PathBuf::from("cloudflared-extract"));
        let _ = tokio::fs::remove_dir_all(&extract_dir).await;
        tokio::fs::create_dir_all(&extract_dir).await?;
        let status = tokio::process::Command::new("tar")
            .arg("-xzf")
            .arg(&tmp)
            .arg("-C")
            .arg(&extract_dir)
            .status()
            .await
            .map_err(|error| AppError::internal(format!("无法解压 cloudflared：{error}")))?;
        if !status.success() {
            let _ = tokio::fs::remove_file(&tmp).await;
            let _ = tokio::fs::remove_dir_all(&extract_dir).await;
            return Err(AppError::upstream("cloudflared macOS 压缩包解压失败"));
        }
        let extracted = extract_dir.join("cloudflared");
        if !extracted.is_file() {
            let _ = tokio::fs::remove_file(&tmp).await;
            let _ = tokio::fs::remove_dir_all(&extract_dir).await;
            return Err(AppError::upstream(
                "cloudflared macOS 压缩包中找不到可执行文件",
            ));
        }
        if path.exists() {
            tokio::fs::remove_file(path).await?;
        }
        tokio::fs::rename(&extracted, path).await?;
        let _ = tokio::fs::remove_file(&tmp).await;
        let _ = tokio::fs::remove_dir_all(&extract_dir).await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await;
        }
        return Ok(());
    }

    // Windows 上 rename 不能覆盖已存在的目标文件，升级前先移除旧二进制。
    if path.exists() {
        tokio::fs::remove_file(path).await?;
    }
    tokio::fs::rename(&tmp, path).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await;
    }
    Ok(())
}

async fn download_to_file(url: &str, target: &Path, logs: &Arc<LogStore>) -> AppResult<u64> {
    let client = reqwest::Client::builder()
        .user_agent("flux_tunnel/1.0")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| AppError::internal(format!("HTTP 客户端初始化失败：{e}")))?;
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(AppError::upstream(format!(
            "下载地址返回 HTTP {}",
            resp.status()
        )));
    }
    let mut file = tokio::fs::File::create(target).await?;
    let mut stream = resp.bytes_stream();
    let mut total: u64 = 0;
    let mut next_log = 10 * 1024 * 1024u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| AppError::upstream(format!("下载中断：{e}")))?;
        file.write_all(&chunk).await?;
        total += chunk.len() as u64;
        if total >= next_log {
            logs.info(
                "tunnel",
                format!("cloudflared 已下载 {:.1} MB", total as f64 / 1_048_576.0),
            );
            next_log += 10 * 1024 * 1024;
        }
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    if total < 1_000_000 {
        let _ = tokio::fs::remove_file(target).await;
        return Err(AppError::upstream(
            "下载文件过小，可能不是有效的 cloudflared 二进制",
        ));
    }
    Ok(total)
}

/// 读取二进制版本，例如 `2025.8.0`。
pub async fn detect_version(path: &Path) -> Option<String> {
    let output = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new(path).arg("--version").output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace()
        .find(|part| {
            part.chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        })
        .map(|s| s.trim().trim_start_matches('v').to_string())
}

fn version_is_newer(latest: &str, current: &str) -> bool {
    fn key(value: &str) -> Vec<u64> {
        value
            .trim()
            .trim_start_matches('v')
            .split(['.', '-', '_'])
            .filter_map(|part| part.parse::<u64>().ok())
            .collect()
    }
    let latest = key(latest);
    let current = key(current);
    if latest.is_empty() {
        return false;
    }
    if current.is_empty() {
        return true;
    }
    let max = latest.len().max(current.len());
    for index in 0..max {
        let left = latest.get(index).copied().unwrap_or(0);
        let right = current.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_calendar_versions() {
        assert!(version_is_newer("2026.12.0", "2026.11.1"));
        assert!(version_is_newer("2026.12.1", "2026.12.0"));
        assert!(!version_is_newer("2026.12.0", "2026.12.0"));
        assert!(!version_is_newer("2026.2.0", "2026.12.0"));
        assert!(version_is_newer("2026.12.0", ""));
    }
}
