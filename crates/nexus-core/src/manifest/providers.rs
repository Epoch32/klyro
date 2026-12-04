use crate::types::{DriverUri, DurationSpec, NamedMap, SchemaVersion, VaultUri};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProvidersManifest {
    #[serde(default)]
    pub schema_version: SchemaVersion,
    pub provider: NamedMap<Provider>,
}

/// Unit pricing metadata used by the spend ledger to enforce monthly budgets.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PricingSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_monthly_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_per_hour_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_per_second_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_per_gb_month_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_per_gb_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_included_tb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_a_per_million_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_b_per_million_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkerCapability {
    HttpEdge,
    MediaTranscodeCpu,
    MediaTranscodeGpu,
    ComputeBurst,
    StorageRelay,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provider {
    S3(S3Provider),
    NexusWorker(NexusWorkerProvider),
    Provisioner(ProvisionerProvider),
    Serverless(ServerlessProvider),
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct S3Provider {
    pub endpoint: String,
    #[serde(default = "default_region")]
    pub region: String,
    pub credentials: VaultUri,
    #[serde(default)]
    pub force_path_style: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingSpec>,
}

fn default_region() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NexusWorkerProvider {
    pub tunnel_id: String,
    pub capabilities: Vec<WorkerCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProvisionerProvider {
    pub driver: DriverUri,
    pub credentials: VaultUri,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default)]
    pub min_nodes: u32,
    pub max_nodes: u32,
    pub idle_shutdown_seconds: u32,
    #[serde(default = "default_deadman_timeout")]
    pub deadman_timeout_seconds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_bootstrap: Option<String>,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingSpec>,
    #[serde(default)]
    pub config: BTreeMap<String, serde_json::Value>,
}

fn default_deadman_timeout() -> u32 {
    600
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServerlessProvider {
    pub driver: DriverUri,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    pub credentials: VaultUri,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<DurationSpec>,
    #[serde(default = "default_cold_start_ms")]
    pub cold_start_ms: u32,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingSpec>,
    #[serde(default)]
    pub config: BTreeMap<String, serde_json::Value>,
}

fn default_cold_start_ms() -> u32 {
    500
}
