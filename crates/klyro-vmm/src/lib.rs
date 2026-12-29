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
    klyro_core::util::resolve_host_mount_source(source, std::path::Path::new("/run/klyro/fuse"))
        .unwrap_or_else(|| source.to_string())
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

/// Validates and normalizes a unicast Ethernet MAC address (`xx:xx:xx:xx:xx:xx` or `xx-xx-xx-xx-xx-xx`).
pub fn validate_mac_address(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let sep = if trimmed.contains(':') {
        ':'
    } else if trimmed.contains('-') {
        '-'
    } else {
        return Err(format!("invalid MAC address '{trimmed}': expected 6 colon- or dash-separated hex octets"));
    };
    let parts: Vec<&str> = trimmed.split(sep).collect();
    if parts.len() != 6 {
        return Err(format!("invalid MAC address '{trimmed}': expected 6 octets"));
    }
    let mut octets = [0u8; 6];
    for (idx, part) in parts.iter().enumerate() {
        if part.len() != 2 || !part.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("invalid MAC address octet '{part}' in '{trimmed}'"));
        }
        octets[idx] = u8::from_str_radix(part, 16)
            .map_err(|_| format!("invalid MAC address octet '{part}' in '{trimmed}'"))?;
    }
    if octets == [0, 0, 0, 0, 0, 0] {
        return Err("MAC address cannot be all zeros (00:00:00:00:00:00)".into());
    }
    if octets == [0xff; 6] {
        return Err("MAC address cannot be broadcast (ff:ff:ff:ff:ff:ff)".into());
    }
    if (octets[0] & 1) != 0 {
        return Err(format!("MAC address '{trimmed}' must be unicast (first octet LSB must be 0)"));
    }
    Ok(format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        octets[0], octets[1], octets[2], octets[3], octets[4], octets[5]
    ))
}

/// Returns the validated/normalized custom primary MAC if set, otherwise `deterministic_mac(id)`.
pub fn primary_mac_for(id: &str, custom: Option<&str>) -> String {
    match custom.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => validate_mac_address(raw).unwrap_or_else(|_| deterministic_mac(id)),
        None => deterministic_mac(id),
    }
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
            boot_order: Default::default(),
            cdrom_iso: None,
            mac_address: None,
        }
    }

    #[test]
    fn cloud_hypervisor_plan_wires_ublk_disk_and_vfio() {
        let driver = DualVmmDriver::new("/run/klyro/vmm", "/var/lib/klyro/images");
        let plan = driver
            .plan_launch("analytics_vm", &sample_vm(VmmKind::CloudHypervisor), "nxtap0")
            .unwrap();
        assert_eq!(plan.binary, "cloud-hypervisor");
        assert!(plan.args.iter().any(|a| a == "path=/dev/klyro-ublk/vm_archive_disk,id=klyro_disk_archive"));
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

    #[test]
    fn validates_and_normalizes_mac_addresses() {
        assert_eq!(validate_mac_address("52:54:00:AB:CD:EF").unwrap(), "52:54:00:ab:cd:ef");
        assert_eq!(validate_mac_address("02-11-22-33-44-55").unwrap(), "02:11:22:33:44:55");
        assert!(validate_mac_address("00:00:00:00:00:00").is_err());
        assert!(validate_mac_address("ff:ff:ff:ff:ff:ff").is_err());
        assert!(validate_mac_address("01:00:5e:00:00:01").is_err()); // multicast
        assert!(validate_mac_address("52:54:00:ab:cd").is_err());
        assert_eq!(primary_mac_for("vm1", Some("02-AA-BB-CC-DD-EE")), "02:aa:bb:cc:dd:ee");
        assert_eq!(primary_mac_for("vm1", None), deterministic_mac("vm1"));
    }

    #[test]
    fn qemu_wires_hotplug_buses_before_disks_boot_order_cdrom_and_custom_mac() {
        let driver = DualVmmDriver::new("/run/klyro/vmm", "/var/lib/klyro/images");
        let mut vm = sample_vm(VmmKind::Qemu);
        vm.mac_address = Some("02:DE:AD:BE:EF:01".into());
        let plan = driver.plan_launch("boot_vm", &vm, "nxtap2").unwrap();

        let dhp_pos = plan.args.iter().position(|a| a.starts_with("pcie-root-port,id=klyro_dhp1")).unwrap();
        let scsi_pos = plan.args.iter().position(|a| a == "virtio-scsi-pci,id=klyro_scsi0").unwrap();
        let root_pos = plan.args.iter().position(|a| a == "virtio-blk-pci,id=klyro_disk_root,drive=klyro_root").unwrap();
        assert!(dhp_pos < root_pos && scsi_pos < root_pos);
        assert!(plan.args.iter().any(|a| a == "ide-cd,id=cdrom0,bus=ide.0"));
        assert!(plan.args.iter().any(|a| a == "order=cd,menu=on"));
        assert!(plan.args.iter().any(|a| a == "virtio-net-pci,id=nic0,netdev=net0,mac=02:de:ad:be:ef:01"));
        assert!(plan.args.iter().any(|a| a == "virtio-blk-pci,id=klyro_disk_archive,drive=klyro_blk_archive,bus=klyro_dhp1"));

        vm.cdrom_iso = Some("debian-13.iso".into());
        vm.boot_order = klyro_core::manifest::BootOrder::CdromFirst;
        let cd_plan = driver.plan_launch("boot_vm", &vm, "nxtap2").unwrap();
        assert!(cd_plan.args.iter().any(|a| a == "ide-cd,id=cdrom0,bus=ide.0,drive=klyro_cd0"));
        assert!(cd_plan.args.iter().any(|a| a == "order=dc,menu=on"));

        vm.boot_order = klyro_core::manifest::BootOrder::NetworkFirst;
        let net_plan = driver.plan_launch("boot_vm", &vm, "nxtap2").unwrap();
        assert!(net_plan.args.iter().any(|a| a == "order=ncd,menu=on"));
    }

    #[test]
    fn cloud_hypervisor_wires_cdrom_iso_and_custom_mac() {
        let driver = DualVmmDriver::new("/run/klyro/vmm", "/var/lib/klyro/images");
        let mut vm = sample_vm(VmmKind::CloudHypervisor);
        vm.cdrom_iso = Some("installer.iso".into());
        vm.mac_address = Some("02:12:34:56:78:9a".into());
        let plan = driver.plan_launch("ch_vm", &vm, "nxtap3").unwrap();
        assert!(plan.args.iter().any(|a| a.starts_with("path=") && a.ends_with(",id=klyro_root")));
        assert!(plan.args.iter().any(|a| a == "path=/var/lib/klyro/images/installer.iso,readonly=on,id=klyro_cdrom0"));
        assert!(plan.args.iter().any(|a| a == "id=klyro_net0,tap=nxtap3,mac=02:12:34:56:78:9a"));
    }
}
