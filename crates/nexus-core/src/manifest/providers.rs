use crate::types::{DriverUri, DurationSpec, NamedMap, SchemaVersion, VaultUri};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Top-level `providers.toml` manifest declaring external storage, workers, provisioners, and serverless APIs.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProvidersManifest {
    #[serde(default)]
    pub schema_version: SchemaVersion,

    /// Map of named offload providers keyed by provider ID (referenced as `provider.<id>`).
    pub provider: NamedMap<Provider>,
}

/// Unit pricing metadata used by the real-time spend ledger to enforce hard monthly budgets.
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

/// Offload role advertised by a remote `nexus-worker` node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkerCapability {
    HttpEdge,
    MediaTranscodeCpu,
    MediaTranscodeGpu,
    ComputeBurst,
    StorageRelay,
}

/// Discriminated union of supported offload provider types.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Provider {
    S3(S3Provider),
    NexusWorker(NexusWorkerProvider),
    Provisioner(ProvisionerProvider),
    Serverless(ServerlessProvider),
}

/// Zero-code S3-compatible object storage provider (Cloudflare R2, Backblaze B2, AWS S3, MinIO).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct S3Provider {
    /// HTTPS endpoint URL of the S3-compatible service.
    pub endpoint: String,
    /// Bucket region (use `"auto"` for Cloudflare R2).
    #[serde(default = "default_region")]
    pub region: String,
    /// Encrypted Nexus Vault credential URI.
    pub credentials: VaultUri,
    /// Use path-style bucket URLs instead of virtual-hosted-style URLs.
    #[serde(default)]
    pub force_path_style: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingSpec>,
}

fn default_region() -> String {
    "auto".to_string()
}

/// Pre-existing VPS, dedicated server, or GPU host running the standalone `nexus-worker` binary.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NexusWorkerProvider {
    /// Unique mTLS tunnel identity registered by the remote `nexus-worker` agent.
    pub tunnel_id: String,
    /// Offload capabilities enabled on this remote worker.
    pub capabilities: Vec<WorkerCapability>,
    /// Logical region tag used for latency/geo-aware routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingSpec>,
}

/// Ephemeral scale-to-zero cloud VM/GPU pool managed via a WASM or gRPC provisioner driver.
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
    /// Driver-specific configuration table (validated against the plugin's exported schema).
    #[serde(default)]
    pub config: BTreeMap<String, serde_json::Value>,
}

fn default_deadman_timeout() -> u32 {
    600
}

/// Serverless compute or managed API offload provider (AWS Lambda, Cloudflare Workers/Stream, Modal, RunPod).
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
    /// Adapter-specific configuration table (validated against the plugin's exported schema).
    #[serde(default)]
    pub config: BTreeMap<String, serde_json::Value>,
}

fn default_cold_start_ms() -> u32 {
    500
}
