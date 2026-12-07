//! Web 服务与 API 层。

pub mod handler;
pub mod middleware;
pub mod response;
pub mod router;
pub mod static_files;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::{Mutex, RwLock};

use crate::cloudflare_dns::DnsService;
use crate::common::log::LogStore;
use crate::config::ConfigManager;
use crate::runtime::RuntimeService;
use crate::saas::SaasService;
use crate::scheduler::alert::AlertDispatcher;
use crate::scheduler::ScheduleSnapshot;
use crate::speedtest::SpeedtestService;
use crate::tunnel::TunnelManager;

use middleware::auth::{LoginAttempt, Session};

pub struct AppState {
    pub config: ConfigManager,
    pub logs: Arc<LogStore>,
    pub speedtest: Arc<SpeedtestService>,
    pub dns: Arc<DnsService>,
    pub tunnel: Arc<TunnelManager>,
    pub alerts: Arc<AlertDispatcher>,
    pub saas: Arc<SaasService>,
    pub runtime: Arc<RuntimeService>,
    pub sessions: Arc<RwLock<HashMap<String, Session>>>,
    pub login_guard: Arc<Mutex<HashMap<String, LoginAttempt>>>,
    pub schedule: Arc<std::sync::Mutex<ScheduleSnapshot>>,
    pub started_at: DateTime<Utc>,
    pub static_dir: PathBuf,
}

pub use router::build_router;
