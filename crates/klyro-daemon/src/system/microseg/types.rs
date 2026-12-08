//! Types and persisted state for Learning-Mode Zero-Trust Microsegmentation.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MicrosegMode {
    #[default]
    Off,
    Learning,
    Audit,
    Enforce,
}

impl MicrosegMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Learning => "learning",
            Self::Audit => "audit",
            Self::Enforce => "enforce",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowStatus {
    Observed,
    Allowed,
    Unexpected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservedFlow {
    pub id: String,
    pub src_workload: String,
    pub dst_workload: String,
    pub protocol: String,
    pub dst_port: u16,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub hits: u64,
    pub bytes: u64,
    pub status: FlowStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicrosegPolicyRule {
    pub id: String,
    /// Source workload ID or `"*"` for any managed workload.
    pub src_workload: String,
    /// Destination workload ID or `"*"` for any managed workload.
    pub dst_workload: String,
    /// `"tcp"` | `"udp"` | `"both"` | `"icmp"`
    pub protocol: String,
    /// `0` means any port.
    pub dst_port: u16,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub learned: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicrosegViolation {
    pub id: String,
    pub ts_ms: u64,
    pub src_workload: String,
    pub dst_workload: String,
    pub protocol: String,
    pub dst_port: u16,
    pub action_taken: String, // "audited" | "blocked"
    #[serde(default)]
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadEndpoint {
    pub workload_id: String,
    pub ip: String,
    pub quarantined: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicrosegConfig {
    #[serde(default)]
    pub mode: MicrosegMode,
    #[serde(default = "klyro_core::default_true")]
    pub alert_on_violation: bool,
    #[serde(default = "klyro_core::default_true")]
    pub allow_host_management: bool,
    #[serde(default)]
    pub rules: Vec<MicrosegPolicyRule>,
    #[serde(default)]
    pub quarantined: Vec<String>,
    #[serde(default)]
    pub observed: Vec<ObservedFlow>,
    #[serde(default)]
    pub violations: Vec<MicrosegViolation>,
}

impl Default for MicrosegConfig {
    fn default() -> Self {
        Self {
            mode: MicrosegMode::Off,
            alert_on_violation: true,
            allow_host_management: true,
            rules: Vec::new(),
            quarantined: Vec::new(),
            observed: Vec::new(),
            violations: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MicrosegStats {
    pub total_endpoints: usize,
    pub allowed_rules: usize,
    pub observed_flows: usize,
    pub active_violations: usize,
    pub quarantined_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MicrosegOverview {
    pub config: MicrosegConfig,
    pub endpoints: Vec<WorkloadEndpoint>,
    pub stats: MicrosegStats,
    pub nft_installed: bool,
    pub applied: bool,
    pub last_error: Option<String>,
    pub nft_preview: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddMicrosegRuleRequest {
    pub src_workload: String,
    pub dst_workload: String,
    #[serde(default = "default_tcp")]
    pub protocol: String,
    #[serde(default)]
    pub dst_port: u16,
    #[serde(default)]
    pub comment: String,
}

fn default_tcp() -> String {
    "tcp".into()
}
