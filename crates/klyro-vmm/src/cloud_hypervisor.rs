use crate::storage::resolve_disk_source;
use crate::{LaunchPlan, VmmError, deterministic_mac_indexed, primary_mac_for, vm_mount_tag};
use klyro_core::manifest::{VmWorkload, VmmKind};
use std::path::Path;

pub fn plan_cloud_hypervisor(
    id: &str,
    spec: &VmWorkload,
    tap_name: &str,
    extra_taps: &[String],
    run_dir: &Path,
    images_dir: &str,
) -> Result<LaunchPlan, VmmError> {
    let api_socket = run_dir.join(format!("{id}.ch.sock"));
    let mut args = vec![
        "--api-socket".into(),
        api_socket.display().to_string(),
        "--cpus".into(),
        format!("boot={}", spec.resources.vcpus),
    ];

    // Prefer full EDK2 UEFI firmware (CLOUDHV.fd) so Shim/SecureBoot-signed cloud images
    // (Debian 12, Ubuntu 24.04, Fedora, Windows) boot cleanly without MokListRT failures.
    let edk2_fw = Path::new("/usr/share/cloud-hypervisor/CLOUDHV.fd");
    let rust_fw = Path::new("/usr/share/cloud-hypervisor/hypervisor-fw");
    if edk2_fw.is_file() {
        args.push("--firmware".into());
        args.push(edk2_fw.display().to_string());
    } else if rust_fw.is_file() {
        args.push("--kernel".into());
        args.push(rust_fw.display().to_string());
    }

    // Route all UEFI, GRUB, Linux kernel, and getty I/O strictly through ttyS0 (--serial socket)
    // with virtio-console disabled so cloud images never split output onto hvc0.
    let serial_sock = run_dir.join(format!("{id}.serial.sock"));
    args.push("--serial".into());
    args.push(format!("socket={}", serial_sock.display()));
    args.push("--console".into());
    args.push("off".into());

    let mem_arg = if spec.mounts.is_empty() {
        format!("size={}", spec.resources.memory.as_bytes())
    } else {
        // virtio-fs requires shared guest memory
        format!("size={},shared=on", spec.resources.memory.as_bytes())
    };
    args.push("--memory".into());
    args.push(mem_arg);

    let root_img = resolve_disk_source(&spec.image, images_dir)?;
    let mut disks = vec![format!("path={root_img},id=klyro_root")];
    let cdrom_resolved = if let Some(iso_ref) = spec
        .cdrom_iso
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let dev = resolve_disk_source(iso_ref, images_dir)?;
        disks.push(format!("path={dev},readonly=on,id=klyro_cdrom0"));
        Some(dev)
    } else {
        None
    };
    for disk in &spec.disks {
        let dev = resolve_disk_source(&disk.source, images_dir)?;
        if cdrom_resolved.as_deref() == Some(dev.as_str()) {
            continue;
        }
        let disk_id = format!("klyro_disk_{}", disk.name.as_str());
        if dev.ends_with(".iso") {
            disks.push(format!("path={dev},readonly=on,id={disk_id}"));
        } else {
            disks.push(format!("path={dev},id={disk_id}"));
        }
    }
    args.push("--disk".into());
    args.extend(disks);

    let mac = primary_mac_for(id, spec.mac_address.as_deref());
    args.push("--net".into());
    args.push(format!("id=klyro_net0,tap={tap_name},mac={mac}"));
    for (idx, extra_tap) in extra_taps.iter().enumerate() {
        let nic_num = idx + 1;
        let extra_mac = deterministic_mac_indexed(id, nic_num);
        args.push(format!("id=klyro_net{nic_num},tap={extra_tap},mac={extra_mac}"));
    }

    if !spec.mounts.is_empty() {
        args.push("--fs".into());
        for (idx, (mount_path, _)) in spec.mounts.iter().enumerate() {
            let tag = vm_mount_tag(VmmKind::CloudHypervisor, idx, mount_path.as_str());
            let sock = run_dir.join(format!("{id}-fs-{idx}.sock"));
            args.push(format!("tag={tag},socket={}", sock.display()));
        }
    }

    if !spec.resources.pci_passthrough.is_empty() {
        args.push("--device".into());
        for bdf in &spec.resources.pci_passthrough {
            args.push(format!("path=/sys/bus/pci/devices/{bdf}"));
        }
    }

    Ok(LaunchPlan {
        binary: "cloud-hypervisor".into(),
        args,
        control_socket: api_socket,
        tap_name: tap_name.to_string(),
    })
}
