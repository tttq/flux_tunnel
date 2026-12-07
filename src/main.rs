//! CF 隧道加速一体化工具 - 程序入口。

#![recursion_limit = "512"]

mod cloudflare_dns;
mod common;
mod config;
mod runtime;
mod saas;
mod scheduler;
mod speedtest;
mod tunnel;
mod web;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::net::TcpListener;

use crate::cloudflare_dns::DnsService;
use crate::common::log::{init_tracing, LogStore};
use crate::config::ConfigManager;
use crate::runtime::RuntimeService;
use crate::saas::SaasService;
use crate::scheduler::alert::AlertDispatcher;
use crate::scheduler::guardian::Guardian;
use crate::scheduler::ScheduleSnapshot;
use crate::speedtest::SpeedtestService;
use crate::tunnel::TunnelManager;
use crate::web::AppState;

fn resolve_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CFT_DATA_DIR") {
        return PathBuf::from(dir);
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
}

fn resolve_static_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CFT_STATIC_DIR") {
        return PathBuf::from(dir);
    }
    let cwd = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("static");
    if cwd.join("index.html").is_file() {
        return cwd;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let beside = parent.join("static");
            if beside.join("index.html").is_file() {
                return beside;
            }
        }
    }
    cwd
}

fn print_banner(password: &str, username: &str, port: u16) {
    println!();
    println!("============================================================");
    println!("  CF 隧道加速一体化工具 首次启动");
    println!("  管理员账号 : {username}");
    println!("  初始密码   : {password}");
    println!("  控制台地址 : http://127.0.0.1:{port}");
    println!("  请登录后按首次初始化向导设置正式账号、Tunnel Token 与 API Token");
    println!("  首次启动保持前台以便查看初始密码；完成初始化后再次启动将默认后台驻留");
    println!("============================================================");
    println!();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let launch = runtime::apply_cli_env();
    let data_dir = resolve_data_dir();
    std::fs::create_dir_all(&data_dir)?;
    let _log_guard = init_tracing(&data_dir.join("logs"), "info")?;

    tracing::info!(
        "CF 隧道加速工具 v{} 启动，数据目录：{}",
        env!("CARGO_PKG_VERSION"),
        data_dir.display()
    );

    let (config, generated_password) = ConfigManager::init(data_dir.clone()).await?;
    let cfg = config.snapshot().await;
    if let Some(password) = generated_password.as_deref() {
        print_banner(password, &cfg.auth.username, cfg.server.port);
        tracing::warn!("首次启动已生成管理员密码，请查看终端输出并完成初始化向导");
    }

    // 默认后台驻留：交互式启动时派生独立进程，关闭终端/窗口后服务继续运行。
    // Docker、systemd、fnOS 包通过 CFT_SERVICE=1 跳过派生，由外部管理器托管。
    // 初始化完成前保持前台，确保首次密码与初始化入口可见；完成后的后续启动再后台化。
    if cfg.auth.onboarding_completed && runtime::should_detach(&cfg, &launch) {
        let static_dir = resolve_static_dir();
        match runtime::spawn_background(&data_dir, &static_dir, cfg.server.port) {
            Ok(pid) => {
                tracing::info!("已派生后台进程 PID {pid}，等待 Web 端口就绪");
                if runtime::wait_until_ready(cfg.server.port, 80).await {
                    if !launch.no_browser && cfg.runtime.open_browser {
                        runtime::open_browser(cfg.server.port);
                    }
                    println!();
                    println!("CF 隧道加速工具已在后台运行（PID {pid}）");
                    println!("控制台地址 : http://127.0.0.1:{}", cfg.server.port);
                    println!(
                        "日志文件   : {}",
                        data_dir.join("logs/background.out.log").display()
                    );
                    println!("关闭此窗口不会停止服务；如需前台运行请加 --foreground 参数。");
                    println!();
                } else {
                    eprintln!(
                        "后台进程已启动，但等待 Web 端口 {} 就绪超时，请查看 {}",
                        cfg.server.port,
                        data_dir.join("logs/background.err.log").display()
                    );
                }
                return Ok(());
            }
            Err(err) => {
                eprintln!("后台运行启动失败：{err}；将回退为前台运行");
                tracing::warn!("后台运行启动失败，回退前台：{err}");
            }
        }
    }

    let logs = Arc::new(LogStore::new(3000));
    logs.info(
        "system",
        format!("CF 隧道加速工具 v{} 启动", env!("CARGO_PKG_VERSION")),
    );

    let speedtest = SpeedtestService::new(config.clone(), logs.clone()).await;
    let dns = DnsService::new(config.clone(), logs.clone()).await;
    let tunnel = TunnelManager::new(config.clone(), logs.clone()).await;
    let alerts = AlertDispatcher::new(config.clone(), logs.clone());
    let saas = SaasService::new(
        config.clone(),
        logs.clone(),
        dns.clone(),
        speedtest.clone(),
        tunnel.clone(),
        alerts.clone(),
    )
    .await;
    let guardian = Guardian::new(
        config.clone(),
        speedtest.clone(),
        dns.clone(),
        tunnel.clone(),
        logs.clone(),
        alerts.clone(),
        saas.clone(),
    );

    let static_dir = resolve_static_dir();
    let runtime_service = Arc::new(RuntimeService::new(
        config.clone(),
        data_dir.clone(),
        static_dir.clone(),
    ));
    let state = Arc::new(AppState {
        config: config.clone(),
        logs: logs.clone(),
        speedtest: speedtest.clone(),
        dns: dns.clone(),
        tunnel: tunnel.clone(),
        alerts: alerts.clone(),
        saas: saas.clone(),
        runtime: runtime_service,
        sessions: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
        login_guard: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        schedule: Arc::new(std::sync::Mutex::new(ScheduleSnapshot::default())),
        started_at: Utc::now(),
        static_dir,
    });

    // 定时测速 / DNS 更新调度。
    tokio::spawn(crate::scheduler::scheduler_loop(state.clone()));

    // 健康守护：按配置周期探测节点并自动轮换。
    {
        let guardian = guardian.clone();
        let config = config.clone();
        tokio::spawn(async move {
            let mut last_check = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                let cfg = config.snapshot().await;
                let interval =
                    Duration::from_secs(cfg.scheduler.health_interval_secs.clamp(10, 3600));
                if last_check.elapsed() >= interval {
                    last_check = Instant::now();
                    guardian.check().await;
                }
            }
        });
    }

    // 隧道进程守护（异常退出自动重启）。
    {
        let tunnel = tunnel.clone();
        tokio::spawn(async move {
            tunnel.supervisor_loop().await;
        });
    }

    // 按配置自动启动隧道。
    {
        let tunnel = tunnel.clone();
        tokio::spawn(async move {
            if let Err(err) = tunnel.auto_start_if_configured().await {
                tracing::warn!("自动启动隧道失败：{err}");
            }
        });
    }

    let addr: SocketAddr = if cfg.server.listen.contains(':') && !cfg.server.listen.starts_with('[')
    {
        format!("[{}]:{}", cfg.server.listen, cfg.server.port).parse()?
    } else {
        format!("{}:{}", cfg.server.listen, cfg.server.port).parse()?
    };
    let listener = TcpListener::bind(addr).await?;
    runtime::write_pid(&data_dir)?;
    logs.info(
        "system",
        format!(
            "Web 控制台已启动：http://{}，静态目录：{}",
            addr,
            state.static_dir.display()
        ),
    );
    tracing::info!("访问 http://127.0.0.1:{} 打开控制台", cfg.server.port);

    let app = web::build_router(state);
    let shutdown_tunnel = tunnel.clone();
    let serve_result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        tracing::info!("收到退出信号，正在停止隧道进程");
        shutdown_tunnel.stop().await;
    })
    .await;
    runtime::remove_pid(&data_dir);
    serve_result?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
