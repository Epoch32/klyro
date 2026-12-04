pub mod cloud_hypervisor;
pub mod qemu;
pub mod storage;

use nexus_core::manifest::{VmWorkload, VmmKind};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VmmError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid disk source '{0}'")]
    InvalidDiskSource(String),
}

/// Concrete hypervisor process launch specification ready to inspect or spawn.
#[derive(Debug, Clone)]
pub struct LaunchPlan {
    pub binary: String,
    pub args: Vec<String>,
    pub control_socket: PathBuf,
    pub tap_name: String,
}

/// Derives a stable locally-administered unicast MAC address (`52:54:00:..`) from a workload ID.
pub fn deterministic_mac(id: &str) -> String {
    let mut hash = 0x811c_9dc5_u32;
    for b in id.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let bytes = hash.to_be_bytes();
    format!("52:54:00:{:02x}:{:02x}:{:02x}", bytes[0], bytes[1], bytes[2])
}

/// Unified Dual-VMM planner dispatching to Rust Cloud Hypervisor or QEMU/KVM.
pub struct DualVmmDriver {
    pub run_dir: PathBuf,
    pub images_dir: String,
}

impl DualVmmDriver {
    pub fn new(run_dir: impl Into<PathBuf>, images_dir: impl Into<String>) -> Self {
        Self {
            run_dir: run_dir.into(),
            images_dir: images_dir.into(),
        }
    }

    pub fn plan_launch(
        &self,
        id: &str,
        spec: &VmWorkload,
        tap_name: &str,
    ) -> Result<LaunchPlan, VmmError> {
        match spec.vmm {
            VmmKind::CloudHypervisor => {
                cloud_hypervisor::plan_cloud_hypervisor(id, spec, tap_name, &self.run_dir, &self.images_dir)
            }
            VmmKind::Qemu => qemu::plan_qemu(id, spec, tap_name, &self.run_dir, &self.images_dir),
        }
    }

    pub async fn spawn(&self, plan: &LaunchPlan) -> Result<tokio::process::Child, VmmError> {
        if let Some(parent) = plan.control_socket.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(tokio::process::Command::new(&plan.binary)
            .args(&plan.args)
            .spawn()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::manifest::{DiskBus, Resources, VmDisk};
    use nexus_core::types::{ByteSize, Identifier, MountMap, NetworkRef};

    fn sample_vm(vmm: VmmKind) -> VmWorkload {
        VmWorkload {
            vmm,
            image: "debian-12-cloud".into(),
            cloud_init: None,
            network: NetworkRef::parse("sdn.default").unwrap(),
            dns_name: None,
            resources: Resources {
                vcpus: 4,
                memory: ByteSize::parse("8GiB").unwrap(),
                gpu: None,
                pci_passthrough: vec!["0000:01:00.0".into()],
            },
            disks: vec![VmDisk {
                name: Identifier::parse("archive").unwrap(),
                source: "offload.vm_archive_disk".into(),
                size: None,
                bus: DiskBus::VirtioBlk,
            }],
            mounts: MountMap::default(),
            offload_hooks: Default::default(),
        }
    }

    #[test]
    fn cloud_hypervisor_plan_wires_ublk_disk_and_vfio() {
        let driver = DualVmmDriver::new("/run/nexus/vmm", "/var/lib/nexus/images");
        let plan = driver
            .plan_launch("analytics_vm", &sample_vm(VmmKind::CloudHypervisor), "nxtap0")
            .unwrap();
        assert_eq!(plan.binary, "cloud-hypervisor");
        assert!(plan.args.iter().any(|a| a == "path=/dev/nexus-ublk/vm_archive_disk"));
        assert!(plan.args.iter().any(|a| a == "path=/sys/bus/pci/devices/0000:01:00.0"));
    }

    #[test]
    fn qemu_plan_wires_kvm_qmp_and_vfio() {
        let driver = DualVmmDriver::new("/run/nexus/vmm", "/var/lib/nexus/images");
        let plan = driver
            .plan_launch("win11_vm", &sample_vm(VmmKind::Qemu), "nxtap1")
            .unwrap();
        assert_eq!(plan.binary, "qemu-system-x86_64");
        assert!(plan.args.iter().any(|a| a == "q35,accel=kvm"));
        assert!(plan.args.iter().any(|a| a == "vfio-pci,host=0000:01:00.0"));
        assert!(plan.args.iter().any(|a| a.contains("/dev/nexus-ublk/vm_archive_disk")));
    }

    #[test]
    fn storage_resolver_handles_zfs_lvm_and_offload() {
        assert_eq!(
            storage::resolve_disk_source("zfs://tank/vm0", "/img").unwrap(),
            "/dev/zvol/tank/vm0"
        );
        assert_eq!(
            storage::resolve_disk_source("lvm://vg0/lv0", "/img").unwrap(),
            "/dev/vg0/lv0"
        );
        assert_eq!(
            storage::resolve_disk_source("offload.archive", "/img").unwrap(),
            "/dev/nexus-ublk/archive"
        );
    }
}
