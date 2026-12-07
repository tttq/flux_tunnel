//! 全局路由定义。

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::Utc;
use serde_json::json;
use tower_http::compression::CompressionLayer;
use tower_http::services::ServeDir;

use crate::web::handler;
use crate::web::middleware::auth::auth_middleware;
use crate::web::middleware::logger::request_logger;
use crate::web::middleware::security::security_headers;
use crate::web::middleware::whitelist::whitelist_middleware;
use crate::web::static_files;
use crate::web::AppState;

async fn health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let cfg = state.config.snapshot().await;
    (
        StatusCode::OK,
        Json(json!({
            "code": 0,
            "message": "success",
            "data": {
                "status": "ok",
                "version": cfg.version,
                "uptime_secs": (Utc::now() - state.started_at).num_seconds().max(0),
                "time": Utc::now(),
            }
        })),
    )
}

async fn api_not_found() -> impl IntoResponse {
    crate::common::error::AppError::not_found("接口不存在").into_response()
}

async fn api_method_not_allowed() -> impl IntoResponse {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({
            "code": 1001,
            "message": "请求方法不允许",
            "data": serde_json::Value::Null,
        })),
    )
}

pub fn build_router(state: Arc<AppState>) -> Router {
    let api_public = Router::<Arc<AppState>>::new()
        .route("/health", get(health))
        .route("/auth/login", post(handler::auth::login));

    let api_protected = Router::<Arc<AppState>>::new()
        .route("/setup/status", get(handler::setup::status))
        .route("/setup/complete", post(handler::setup::complete))
        .route("/auth/logout", post(handler::auth::logout))
        .route("/auth/session", get(handler::auth::session_info))
        .route("/auth/password", post(handler::auth::change_password))
        .route("/dashboard/overview", get(handler::dashboard::overview))
        .route(
            "/speedtest/domains",
            get(handler::speedtest::list_domains).post(handler::speedtest::add_domain),
        )
        .route(
            "/speedtest/domains/import",
            post(handler::speedtest::import_domains),
        )
        .route(
            "/speedtest/domains/{id}",
            put(handler::speedtest::update_domain).delete(handler::speedtest::delete_domain),
        )
        .route(
            "/speedtest/domains/{id}/toggle",
            post(handler::speedtest::toggle_domain),
        )
        .route("/speedtest/run", post(handler::speedtest::run_speedtest))
        .route(
            "/speedtest/route-trace",
            post(handler::speedtest::route_trace),
        )
        .route("/speedtest/status", get(handler::speedtest::status))
        .route(
            "/speedtest/result/latest",
            get(handler::speedtest::latest_result),
        )
        .route("/speedtest/history", get(handler::speedtest::history_list))
        .route(
            "/speedtest/history/{id}",
            get(handler::speedtest::history_detail),
        )
        .route(
            "/speedtest/history/{id}/export",
            get(handler::speedtest::history_export),
        )
        .route("/dns/domains", get(handler::dns::dns_domains))
        .route("/dns/token", post(handler::dns::save_token))
        .route("/dns/sync", post(handler::dns::sync_zones))
        .route("/dns/update", post(handler::dns::update))
        .route("/dns/apply-all", post(handler::dns::apply_all))
        .route("/dns/history", get(handler::dns::history))
        .route("/dns/rollback/{id}", post(handler::dns::rollback))
        .route("/tunnel/status", get(handler::tunnel::status))
        .route("/tunnel/start", post(handler::tunnel::start))
        .route("/tunnel/stop", post(handler::tunnel::stop))
        .route("/tunnel/restart", post(handler::tunnel::restart))
        .route("/tunnel/optimize", post(handler::tunnel::optimize))
        .route("/tunnel/token", post(handler::tunnel::save_token))
        .route("/tunnel/api-token", post(handler::tunnel::save_api_token))
        .route("/tunnel/cloudflare", get(handler::tunnel::cloudflare_info))
        .route(
            "/tunnel/cloudflare/tunnels",
            get(handler::tunnel::cloudflare_tunnels),
        )
        .route(
            "/tunnel/cloudflare/tunnels/{tunnel_id}",
            get(handler::tunnel::cloudflare_tunnel_detail),
        )
        .route(
            "/tunnel/cloudflare/tunnels/{tunnel_id}/routes",
            post(handler::tunnel::save_route),
        )
        .route(
            "/tunnel/cloudflare/tunnels/{tunnel_id}/routes/delete",
            post(handler::tunnel::delete_route),
        )
        .route(
            "/tunnel/cloudflare/tunnels/{tunnel_id}/routes/dns",
            post(handler::tunnel::repair_route_dns),
        )
        .route(
            "/tunnel/cloudflare/use",
            post(handler::tunnel::use_cloudflare_tunnel),
        )
        .route("/tunnel/logs", get(handler::tunnel::logs))
        .route("/tunnel/ops", get(handler::tunnel::ops))
        .route("/tunnel/install", post(handler::tunnel::install))
        .route("/tunnel/binary", get(handler::tunnel::binary_info))
        .route("/saas/status", get(handler::saas::status))
        .route("/saas/domains", get(handler::saas::domains))
        .route(
            "/saas/config",
            get(handler::saas::get_config).post(handler::saas::save_config),
        )
        .route("/saas/preflight", post(handler::saas::preflight))
        .route("/saas/address-test", post(handler::saas::address_test))
        .route("/saas/plan", post(handler::saas::plan))
        .route("/saas/apply", post(handler::saas::apply))
        .route("/saas/domains/apply", post(handler::saas::apply_domain))
        .route("/saas/jobs/{id}", get(handler::saas::job))
        .route("/saas/jobs/{id}/cancel", post(handler::saas::cancel))
        .route("/saas/verify", post(handler::saas::verify))
        .route("/saas/refresh", post(handler::saas::refresh))
        .route("/saas/rollback", post(handler::saas::rollback))
        .route("/saas/history", get(handler::saas::history))
        .route("/saas/diagnostics", get(handler::saas::diagnostics))
        .route("/logs/list", get(handler::log::list))
        .route("/logs/export", get(handler::log::export))
        .route(
            "/config",
            get(handler::config::get_config).post(handler::config::update_config),
        )
        .route("/config/backup", post(handler::config::backup))
        .route("/config/restore", post(handler::config::restore))
        .route("/config/reset", post(handler::config::reset))
        .route("/config/paths", get(handler::config::data_paths))
        .route(
            "/system/runtime",
            get(handler::system::status).post(handler::system::update),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    let api = Router::new().nest(
        "/api",
        api_public
            .merge(api_protected)
            .fallback(api_not_found)
            .method_not_allowed_fallback(api_method_not_allowed),
    );

    let static_dir = state.static_dir.clone();
    Router::new()
        .merge(api)
        .route("/", get(static_files::index))
        .route("/login.html", get(static_files::login))
        .route("/favicon.ico", get(static_files::favicon))
        .nest_service("/css", ServeDir::new(static_dir.join("css")))
        .nest_service("/js", ServeDir::new(static_dir.join("js")))
        .nest_service("/assets", ServeDir::new(static_dir.join("assets")))
        .fallback(static_files::spa_fallback)
        .with_state(state.clone())
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            request_logger,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            whitelist_middleware,
        ))
        .layer(middleware::from_fn(security_headers))
}
