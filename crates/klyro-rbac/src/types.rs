use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Coarse role mirrored from `klyro_auth::Role` so `klyro-rbac` stays free of HTTP/Axum deps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LegacyRole {
    #[default]
    Viewer,
    Operator,
    Admin,
}

impl LegacyRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Principal {
    User(String),
    Group(String),
    Token(String),
    AnyAuthenticated,
}

impl Principal {
    pub fn matches_subject(&self, s: &Subject) -> bool {
        match self {
            Self::User(u) => u.eq_ignore_ascii_case(&s.username),
            Self::Group(g) => s.groups.iter().any(|sg| sg.eq_ignore_ascii_case(g)),
            Self::Token(t) => s
                .token_id
                .as_deref()
                .is_some_and(|tid| tid.eq_ignore_ascii_case(t)),
            Self::AnyAuthenticated => true,
        }
    }

    pub fn display(&self) -> String {
        match self {
            Self::User(u) => format!("user:{u}"),
            Self::Group(g) => format!("group:{g}"),
            Self::Token(t) => format!("token:{t}"),
            Self::AnyAuthenticated => "any:authenticated".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Workload,
    Database,
    Route,
    Secret,
    Storage,
    Game,
    Function,
    Host,
    Project,
    Rbac,
    #[default]
    Any,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workload => "workload",
            Self::Database => "database",
            Self::Route => "route",
            Self::Secret => "secret",
            Self::Storage => "storage",
            Self::Game => "game",
            Self::Function => "function",
            Self::Host => "host",
            Self::Project => "project",
            Self::Rbac => "rbac",
            Self::Any => "any",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Global,
    Project {
        project_id: String,
    },
    Resource {
        resource_kind: ResourceKind,
        resource_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TimeGateMode {
    #[default]
    AllowDuring,
    DenyDuring,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleWindow {
    /// 0 = Sunday ..= 6 = Saturday. Empty means every day.
    #[serde(default)]
    pub days_of_week: Vec<u8>,
    /// Minutes since midnight (0..1440).
    pub start_minute: u16,
    /// Minutes since midnight (1..=1440). If `< start_minute`, wraps past midnight.
    pub end_minute: u16,
    /// Offset from UTC in minutes (e.g. -480 for PST, 0 for UTC).
    #[serde(default)]
    pub tz_offset_minutes: i16,
    #[serde(default)]
    pub mode: TimeGateMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TimeGate {
    #[serde(default)]
    pub not_before_ms: Option<u64>,
    #[serde(default)]
    pub expires_at_ms: Option<u64>,
    #[serde(default)]
    pub schedule: Option<ScheduleWindow>,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionDef {
    pub id: String,
    pub domain: String,
    pub action: String,
    pub risk: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceQuota {
    #[serde(default = "default_max_cpus")]
    pub max_cpus: u32,
    #[serde(default = "default_max_mem")]
    pub max_mem_mib: u64,
    #[serde(default = "default_max_count")]
    pub max_workloads: u32,
    #[serde(default = "default_max_count")]
    pub max_databases: u32,
    #[serde(default)]
    pub max_monthly_offload_usd: Option<f64>,
}

fn default_max_cpus() -> u32 {
    32
}
fn default_max_mem() -> u64 {
    65536
}
fn default_max_count() -> u32 {
    50
}

impl Default for ResourceQuota {
    fn default() -> Self {
        Self {
            max_cpus: default_max_cpus(),
            max_mem_mib: default_max_mem(),
            max_workloads: default_max_count(),
            max_databases: default_max_count(),
            max_monthly_offload_usd: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectResources {
    #[serde(default)]
    pub workloads: Vec<String>,
    #[serde(default)]
    pub databases: Vec<String>,
    #[serde(default)]
    pub routes: Vec<String>,
    #[serde(default)]
    pub secret_prefixes: Vec<String>,
}

fn default_env() -> String {
    "shared".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_env")]
    pub environment: String,
    #[serde(default)]
    pub protected: bool,
    #[serde(default)]
    pub quota: ResourceQuota,
    #[serde(default)]
    pub resources: ProjectResources,
    #[serde(default)]
    pub default_time_gate: Option<TimeGate>,
    #[serde(default)]
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default)]
    pub max_delegation_depth: u8,
    #[serde(default)]
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleBinding {
    #[serde(default)]
    pub id: String,
    pub principal: Principal,
    pub role_id: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub time_gate: Option<TimeGate>,
    #[serde(default)]
    pub allowed_cidrs: Vec<String>,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationGrant {
    pub id: String,
    pub grantor: String,
    pub grantee: Principal,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub parent_delegation_id: Option<String>,
    #[serde(default)]
    pub depth: u8,
    #[serde(default = "default_max_depth")]
    pub max_depth: u8,
    pub expires_at_ms: u64,
    #[serde(default)]
    pub time_gate: Option<TimeGate>,
    #[serde(default)]
    pub allowed_cidrs: Vec<String>,
    #[serde(default)]
    pub max_uses: Option<u32>,
    #[serde(default)]
    pub uses_count: u32,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub revoked_by: Option<String>,
    #[serde(default)]
    pub revoked_at_ms: Option<u64>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub created_at_ms: u64,
}

fn default_max_depth() -> u8 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccessRequestStatus {
    #[default]
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessRequest {
    pub id: String,
    pub requester: String,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub scope: Scope,
    pub ttl_minutes: u64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub status: AccessRequestStatus,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub decided_at_ms: Option<u64>,
    #[serde(default)]
    pub decision_note: String,
    #[serde(default)]
    pub grant_id: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subject {
    pub username: String,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub legacy_role: LegacyRole,
    #[serde(default)]
    pub token_id: Option<String>,
    #[serde(default)]
    pub source_ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessCheckRequest {
    pub subject: Subject,
    pub permission: String,
    #[serde(default)]
    pub resource_kind: ResourceKind,
    #[serde(default)]
    pub resource_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub now_ms: Option<u64>,
    #[serde(default)]
    pub consume_use: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEntry {
    pub source: String,
    pub outcome: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decision {
    pub allowed: bool,
    pub effect: String,
    pub reason: String,
    pub matched_bindings: Vec<String>,
    pub matched_delegations: Vec<String>,
    pub denied_by: Option<String>,
    pub time_gate_blocked: bool,
    pub trace: Vec<TraceEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RbacAuditEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub decision: String,
    pub reason: String,
    #[serde(default)]
    pub source_ip: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RbacPolicyState {
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectRecord>,
    #[serde(default)]
    pub roles: BTreeMap<String, RoleDefinition>,
    #[serde(default)]
    pub bindings: Vec<RoleBinding>,
    #[serde(default)]
    pub delegations: Vec<DelegationGrant>,
    #[serde(default)]
    pub requests: Vec<AccessRequest>,
}
