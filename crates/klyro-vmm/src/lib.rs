pub mod cloud_hypervisor;
pub mod cloud_init;
mod iso9660;
pub mod qemu;
pub mod storage;

use klyro_core::manifest::{VmWorkload, VmmKind};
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

/// Resolves a workload mount source (`host://...` or `offload.<id>`) to its host filesystem path.
pub fn resolve_host_mount_path(source: &str) -> String {
    if let Some(offload_id) = source.strip_prefix("offload.") {
        format!("/run/klyro/fuse/{offload_id}")
    } else if let Some(p) = source.strip_prefix("host://") {
        p.to_string()
    } else {
        source.to_string()
    }
}

/// Derives the stable VirtFS / VirtIO-FS mount tag shared between the hypervisor and guest OS.
pub fn vm_mount_tag(vmm: VmmKind, idx: usize, guest_path: &str) -> String {
    match vmm {
        VmmKind::Qemu => format!("klyro_{idx}"),
        VmmKind::CloudHypervisor => {
            let slug = guest_path.trim_start_matches('/').replace('/', "_");
            if slug.is_empty() {
                format!("klyro_{idx}")
            } else {
                slug
            }
        }
    }
}

/// Derives a stable locally-administered unicast MAC address (`52:54:00:..`) from a workload ID.
pub fn deterministic_mac(id: &str) -> String {
    deterministic_mac_indexed(id, 0)
}

/// Derives a deterministic unicast MAC for NIC `nic_index` (index 0 matches `deterministic_mac(id)`).
pub fn deterministic_mac_indexed(id: &str, nic_index: usize) -> String {
    let key = if nic_index == 0 {
        id.to_string()
    } else {
        format!("{id}#nic{nic_index}")
    };
    let mut hash = 0x811c_9dc5_u32;
    for b in key.as_bytes() {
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
        self.plan_launch_with_nics(id, spec, tap_name, &[])
    }

    pub fn plan_launch_with_nics(
        &self,
        id: &str,
        spec: &VmWorkload,
        tap_name: &str,
        extra_taps: &[String],
    ) -> Result<LaunchPlan, VmmError> {
        match spec.vmm {
            VmmKind::CloudHypervisor => cloud_hypervisor::plan_cloud_hypervisor(
                id,
                spec,
                tap_name,
                extra_taps,
                &self.run_dir,
                &self.images_dir,
            ),
            VmmKind::Qemu => qemu::plan_qemu(
                id,
                spec,
                tap_name,
                extra_taps,
                &self.run_dir,
                &self.images_dir,
            ),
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
    use klyro_core::manifest::{DiskBus, Resources, VmDisk};
    use klyro_core::types::{ByteSize, Identifier, MountMap, NetworkRef};

    fn sample_vm(vmm: VmmKind) -> VmWorkload {
        VmWorkload {
            vmm,
            image: "debian-12-cloud".into(),
            cloud_init: None,
            network: NetworkRef::parse("sdn.default").unwrap(),
            extra_networks: Vec::new(),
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
            start_on_boot: false,
            target_node: None,
        }
    }

    #[test]
    fn cloud_hypervisor_plan_wires_ublk_disk_and_vfio() {
        let driver = DualVmmDriver::new("/run/klyro/vmm", "/var/lib/klyro/images");
        let plan = driver
            .plan_launch("analytics_vm", &sample_vm(VmmKind::CloudHypervisor), "nxtap0")
            .unwrap();
        assert_eq!(plan.binary, "cloud-hypervisor");
        assert!(plan.args.iter().any(|a| a == "path=/dev/klyro-ublk/vm_archive_disk"));
        assert!(plan.args.iter().any(|a| a == "path=/sys/bus/pci/devices/0000:01:00.0"));
    }

    #[test]
    fn qemu_plan_wires_kvm_qmp_and_vfio() {
        let driver = DualVmmDriver::new("/run/klyro/vmm", "/var/lib/klyro/images");
        let plan = driver
            .plan_launch("win11_vm", &sample_vm(VmmKind::Qemu), "nxtap1")
            .unwrap();
        assert_eq!(plan.binary, "qemu-system-x86_64");
        assert!(plan.args.iter().any(|a| a == "q35,accel=kvm"));
        assert!(plan.args.iter().any(|a| a == "virtio"));
        assert!(plan.args.iter().any(|a| a == "usb-tablet"));
        assert!(plan.args.iter().any(|a| a.starts_with("unix:") && a.ends_with(".vnc.sock")));
        assert!(plan.args.iter().any(|a| a == "vfio-pci,host=0000:01:00.0"));
        assert!(plan.args.iter().any(|a| a.contains("/dev/klyro-ublk/vm_archive_disk")));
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
            "/dev/klyro-ublk/archive"
        );
    }

    #[test]
    fn generates_valid_joliet_nocloud_cidata_iso() {
        let dir = std::env::temp_dir().join("klyro-cidata-test");
        let iso_path = dir.join("vm1-cidata.iso");
        let cfg = cloud_init::CloudInitConfig {
            enabled: true,
            hostname: "web-01".into(),
            username: "hazel".into(),
            password: "testpassword123".into(),
            ssh_pwauth: true,
            ssh_authorized_keys: vec!["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItest hazel@laptop".into()],
            packages: vec!["curl".into(), "htop".into()],
            runcmd: vec!["echo hello > /tmp/klyro-init".into()],
            timezone: "UTC".into(),
            use_dhcp: false,
            nameservers: vec!["1.1.1.1".into()],
            custom_user_data: String::new(),
            guest_mounts: vec![cloud_init::CloudInitMount {
                tag: "mnt_shared".into(),
                guest_path: "/mnt/shared".into(),
                fs_type: "virtiofs".into(),
                options: "nofail".into(),
            }],
        };
        let net = cloud_init::CloudInitNet {
            mac_address: deterministic_mac("web_01"),
            ip: std::net::Ipv4Addr::new(10, 88, 0, 2),
            prefix_len: 24,
            gateway: std::net::Ipv4Addr::new(10, 88, 0, 1),
            search_domains: vec!["klyro".into(), "vm.klyro".into()],
            extra_nics: vec![cloud_init::CloudInitExtraNic {
                mac_address: deterministic_mac_indexed("web_01", 1),
                ip: std::net::Ipv4Addr::new(10, 42, 20, 2),
                prefix_len: 24,
            }],
        };
        cloud_init::write_nocloud_seed_iso(&iso_path, "web_01", &cfg, &net).unwrap();
        let bytes = std::fs::read(&iso_path).unwrap();
        // Primary Volume Descriptor at sector 16 (32768)
        assert_eq!(&bytes[16 * 2048 + 1..16 * 2048 + 6], b"CD001");
        assert_eq!(&bytes[16 * 2048 + 40..16 * 2048 + 46], b"cidata");
        // Joliet Supplementary Volume Descriptor at sector 17
        assert_eq!(bytes[17 * 2048], 0x02);
        assert_eq!(&bytes[17 * 2048 + 88..17 * 2048 + 91], &[0x25, 0x2F, 0x45]);
        // Payload contains #cloud-config and user
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("#cloud-config"));
        assert!(text.contains("hazel"));
        assert!(text.contains("10.88.0.2/24"));
        assert!(text.contains("klyro1:"));
        assert!(text.contains("10.42.20.2/24"));
        assert!(text.contains("bootcmd:"));
        assert!(text.contains("mount -t virtiofs"));
        assert!(text.contains("/mnt/shared"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
