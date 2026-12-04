use crate::types::{
    ByteSize, DriverUri, DurationSpec, Hostname, Identifier, NamedMap, OffloadRef, ProviderRef,
    SchemaVersion,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OffloadsManifest {
    #[serde(default)]
    pub schema_version: SchemaVersion,
    pub offload: NamedMap<OffloadRoute>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvictionPolicy {
    #[default]
    Lru,
    Lfu,
    Fifo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WriteMode {
    #[default]
    WriteBack,
    WriteThrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Compression {
    #[default]
    Zstd,
    Lz4,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HwAccel {
    #[default]
    Auto,
    Nvenc,
    Vaapi,
    Qsv,
    Cpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    #[default]
    AcmeAuto,
    Manual,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WafProfile {
    Off,
    #[default]
    Basic,
    Strict,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CachePolicy {
    pub local_pool: Identifier,
    pub max_size: ByteSize,
    #[serde(default)]
    pub eviction: EvictionPolicy,
    #[serde(default)]
    pub write_mode: WriteMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoutingMode {
    Pin,
    Failover,
    Spillover,
    Tier,
    LowestLatency,
    LowestCost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BudgetExceededAction {
    #[default]
    FallbackLocal,
    Throttle,
    Reject,
    AlertOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoutingPolicy {
    pub mode: RoutingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<ProviderRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary: Option<ProviderRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backends: Option<Vec<ProviderRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hot_backend: Option<ProviderRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold_backend: Option<ProviderRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spillover_when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_plugin: Option<DriverUri>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_egress_gb_month: Option<f64>,
    #[serde(default)]
    pub on_budget_exceeded: BudgetExceededAction,
}

impl RoutingPolicy {
    pub fn referenced_backends(&self) -> impl Iterator<Item = &ProviderRef> {
        [
            self.primary.as_ref(),
            self.secondary.as_ref(),
            self.hot_backend.as_ref(),
            self.cold_backend.as_ref(),
        ]
        .into_iter()
        .flatten()
        .chain(self.backends.iter().flatten())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "engine", rename_all = "snake_case")]
pub enum OffloadRoute {
    S3(S3Offload),
    StorageBlock(StorageBlockOffload),
    StorageFile(StorageFileOffload),
    Media(MediaOffload),
    HttpEdge(HttpEdgeOffload),
}

impl OffloadRoute {
    pub fn engine_name(&self) -> &'static str {
        match self {
            Self::S3(_) => "s3",
            Self::StorageBlock(_) => "storage_block",
            Self::StorageFile(_) => "storage_file",
            Self::Media(_) => "media",
            Self::HttpEdge(_) => "http_edge",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_chunk_size() -> ByteSize {
    ByteSize::parse("4MiB").expect("valid default chunk size")
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct S3Offload {
    pub listen_host: Hostname,
    pub bucket: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    #[serde(default = "default_true")]
    pub client_encryption: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<CachePolicy>,
    pub policy: RoutingPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StorageBlockOffload {
    pub logical_size: ByteSize,
    #[serde(default = "default_chunk_size")]
    pub chunk_size: ByteSize,
    #[serde(default)]
    pub compression: Compression,
    #[serde(default = "default_true")]
    pub client_encryption: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_interval: Option<DurationSpec>,
    pub cache: CachePolicy,
    pub policy: RoutingPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StorageFileOffload {
    #[serde(default = "default_chunk_size")]
    pub chunk_size: ByteSize,
    #[serde(default)]
    pub compression: Compression,
    #[serde(default = "default_true")]
    pub client_encryption: bool,
    pub cache: CachePolicy,
    pub policy: RoutingPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaOffload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_rtmp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_srt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_whip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_http: Option<String>,
    #[serde(default = "default_true")]
    pub enable_ffmpeg_shim: bool,
    #[serde(default)]
    pub hw_accel: HwAccel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_storage: Option<OffloadRef>,
    pub policy: RoutingPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EdgeUpstream {
    pub domain: Hostname,
    #[serde(default = "default_root_path")]
    pub path_prefix: String,
    pub target: String,
    #[serde(default = "default_true")]
    pub preserve_host: bool,
}

fn default_root_path() -> String {
    "/".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HttpEdgeOffload {
    pub edge_providers: Vec<ProviderRef>,
    pub domains: Vec<Hostname>,
    #[serde(default)]
    pub tls: TlsMode,
    #[serde(default)]
    pub waf: WafProfile,
    #[serde(default)]
    pub cache_paths: Vec<String>,
    pub upstreams: Vec<EdgeUpstream>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<RoutingPolicy>,
}
