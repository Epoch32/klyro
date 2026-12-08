use crate::types::{
    ByteSize, Hostname, Identifier, MountMap, NamedMap, NetworkRef, OffloadRef, SchemaVersion,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkloadsManifest {
    #[serde(default)]
    pub schema_version: SchemaVersion,
    pub workload: NamedMap<Workload>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VmmKind {
    #[default]
    CloudHypervisor,
    Qemu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MountMode {
    #[default]
    Rw,
    Ro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiskBus {
    #[default]
    VirtioBlk,
    Scsi,
    Nvme,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestartPolicy {
    Always,
    #[default]
    UnlessStopped,
    OnFailure,
    No,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum K8sStorageCsi {
    #[default]
    #[serde(rename = "klyro-csi")]
    KlyroCsi,
    #[serde(rename = "none")]
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    pub vcpus: u32,
    pub memory: ByteSize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    #[serde(default)]
    pub pci_passthrough: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MountSpec {
    pub source: String,
    #[serde(default)]
    pub mode: MountMode,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OffloadHooks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg_shim: Option<OffloadRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_env_inject: Option<OffloadRef>,
}

impl OffloadHooks {
    /// Returns environment variables injected into containers/guests for enabled offload hooks.
    pub fn env_vars(&self) -> Vec<(&'static str, String)> {
        let mut vars = Vec::new();
        if let Some(ffmpeg) = &self.ffmpeg_shim {
            vars.push(("KLYRO_FFMPEG_ROUTE", ffmpeg.offload_id().to_string()));
        }
        if let Some(s3) = &self.s3_env_inject {
            vars.push(("AWS_ENDPOINT_URL", "http://s3.offload.klyro".into()));
            vars.push(("KLYRO_S3_ROUTE", s3.offload_id().to_string()));
        }
        vars
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VmDisk {
    pub name: Identifier,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<ByteSize>,
    #[serde(default)]
    pub bus: DiskBus,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct K8sNodeSpec {
    pub vcpus: u32,
    pub memory: ByteSize,
    pub disk: ByteSize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Workload {
    Vm(VmWorkload),
    Lxc(LxcWorkload),
    Oci(OciWorkload),
    Kubernetes(KubernetesWorkload),
}

impl Workload {
    pub fn dns_name(&self) -> Option<&Hostname> {
        match self {
            Self::Vm(v) => v.dns_name.as_ref(),
            Self::Lxc(v) => v.dns_name.as_ref(),
            Self::Oci(v) => v.dns_name.as_ref(),
            Self::Kubernetes(_) => None,
        }
    }

    pub fn network(&self) -> &NetworkRef {
        match self {
            Self::Vm(v) => &v.network,
            Self::Lxc(v) => &v.network,
            Self::Oci(v) => &v.network,
            Self::Kubernetes(v) => &v.network,
        }
    }

    pub fn start_on_boot(&self) -> bool {
        match self {
            Self::Vm(v) => v.start_on_boot,
            Self::Lxc(v) => v.start_on_boot,
            Self::Oci(v) => v.start_on_boot,
            Self::Kubernetes(_) => false,
        }
    }

    pub fn extra_networks(&self) -> &[NetworkRef] {
        match self {
            Self::Vm(v) => &v.extra_networks,
            Self::Lxc(v) => &v.extra_networks,
            Self::Oci(_) | Self::Kubernetes(_) => &[],
        }
    }

    pub fn target_node(&self) -> Option<u64> {
        match self {
            Self::Vm(v) => v.target_node,
            Self::Lxc(v) => v.target_node,
            Self::Oci(v) => v.target_node,
            Self::Kubernetes(_) => None,
        }
    }

    pub fn set_target_node(&mut self, node: Option<u64>) {
        match self {
            Self::Vm(v) => v.target_node = node,
            Self::Lxc(v) => v.target_node = node,
            Self::Oci(v) => v.target_node = node,
            Self::Kubernetes(_) => {}
        }
    }

    pub fn pci_passthrough(&self) -> &[String] {
        match self {
            Self::Vm(v) => &v.resources.pci_passthrough,
            Self::Lxc(v) => &v.resources.pci_passthrough,
            Self::Oci(v) => &v.resources.pci_passthrough,
            Self::Kubernetes(_) => &[],
        }
    }
}


fn default_one() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VmWorkload {
    #[serde(default)]
    pub vmm: VmmKind,
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_init: Option<BTreeMap<String, serde_json::Value>>,
    pub network: NetworkRef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_networks: Vec<NetworkRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_name: Option<Hostname>,
    pub resources: Resources,
    #[serde(default)]
    pub disks: Vec<VmDisk>,
    #[serde(default)]
    pub mounts: MountMap<MountSpec>,
    #[serde(default)]
    pub offload_hooks: OffloadHooks,
    #[serde(default)]
    pub start_on_boot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LxcWorkload {
    pub template: String,
    #[serde(default = "crate::default_true")]
    pub unprivileged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rootfs_size: Option<ByteSize>,
    pub network: NetworkRef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_networks: Vec<NetworkRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_name: Option<Hostname>,
    pub resources: Resources,
    #[serde(default)]
    pub mounts: MountMap<MountSpec>,
    #[serde(default)]
    pub offload_hooks: OffloadHooks,
    #[serde(default)]
    pub start_on_boot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OciWorkload {
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub restart: RestartPolicy,
    pub network: NetworkRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_name: Option<Hostname>,
    pub resources: Resources,
    #[serde(default)]
    pub mounts: MountMap<MountSpec>,
    #[serde(default)]
    pub offload_hooks: OffloadHooks,
    #[serde(default)]
    pub start_on_boot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KubernetesWorkload {
    pub k8s_version: String,
    #[serde(default)]
    pub vmm: VmmKind,
    #[serde(default = "default_one")]
    pub control_plane_nodes: u32,
    pub worker_nodes: u32,
    pub node_spec: K8sNodeSpec,
    pub network: NetworkRef,
    #[serde(default)]
    pub storage_csi: K8sStorageCsi,
    #[serde(default = "crate::default_true")]
    pub inject_offload_dns: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_offload: Option<OffloadRef>,
}
