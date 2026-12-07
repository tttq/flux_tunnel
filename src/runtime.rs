//! 跨平台后台驻留与开机自启。
//!
//! - 交互式启动：读取 `runtime.background`，默认派生一个脱离终端的后台进程，
//!   父进程打印控制台地址后退出；关闭终端/桌面窗口不会停止服务。
//! - 服务化启动：设置 `CFT_SERVICE=1`（Docker、systemd、fnOS 包）时始终前台
//!   运行，由外部服务管理器托管，避免容器/服务被误判为退出。
//! - 开机自启：Windows 使用 HKCU Run + 隐藏 VBS 启动器；Linux 优先 systemd
//!   user unit，失败时回退 XDG autostart；macOS 使用 LaunchAgent。

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;

use crate::common::error::{AppError, AppResult};
use crate::config::schema::AppConfig;
use crate::config::ConfigManager;

pub const PID_FILE: &str = "flux_tunnel.pid";
const AUTOSTART_VALUE: &str = "FluxTunnel";

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub foreground: bool,
    pub force_background: bool,
    pub background_child: bool,
    pub no_browser: bool,
}

fn truthy_env(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| {
            let value = value.trim().to_ascii_lowercase();
            value == "1" || value == "true" || value == "yes" || value == "on"
        })
        .unwrap_or(false)
}

/// 在解析数据目录之前应用命令行覆盖，返回启动模式。
pub fn apply_cli_env() -> LaunchOptions {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = LaunchOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--foreground" => options.foreground = true,
            "--background" => options.force_background = true,
            "--background-child" => options.background_child = true,
            "--no-browser" => options.no_browser = true,
            "--data-dir" => {
                if let Some(value) = args.get(index + 1) {
                    std::env::set_var("CFT_DATA_DIR", value);
                    index += 1;
                }
            }
            "--static-dir" => {
                if let Some(value) = args.get(index + 1) {
                    std::env::set_var("CFT_STATIC_DIR", value);
                    index += 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    if truthy_env("CFT_FOREGROUND") {
        options.foreground = true;
    }
    if truthy_env("CFT_BACKGROUND_CHILD") {
        options.background_child = true;
    }
    if truthy_env("CFT_NO_BROWSER") {
        options.no_browser = true;
    }
    options
}

pub fn is_service_managed() -> bool {
    truthy_env("CFT_SERVICE")
        || std::env::var("TRIM_APPNAME")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
}

pub fn is_background_child() -> bool {
    truthy_env("CFT_BACKGROUND_CHILD") || std::env::args().any(|arg| arg == "--background-child")
}

pub fn should_detach(cfg: &AppConfig, options: &LaunchOptions) -> bool {
    if options.foreground || options.background_child || is_service_managed() {
        return false;
    }
    cfg.runtime.background || options.force_background
}

pub fn pid_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PID_FILE)
}

pub fn read_pid(data_dir: &Path) -> Option<u32> {
    fs::read_to_string(pid_path(data_dir))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
}

pub fn write_pid(data_dir: &Path) -> AppResult<()> {
    fs::write(pid_path(data_dir), std::process::id().to_string())
        .map_err(|e| AppError::internal(format!("写入 PID 文件失败：{e}")))
}

pub fn remove_pid(data_dir: &Path) {
    let _ = fs::remove_file(pid_path(data_dir));
}

/// 派生脱离终端/控制台的后台进程。返回子进程 PID。
pub fn spawn_background(data_dir: &Path, static_dir: &Path, _port: u16) -> AppResult<u32> {
    let exe = std::env::current_exe()
        .map_err(|e| AppError::internal(format!("无法获取当前可执行文件路径：{e}")))?;
    let log_dir = data_dir.join("logs");
    fs::create_dir_all(&log_dir)?;
    let stdout = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("background.out.log"))?;
    let stderr = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("background.err.log"))?;

    let mut command = Command::new(&exe);
    command
        .arg("--background-child")
        .arg("--no-browser")
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--static-dir")
        .arg(static_dir)
        .env("CFT_BACKGROUND_CHILD", "1")
        .current_dir(exe.parent().unwrap_or_else(|| Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | DETACHED_PROCESS：不继承父控制台，关闭窗口后继续运行。
        command.creation_flags(0x0800_0000 | 0x0000_0008);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child = command
        .spawn()
        .map_err(|e| AppError::internal(format!("派生后台进程失败：{e}")))?;
    Ok(child.id())
}

/// 轮询本地端口，确认后台进程已完成监听。
pub async fn wait_until_ready(port: u16, attempts: u32) -> bool {
    let address = format!("127.0.0.1:{port}");
    for _ in 0..attempts {
        if TcpStream::connect(&address).await.is_ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

pub fn open_browser(port: u16) {
    let url = format!("http://127.0.0.1:{port}");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("cmd")
            .args(["/C", "start", "", url.as_str()])
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(&url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(&url).spawn();
    }
}

fn executable_path() -> AppResult<PathBuf> {
    std::env::current_exe()
        .map_err(|e| AppError::internal(format!("无法获取当前可执行文件路径：{e}")))
}

#[cfg(unix)]
fn linux_home() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
}

#[cfg(windows)]
fn windows_startup_key() -> &'static str {
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"
}

#[cfg(windows)]
fn windows_launcher(data_dir: &Path) -> PathBuf {
    data_dir.join("flux_tunnel_background.vbs")
}

#[cfg(windows)]
fn vbs_escape(value: &str) -> String {
    value.replace('"', "\"\"")
}

#[cfg(windows)]
pub fn autostart_installed(_data_dir: &Path) -> bool {
    Command::new("reg")
        .args(["query", windows_startup_key(), "/v", AUTOSTART_VALUE])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn autostart_location(_data_dir: &Path) -> String {
    format!(r"{}\{}", windows_startup_key(), AUTOSTART_VALUE)
}

#[cfg(windows)]
pub fn install_autostart(data_dir: &Path, static_dir: &Path) -> AppResult<()> {
    let exe = executable_path()?;
    let launcher = windows_launcher(data_dir);
    let run_command = format!(
        "\"{}\" --background-child --no-browser --data-dir \"{}\" --static-dir \"{}\"",
        exe.display(),
        data_dir.display(),
        static_dir.display()
    );
    let content = format!(
        "Set shell = CreateObject(\"WScript.Shell\")\r\nshell.Run \"{}\", 0, False\r\n",
        vbs_escape(&run_command)
    );
    fs::write(&launcher, content)?;

    let wscript = std::env::var("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("wscript.exe"))
        .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\wscript.exe"));
    let value = format!("\"{}\" \"{}\"", wscript.display(), launcher.display());
    let status = Command::new("reg")
        .args([
            "add",
            windows_startup_key(),
            "/v",
            AUTOSTART_VALUE,
            "/t",
            "REG_SZ",
            "/d",
            &value,
            "/f",
        ])
        .status()
        .map_err(|e| AppError::internal(format!("写入 Windows 开机启动项失败：{e}")))?;
    if !status.success() {
        return Err(AppError::internal(
            "写入 Windows 开机启动项失败，请检查注册表权限",
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub fn remove_autostart(data_dir: &Path) -> AppResult<()> {
    let _ = fs::remove_file(windows_launcher(data_dir));
    let status = Command::new("reg")
        .args(["delete", windows_startup_key(), "/v", AUTOSTART_VALUE, "/f"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| AppError::internal(format!("删除 Windows 开机启动项失败：{e}")))?;
    // 注册表项不存在时 reg 返回非 0，不视为错误。
    let _ = status;
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_agent_path() -> Option<PathBuf> {
    linux_home().map(|home| home.join("Library/LaunchAgents/com.fluxtunnel.agent.plist"))
}

#[cfg(target_os = "macos")]
pub fn autostart_installed(_data_dir: &Path) -> bool {
    launch_agent_path()
        .map(|path| path.is_file())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub fn autostart_location(_data_dir: &Path) -> String {
    launch_agent_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "~/Library/LaunchAgents/com.fluxtunnel.agent.plist".to_string())
}

#[cfg(target_os = "macos")]
pub fn install_autostart(data_dir: &Path, static_dir: &Path) -> AppResult<()> {
    let path = launch_agent_path()
        .ok_or_else(|| AppError::bad_request("无法确定当前用户 HOME 目录，不能安装 LaunchAgent"))?;
    let exe = executable_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let log_dir = data_dir.join("logs");
    fs::create_dir_all(&log_dir)?;
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.fluxtunnel.agent</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>--background-child</string>
    <string>--no-browser</string>
    <string>--data-dir</string><string>{data}</string>
    <string>--static-dir</string><string>{static_dir}</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>{out}</string>
  <key>StandardErrorPath</key><string>{err}</string>
</dict>
</plist>
"#,
        exe = xml_escape(&exe.display().to_string()),
        data = xml_escape(&data_dir.display().to_string()),
        static_dir = xml_escape(&static_dir.display().to_string()),
        out = xml_escape(&log_dir.join("background.out.log").display().to_string()),
        err = xml_escape(&log_dir.join("background.err.log").display().to_string()),
    );
    fs::write(&path, xml)?;
    let _ = Command::new("launchctl")
        .args(["unload", &path.display().to_string()])
        .status();
    let status = Command::new("launchctl")
        .args(["load", "-w", &path.display().to_string()])
        .status()
        .map_err(|e| AppError::internal(format!("加载 LaunchAgent 失败：{e}")))?;
    if !status.success() {
        return Err(AppError::internal(
            "加载 LaunchAgent 失败，请检查 launchctl 权限",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn remove_autostart(_data_dir: &Path) -> AppResult<()> {
    if let Some(path) = launch_agent_path() {
        let _ = Command::new("launchctl")
            .args(["unload", &path.display().to_string()])
            .status();
        let _ = fs::remove_file(path);
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn systemd_unit_path() -> Option<PathBuf> {
    linux_home().map(|home| home.join(".config/systemd/user/flux-tunnel.service"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_autostart_path() -> Option<PathBuf> {
    linux_home().map(|home| home.join(".config/autostart/flux-tunnel.desktop"))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn autostart_installed(_data_dir: &Path) -> bool {
    systemd_unit_path()
        .map(|path| path.is_file())
        .unwrap_or(false)
        || desktop_autostart_path()
            .map(|path| path.is_file())
            .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn autostart_location(_data_dir: &Path) -> String {
    if systemd_unit_path()
        .map(|path| path.is_file())
        .unwrap_or(false)
    {
        return systemd_unit_path()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
    }
    desktop_autostart_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "~/.config/systemd/user/flux-tunnel.service".to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn systemd_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn install_autostart(data_dir: &Path, static_dir: &Path) -> AppResult<()> {
    let exe = executable_path()?;
    let Some(unit_path) = systemd_unit_path() else {
        return Err(AppError::bad_request(
            "无法确定当前用户 HOME 目录，不能安装开机自启",
        ));
    };
    if let Some(parent) = unit_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let unit = format!(
        "[Unit]\nDescription=Flux Tunnel background service\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart={} --background-child --no-browser --data-dir {} --static-dir {}\nRestart=always\nRestartSec=5\nWorkingDirectory={}\n\n[Install]\nWantedBy=default.target\n",
        systemd_quote(&exe.display().to_string()),
        systemd_quote(&data_dir.display().to_string()),
        systemd_quote(&static_dir.display().to_string()),
        systemd_quote(&exe.parent().unwrap_or_else(|| Path::new(".")).display().to_string()),
    );
    fs::write(&unit_path, unit)?;
    let daemon_reload = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    if daemon_reload.map(|s| s.success()).unwrap_or(false) {
        let enable = Command::new("systemctl")
            .args(["--user", "enable", "--now", "flux-tunnel.service"])
            .status();
        if enable.map(|s| s.success()).unwrap_or(false) {
            // systemd 可用时不需要桌面自启动文件。
            if let Some(desktop) = desktop_autostart_path() {
                let _ = fs::remove_file(desktop);
            }
            return Ok(());
        }
    }

    // 无 systemd --user（部分 NAS / 精简系统）时回退到 XDG autostart。
    let Some(desktop_path) = desktop_autostart_path() else {
        return Err(AppError::internal("systemd 与 XDG autostart 均不可用"));
    };
    if let Some(parent) = desktop_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName=Flux Tunnel\nComment=Cloudflare Tunnel 加速工具后台服务\nExec=\"{}\" --background-child --no-browser --data-dir \"{}\" --static-dir \"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exe.display(),
        data_dir.display(),
        static_dir.display()
    );
    fs::write(&desktop_path, desktop)?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn remove_autostart(_data_dir: &Path) -> AppResult<()> {
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", "flux-tunnel.service"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Some(path) = systemd_unit_path() {
        let _ = fs::remove_file(path);
    }
    if let Some(path) = desktop_autostart_path() {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ApplyRuntimeRequest {
    pub background: Option<bool>,
    pub autostart: Option<bool>,
    pub open_browser: Option<bool>,
}

#[derive(Clone)]
pub struct RuntimeService {
    config: ConfigManager,
    data_dir: PathBuf,
    static_dir: PathBuf,
}

impl RuntimeService {
    pub fn new(config: ConfigManager, data_dir: PathBuf, static_dir: PathBuf) -> Self {
        Self {
            config,
            data_dir,
            static_dir,
        }
    }

    pub async fn status(&self) -> Value {
        let cfg = self.config.snapshot().await;
        let service_managed = is_service_managed();
        json!({
            "background": cfg.runtime.background,
            "autostart": cfg.runtime.autostart,
            "open_browser": cfg.runtime.open_browser,
            "running_in_background": is_background_child(),
            "service_managed": service_managed,
            "autostart_supported": true,
            "autostart_installed": autostart_installed(&self.data_dir),
            "autostart_location": autostart_location(&self.data_dir),
            "pid": read_pid(&self.data_dir),
            "pid_file": pid_path(&self.data_dir).display().to_string(),
            "executable": executable_path().map(|p| p.display().to_string()).unwrap_or_default(),
            "data_dir": self.data_dir.display().to_string(),
            "platform": std::env::consts::OS,
        })
    }

    pub async fn apply(&self, request: ApplyRuntimeRequest) -> AppResult<Value> {
        let before = self.config.snapshot().await;
        let background = request.background.unwrap_or(before.runtime.background);
        let open_browser = request.open_browser.unwrap_or(before.runtime.open_browser);
        let mut autostart = request.autostart.unwrap_or(before.runtime.autostart);
        if !background {
            // 后台运行关闭时不保留开机自启，避免“开机启动但立即退出”的歧义。
            autostart = false;
        }
        if autostart && !background {
            return Err(AppError::bad_request("开机自启需要先启用后台运行"));
        }
        if is_service_managed() && autostart != before.runtime.autostart {
            return Err(AppError::bad_request(
                "当前服务由 systemd / fnOS / 容器托管，开机自启请在系统服务管理器中配置",
            ));
        }

        let was_autostart = before.runtime.autostart;
        if autostart && !was_autostart {
            install_autostart(&self.data_dir, &self.static_dir)?;
        } else if !autostart && was_autostart {
            remove_autostart(&self.data_dir)?;
        }

        self.config
            .mutate(|cfg| {
                cfg.runtime.background = background;
                cfg.runtime.autostart = autostart;
                cfg.runtime.open_browser = open_browser;
            })
            .await?;

        Ok(json!({
            "message": if background {
                "已保存后台运行设置，下次启动生效"
            } else {
                "已关闭后台运行，下次启动将保持前台"
            },
            "restart_required": background != before.runtime.background,
            "status": self.status().await,
        }))
    }
}
