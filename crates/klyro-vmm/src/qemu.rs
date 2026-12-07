use crate::storage::resolve_disk_source;
use crate::{LaunchPlan, VmmError, deterministic_mac};
use klyro_core::manifest::{DiskBus, MountMode, VmWorkload};
use std::path::Path;

pub fn plan_qemu(
    id: &str,
    spec: &VmWorkload,
    tap_name: &str,
    run_dir: &Path,
    images_dir: &str,
) -> Result<LaunchPlan, VmmError> {
    let qmp_socket = run_dir.join(format!("{id}.qmp.sock"));
    let serial_sock = run_dir.join(format!("{id}.serial.sock"));
    let vnc_sock = run_dir.join(format!("{id}.vnc.sock"));
    let mem_mib = (spec.resources.memory.as_bytes() / (1024 * 1024)).max(128);

    let mut args = vec![
        "-name".into(),
        id.to_string(),
        "-machine".into(),
        "q35,accel=kvm".into(),
        "-cpu".into(),
        "host".into(),
        "-smp".into(),
        spec.resources.vcpus.to_string(),
        "-m".into(),
        format!("{mem_mib}M"),
        "-vga".into(),
        "virtio".into(),
        "-device".into(),
        "qemu-xhci".into(),
        "-device".into(),
        "usb-tablet".into(),
        "-vnc".into(),
        format!("unix:{}", vnc_sock.display()),
        "-serial".into(),
        format!("unix:{},server,nowait", serial_sock.display()),
        "-qmp".into(),
        format!("unix:{},server,nowait", qmp_socket.display()),
    ];

    let root_img = resolve_disk_source(&spec.image, images_dir)?;
    args.push("-drive".into());
    args.push(format!("file={root_img},if=virtio,format=raw"));

    let mut has_install_iso = false;
    for (idx, disk) in spec.disks.iter().enumerate() {
        let dev = resolve_disk_source(&disk.source, images_dir)?;
        let is_install_cd = disk.name.as_str() == "install_iso"
            || (dev.ends_with(".iso") && disk.name.as_str() != "cidata");
        if is_install_cd {
            has_install_iso = true;
            args.push("-drive".into());
            args.push(format!("file={dev},media=cdrom,readonly=on"));
            continue;
        }
        let ro = if dev.ends_with(".iso") { ",readonly=on" } else { "" };
        match disk.bus {
            DiskBus::VirtioBlk => {
                args.push("-drive".into());
                args.push(format!("file={dev},if=virtio,format=raw{ro}"));
            }
            DiskBus::Scsi => {
                args.push("-drive".into());
                args.push(format!("file={dev},if=scsi,format=raw{ro}"));
            }
            DiskBus::Nvme => {
                let drive_id = format!("nvme{idx}");
                args.push("-drive".into());
                args.push(format!("file={dev},if=none,id={drive_id},format=raw{ro}"));
                args.push("-device".into());
                args.push(format!("nvme,serial={id}_{idx},drive={drive_id}"));
            }
        }
    }
    if has_install_iso {
        args.push("-boot".into());
        args.push("order=dc,menu=on".into());
    }

    let mac = deterministic_mac(id);
    args.push("-netdev".into());
    args.push(format!(
        "tap,id=net0,ifname={tap_name},script=no,downscript=no"
    ));
    args.push("-device".into());
    args.push(format!("virtio-net-pci,netdev=net0,mac={mac}"));

    for bdf in &spec.resources.pci_passthrough {
        args.push("-device".into());
        args.push(format!("vfio-pci,host={bdf}"));
    }

    for (idx, (_guest_path, mount)) in spec.mounts.iter().enumerate() {
        let host_path = if let Some(offload_id) = mount.source.strip_prefix("offload.") {
            format!("/run/klyro/fuse/{offload_id}")
        } else if let Some(p) = mount.source.strip_prefix("host://") {
            p.to_string()
        } else {
            mount.source.clone()
        };
        let ro = if matches!(mount.mode, MountMode::Ro) {
            ",readonly=on"
        } else {
            ""
        };
        args.push("-virtfs".into());
        args.push(format!(
            "local,path={host_path},mount_tag=klyro_{idx},security_model=mapped-xattr{ro}"
        ));
    }

    Ok(LaunchPlan {
        binary: "qemu-system-x86_64".into(),
        args,
        control_socket: qmp_socket,
        tap_name: tap_name.to_string(),
    })
}
