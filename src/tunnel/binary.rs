//! cloudflared 官方二进制下载与版本管理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::common::error::{AppError, AppResult};
use crate::common::log::LogStore;
use crate::common::utils::find_binary_in_path;
use crate::config::ConfigManager;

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

pub fn local_path(data_dir: &Path) -> PathBuf {
    data_dir.join("bin").join(if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    })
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

    let mut needs_download = force_download || !path.is_file();
    if !needs_download {
        if version.is_empty() || version == "latest" {
            // 指定 latest 时每 6 小时最多检查一次远端版本，避免每次启动都访问 GitHub。
            if version == "latest" && cfg.tunnel.auto_update {
                let stale = match tokio::fs::metadata(&version_file).await {
                    Ok(meta) => meta
                        .modified()
                        .ok()
                        .and_then(|mtime| mtime.elapsed().ok())
                        .map(|age| age >= Duration::from_secs(6 * 3600))
                        .unwrap_or(true),
                    Err(_) => true,
                };
                if stale {
                    if let Some(remote) = latest_remote_version().await {
                        if !remote.is_empty() {
                            if recorded != remote {
                                needs_download = true;
                            } else {
                                // 已是最新版本，刷新检查时间，避免频繁请求 GitHub API。
                                let _ = tokio::fs::write(&version_file, recorded.as_bytes()).await;
                            }
                        }
                    }
                }
            }
        } else {
            needs_download = recorded != version;
        }
    }
    if !needs_download {
        return Ok(path);
    }

    let asset = platform_asset()?;
    let url = download_url(&asset, &version);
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
            if path.is_file() && !force_download {
                logs.warn(
                    "tunnel",
                    format!("检查更新失败，继续使用本地 cloudflared：{err}"),
                );
                return Ok(path);
            }
            if let Some(system) = find_binary_in_path("cloudflared") {
                logs.warn(
                    "tunnel",
                    format!(
                        "自动下载失败，改用系统 PATH 中的 cloudflared：{}（{err}）",
                        system.display()
                    ),
                );
                return Ok(system);
            }
            Err(AppError::upstream(format!(
                "cloudflared 下载失败：{err}。可手动将二进制放入 {}，或设置 CFT_CLOUDFLARED_MIRROR 使用镜像",
                path.display()
            )))
        }
    }
}

#[derive(serde::Deserialize)]
struct LatestRelease {
    tag_name: String,
}

async fn latest_remote_version() -> Option<String> {
    let client = reqwest::Client::builder()
        .user_agent("cf-tunnel-optimizer/1.0")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let resp = client
        .get("https://api.github.com/repos/cloudflare/cloudflared/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let release: LatestRelease = resp.json().await.ok()?;
    Some(release.tag_name.trim().trim_start_matches('v').to_string())
}

async fn download_binary(url: &str, path: &Path, logs: &Arc<LogStore>) -> AppResult<()> {
    let client = reqwest::Client::builder()
        .user_agent("cf-tunnel-optimizer/1.0")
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
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = path.with_extension("download");
    let mut file = tokio::fs::File::create(&tmp).await?;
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
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(AppError::upstream(
            "下载文件过小，可能不是有效的 cloudflared 二进制",
        ));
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
