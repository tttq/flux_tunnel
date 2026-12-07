//! SaaS 一键配置的 DTO、运行时状态与审计结构。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cloudflare_dns::records::RecordSnapshot;
use crate::config::schema::SaasConfig;

/// 向导动态输入。运行时开关（自动刷新、超时等）从 `SaasConfig` 读取。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SaasInput {
    pub saas_zone_id: String,
    pub customer_zone_id: String,
    pub tunnel_id: String,
    pub public_hostname: String,
    pub fallback_origin: String,
    pub acceleration_hostname: String,
    pub acceleration_mode: String,
    pub preferred_target: String,
    pub preferred_ips: Vec<String>,
    pub source_domain_id: Option<String>,
    pub record_count: usize,
    pub ttl: u32,
    pub ssl_method: String,
    pub allow_ingress_write: bool,
    pub ingress_service: String,
    pub verify_path: String,
    pub verify_expect_status: u16,
    pub verify_body_contains: Option<String>,
}

impl Default for SaasInput {
    fn default() -> Self {
        Self {
            saas_zone_id: String::new(),
            customer_zone_id: String::new(),
            tunnel_id: String::new(),
            public_hostname: String::new(),
            fallback_origin: String::new(),
            acceleration_hostname: String::new(),
            acceleration_mode: "cname".to_string(),
            preferred_target: String::new(),
            preferred_ips: Vec::new(),
            source_domain_id: None,
            record_count: 2,
            ttl: 300,
            ssl_method: "txt".to_string(),
            allow_ingress_write: false,
            ingress_service: "http://127.0.0.1:8080".to_string(),
            verify_path: "/".to_string(),
            verify_expect_status: 200,
            verify_body_contains: None,
        }
    }
}

impl SaasInput {
    pub fn from_config(config: &SaasConfig) -> Self {
        Self {
            saas_zone_id: config.saas_zone_id.clone(),
            customer_zone_id: config.customer_zone_id.clone(),
            tunnel_id: config.tunnel_id.clone(),
            public_hostname: config.public_hostname.clone(),
            fallback_origin: config.fallback_origin.clone(),
            acceleration_hostname: config.acceleration_hostname.clone(),
            acceleration_mode: config.acceleration_mode.clone(),
            preferred_target: config.preferred_target.clone(),
            preferred_ips: config.preferred_ips.clone(),
            source_domain_id: config.source_domain_id.clone(),
            record_count: config.record_count,
            ttl: config.ttl,
            ssl_method: config.ssl_method.clone(),
            allow_ingress_write: config.allow_ingress_write,
            ingress_service: config.ingress_service.clone(),
            verify_path: config.verify_path.clone(),
            verify_expect_status: config.verify_expect_status,
            verify_body_contains: config.verify_body_contains.clone(),
        }
    }

    pub fn merge_into(&self, config: &mut SaasConfig) {
        config.enabled = true;
        config.saas_zone_id = self.saas_zone_id.clone();
        config.customer_zone_id = self.customer_zone_id.clone();
        config.tunnel_id = self.tunnel_id.clone();
        config.public_hostname = self.public_hostname.clone();
        config.fallback_origin = self.fallback_origin.clone();
        config.acceleration_hostname = self.acceleration_hostname.clone();
        config.acceleration_mode = self.acceleration_mode.clone();
        config.preferred_target = self.preferred_target.clone();
        config.preferred_ips = self.preferred_ips.clone();
        config.source_domain_id = self.source_domain_id.clone();
        config.record_count = self.record_count;
        config.ttl = self.ttl;
        config.ssl_method = self.ssl_method.clone();
        config.allow_ingress_write = self.allow_ingress_write;
        config.ingress_service = self.ingress_service.clone();
        config.verify_path = self.verify_path.clone();
        config.verify_expect_status = self.verify_expect_status;
        config.verify_body_contains = self.verify_body_contains.clone();
    }
}

/// 一个域名在本地保存的 SaaS 配置。
///
/// 当前生效配置仍保存在 `AppConfig::saas`，这里用于保存另外的域名，
/// 使多个域名可以独立查看、重新预检和一键重置，而不必互相覆盖。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasDomainProfile {
    pub hostname: String,
    pub input: SaasInput,
    pub saas_zone_name: String,
    pub customer_zone_name: String,
    pub tunnel_name: String,
    pub enabled: bool,
    pub last_state: String,
    pub last_verified_at: Option<DateTime<Utc>>,
    pub last_refresh_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SaasStep {
    pub id: String,
    pub title: String,
    pub status: String,
    pub message: String,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl SaasStep {
    pub fn new(id: &str, title: &str) -> Self {
        Self {
            id: id.to_string(),
            title: title.to_string(),
            status: "pending".to_string(),
            message: String::new(),
            started_at: None,
            finished_at: None,
        }
    }
}

impl Default for SaasStep {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            status: "pending".to_string(),
            message: String::new(),
            started_at: None,
            finished_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SaasJob {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub phase: String,
    pub progress: u8,
    pub steps: Vec<SaasStep>,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl Default for SaasJob {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: String::new(),
            status: "queued".to_string(),
            phase: "queued".to_string(),
            progress: 0,
            steps: Vec::new(),
            error: None,
            started_at: Utc::now(),
            finished_at: None,
        }
    }
}

impl SaasJob {
    pub fn step_mut(&mut self, id: &str) -> Option<&mut SaasStep> {
        self.steps.iter_mut().find(|step| step.id == id)
    }

    pub fn begin_step(&mut self, id: &str) {
        if let Some(step) = self.step_mut(id) {
            step.status = "running".to_string();
            step.started_at = Some(Utc::now());
            step.message.clear();
        }
    }

    pub fn finish_step(&mut self, id: &str, ok: bool, message: impl Into<String>) {
        if let Some(step) = self.step_mut(id) {
            step.status = if ok { "success" } else { "failed" }.to_string();
            step.message = message.into();
            step.finished_at = Some(Utc::now());
        }
    }

    #[allow(dead_code)]
    pub fn skip_step(&mut self, id: &str, message: impl Into<String>) {
        if let Some(step) = self.step_mut(id) {
            step.status = "skipped".to_string();
            step.message = message.into();
            step.finished_at = Some(Utc::now());
        }
    }
}

/// 单个加速地址的自动测试结果。
#[derive(Debug, Clone, Serialize)]
pub struct AddressTestItem {
    pub key: String,
    pub label: String,
    pub hostname: String,
    pub role: String,
    pub dns_ok: bool,
    pub dns_ips: Vec<String>,
    pub dns_latency_ms: Option<u64>,
    pub cloudflare: bool,
    pub http_status: Option<u16>,
    pub http_ok: bool,
    pub http_latency_ms: Option<u64>,
    pub latency_ms: Option<u64>,
    pub message: String,
    /// 该主机名会由本次配置自动创建（例如加速入口），执行前解析失败不算异常。
    pub expected_pending: bool,
}

/// SaaS 加速地址组自动测试结果。
#[derive(Debug, Clone, Serialize)]
pub struct AddressTestResult {
    pub ok: bool,
    pub checked_at: DateTime<Utc>,
    pub items: Vec<AddressTestItem>,
    pub warnings: Vec<String>,
    pub suggested_preferred_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasIssue {
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
}
impl SaasIssue {
    pub fn blocking(code: &str, message: impl Into<String>, hint: Option<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            hint,
        }
    }

    pub fn warning(code: &str, message: impl Into<String>, hint: Option<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            hint,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasPreflight {
    pub ok: bool,
    pub blocking: Vec<SaasIssue>,
    pub warnings: Vec<SaasIssue>,
    pub facts: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasPlanStep {
    pub id: String,
    pub title: String,
    pub resource_type: String,
    pub action: String,
    pub risk: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub depends_on: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasPlan {
    pub ok: bool,
    pub plan_hash: String,
    pub steps: Vec<SaasPlanStep>,
    pub warnings: Vec<SaasIssue>,
    /// A 模式下实际固化到计划中的 IP；前端可原样回传。
    pub resolved_input: SaasInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasResources {
    pub custom_hostname_id: Option<String>,
    pub fallback_origin: Option<String>,
    pub fallback_record_ids: Vec<String>,
    pub customer_record_ids: Vec<String>,
    pub acceleration_record_ids: Vec<String>,
    pub validation_record_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SaasRuntimeState {
    pub phase: String,
    pub job_id: String,
    pub resources: SaasResources,
    pub last_plan_hash: String,
    pub last_verified_at: Option<DateTime<Utc>>,
    pub last_refresh_at: Option<DateTime<Utc>>,
    pub interrupted: bool,
    pub last_error: Option<String>,
    pub verification: Option<SaasVerification>,
    pub refresh_failures: u32,
}

impl Default for SaasRuntimeState {
    fn default() -> Self {
        Self {
            phase: "draft".to_string(),
            job_id: String::new(),
            resources: SaasResources::default(),
            last_plan_hash: String::new(),
            last_verified_at: None,
            last_refresh_at: None,
            interrupted: false,
            last_error: None,
            verification: None,
            refresh_failures: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CustomHostnameSnapshot {
    pub id: String,
    pub hostname: String,
    pub status: String,
    pub ssl_status: String,
    pub method: String,
    pub expires_on: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FallbackOriginSnapshot {
    pub origin: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasSnapshot {
    pub fallback_records: Vec<RecordSnapshot>,
    pub customer_records: Vec<RecordSnapshot>,
    pub acceleration_records: Vec<RecordSnapshot>,
    pub validation_records: Vec<RecordSnapshot>,
    pub custom_hostname: Option<CustomHostnameSnapshot>,
    pub fallback_origin: Option<FallbackOriginSnapshot>,
    pub tunnel_ingress: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasStepResult {
    pub id: String,
    pub title: String,
    pub status: String,
    pub message: String,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SaasChange {
    pub id: String,
    pub action: String,
    pub status: String,
    pub phase: String,
    pub operator: String,
    pub trigger: String,
    pub plan_hash: Option<String>,
    pub before: SaasSnapshot,
    pub after: SaasSnapshot,
    pub steps: Vec<SaasStepResult>,
    pub message: String,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub rolled_back: bool,
    pub can_delete_custom_hostname: bool,
}

impl Default for SaasChange {
    fn default() -> Self {
        Self {
            id: String::new(),
            action: String::new(),
            status: String::new(),
            phase: String::new(),
            operator: String::new(),
            trigger: String::new(),
            plan_hash: None,
            before: SaasSnapshot::default(),
            after: SaasSnapshot::default(),
            steps: Vec::new(),
            message: String::new(),
            created_at: Utc::now(),
            finished_at: None,
            rolled_back: false,
            can_delete_custom_hostname: false,
        }
    }
}

impl SaasChange {
    /// 对外返回的审计记录：隐藏 TXT 验证值，避免诊断 JSON / 历史接口泄露证书验证材料。
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        redact_snapshot(&mut out.before);
        redact_snapshot(&mut out.after);
        out
    }
}

fn redact_snapshot(snapshot: &mut SaasSnapshot) {
    for records in [
        &mut snapshot.fallback_records,
        &mut snapshot.customer_records,
        &mut snapshot.acceleration_records,
        &mut snapshot.validation_records,
    ] {
        for record in records {
            if record.kind().eq_ignore_ascii_case("TXT") {
                record.content = "***".to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloudflare_dns::records::RecordSnapshot;

    #[test]
    fn sanitized_change_hides_certificate_txt_values() {
        let mut change = SaasChange {
            action: "provision".to_string(),
            ..SaasChange::default()
        };
        change.before.validation_records.push(RecordSnapshot {
            id: "1".to_string(),
            name: "_cf-custom-hostname.oes.example.com".to_string(),
            content: "secret-ownership-token".to_string(),
            proxied: false,
            ttl: 300,
            record_type: "TXT".to_string(),
            comment: None,
        });
        let sanitized = change.sanitized();
        assert_eq!(sanitized.before.validation_records[0].content, "***");
        assert_eq!(
            change.before.validation_records[0].content,
            "secret-ownership-token"
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DnsVerification {
    pub ok: bool,
    pub public_cname_chain: Vec<String>,
    pub acceleration_ips: Vec<String>,
    pub expected_target: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TlsVerification {
    pub ok: bool,
    pub ip: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HttpVerification {
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: Option<i64>,
    pub server: Option<String>,
    pub cf_ray: Option<String>,
    pub body_preview: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CloudflareVerification {
    pub ok: bool,
    pub custom_hostname_status: Option<String>,
    pub ssl_status: Option<String>,
    pub fallback_origin_status: Option<String>,
    pub ssl_expires_on: Option<DateTime<Utc>>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TunnelVerification {
    pub ok: bool,
    pub running: bool,
    pub healthy: bool,
    pub connections: usize,
    pub metrics_ready_connections: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasVerification {
    pub ok: bool,
    pub checked_at: Option<DateTime<Utc>>,
    pub dns: DnsVerification,
    pub tls: TlsVerification,
    pub http: HttpVerification,
    pub cloudflare: CloudflareVerification,
    pub tunnel: TunnelVerification,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasRefreshResult {
    pub ok: bool,
    pub changed: usize,
    pub message: String,
    pub refreshed_at: Option<DateTime<Utc>>,
    pub verification: Option<SaasVerification>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SaasHealth {
    pub ok: bool,
    pub dns_ok: bool,
    pub custom_hostname_ok: bool,
    pub tunnel_ok: bool,
    pub messages: Vec<String>,
}
