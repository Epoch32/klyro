use crate::storage::resolve_disk_source;
use crate::{
    LaunchPlan, VmmError, deterministic_mac_indexed, primary_mac_for, resolve_host_mount_path,
    vm_mount_tag,
};
use klyro_core::manifest::{BootOrder, DiskBus, MountMode, VmWorkload, VmmKind};
use std::path::Path;

pub fn plan_qemu(
    id: &str,
    spec: &VmWorkload,
    tap_name: &str,
    extra_taps: &[String],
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

    // Pre-wire PCIe root ports and VirtIO-SCSI controller BEFORE any disk/NIC device referencing them.
    for slot in 1..=4usize {
        let chassis = 10 + slot;
        args.push("-device".into());
        args.push(format!(
            "pcie-root-port,id=klyro_hp{slot},bus=pcie.0,slot={chassis},chassis={chassis}"
        ));
    }
    for slot in 1..=4usize {
        let chassis = 14 + slot;
        args.push("-device".into());
        args.push(format!(
            "pcie-root-port,id=klyro_dhp{slot},bus=pcie.0,slot={chassis},chassis={chassis}"
        ));
    }
    args.push("-device".into());
    args.push("virtio-scsi-pci,id=klyro_scsi0".into());

    // Root disk uses -blockdev + deterministic node-name so QMP block_resize works live.
    let root_img = resolve_disk_source(&spec.image, images_dir)?;
    args.push("-blockdev".into());
    args.push(format!(
        "driver=raw,node-name=klyro_root,file.driver=file,file.filename={root_img}"
    ));
    args.push("-device".into());
    args.push("virtio-blk-pci,id=klyro_disk_root,drive=klyro_root".into());

    // Resolve primary CD-ROM ISO from spec.cdrom_iso, or fall back to legacy install_iso / first non-cidata .iso.
    let mut consumed_cd_idx: Option<usize> = None;
    let mut legacy_install_iso = false;
    let primary_iso = if let Some(iso_ref) = spec
        .cdrom_iso
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let resolved = resolve_disk_source(iso_ref, images_dir)?;
        for (idx, disk) in spec.disks.iter().enumerate() {
            if disk.name.as_str() == "install_iso"
                || (disk.name.as_str() != "cidata"
                    && resolve_disk_source(&disk.source, images_dir).ok().as_deref()
                        == Some(resolved.as_str()))
            {
                consumed_cd_idx = Some(idx);
                break;
            }
        }
        Some(resolved)
    } else {
        let mut found = None;
        for (idx, disk) in spec.disks.iter().enumerate() {
            let dev = resolve_disk_source(&disk.source, images_dir)?;
            let is_install_cd = disk.name.as_str() == "install_iso"
                || (dev.ends_with(".iso") && disk.name.as_str() != "cidata");
            if is_install_cd {
                consumed_cd_idx = Some(idx);
                legacy_install_iso = true;
                found = Some(dev);
                break;
            }
        }
        found
    };

    if let Some(dev) = primary_iso {
        args.push("-blockdev".into());
        args.push(format!(
            "driver=file,node-name=klyro_cd0_file,filename={dev},read-only=true"
        ));
        args.push("-blockdev".into());
        args.push("driver=raw,node-name=klyro_cd0,file=klyro_cd0_file,read-only=true".into());
        args.push("-device".into());
        args.push("ide-cd,id=cdrom0,bus=ide.0,drive=klyro_cd0".into());
    } else {
        args.push("-device".into());
        args.push("ide-cd,id=cdrom0,bus=ide.0".into());
    }

    let mut next_dhp = 1usize;
    for (idx, disk) in spec.disks.iter().enumerate() {
        if consumed_cd_idx == Some(idx) {
            continue;
        }
        let dev = resolve_disk_source(&disk.source, images_dir)?;
        if disk.name.as_str() == "cidata" {
            args.push("-drive".into());
            args.push(format!("file={dev},if=virtio,format=raw,readonly=on"));
            continue;
        }
        if dev.ends_with(".iso") {
            args.push("-drive".into());
            args.push(format!("file={dev},media=cdrom,readonly=on"));
            continue;
        }
        let name = disk.name.as_str();
        let node_name = format!("klyro_blk_{name}");
        let dev_id = format!("klyro_disk_{name}");
        args.push("-blockdev".into());
        args.push(format!(
            "driver=raw,node-name={node_name},file.driver=file,file.filename={dev}"
        ));
        match disk.bus {
            DiskBus::VirtioBlk => {
                let bus_opt = if next_dhp <= 4 {
                    let b = format!(",bus=klyro_dhp{next_dhp}");
                    next_dhp += 1;
                    b
                } else {
                    String::new()
                };
                args.push("-device".into());
                args.push(format!(
                    "virtio-blk-pci,id={dev_id},drive={node_name}{bus_opt}"
                ));
            }
            DiskBus::Scsi => {
                args.push("-device".into());
                args.push(format!(
                    "scsi-hd,id={dev_id},bus=klyro_scsi0.0,drive={node_name}"
                ));
            }
            DiskBus::Nvme => {
                let bus_opt = if next_dhp <= 4 {
                    let b = format!(",bus=klyro_dhp{next_dhp}");
                    next_dhp += 1;
                    b
                } else {
                    String::new()
                };
                args.push("-device".into());
                args.push(format!(
                    "nvme,id={dev_id},serial={id}_{idx},drive={node_name}{bus_opt}"
                ));
            }
        }
    }

    let boot_order_arg = match spec.boot_order {
        BootOrder::CdromFirst => "order=dc,menu=on",
        BootOrder::NetworkFirst => "order=ncd,menu=on",
        BootOrder::DiskFirst => {
            if spec.cdrom_iso.is_none() && legacy_install_iso {
                "order=dc,menu=on"
            } else {
                "order=cd,menu=on"
            }
        }
    };
    args.push("-boot".into());
    args.push(boot_order_arg.into());

    let mac = primary_mac_for(id, spec.mac_address.as_deref());
    args.push("-netdev".into());
    args.push(format!(
        "tap,id=net0,ifname={tap_name},script=no,downscript=no"
    ));
    args.push("-device".into());
    args.push(format!("virtio-net-pci,id=nic0,netdev=net0,mac={mac}"));

    for (idx, extra_tap) in extra_taps.iter().enumerate() {
        let nic_num = idx + 1;
        let extra_mac = deterministic_mac_indexed(id, nic_num);
        let bus_opt = if nic_num <= 4 {
            format!(",bus=klyro_hp{nic_num}")
        } else {
            String::new()
        };
        args.push("-netdev".into());
        args.push(format!(
            "tap,id=net{nic_num},ifname={extra_tap},script=no,downscript=no"
        ));
        args.push("-device".into());
        args.push(format!(
            "virtio-net-pci,id=nic{nic_num},netdev=net{nic_num},mac={extra_mac}{bus_opt}"
        ));
    }

    for bdf in &spec.resources.pci_passthrough {
        args.push("-device".into());
        args.push(format!("vfio-pci,host={bdf}"));
    }

    for (idx, (guest_path, mount)) in spec.mounts.iter().enumerate() {
        let host_path = resolve_host_mount_path(&mount.source);
        let tag = vm_mount_tag(VmmKind::Qemu, idx, guest_path.as_str());
        let ro = if matches!(mount.mode, MountMode::Ro) {
            ",readonly=on"
        } else {
            ""
        };
        args.push("-virtfs".into());
        args.push(format!(
            "local,path={host_path},mount_tag={tag},security_model=mapped-xattr{ro}"
        ));
    }

    Ok(LaunchPlan {
        binary: "qemu-system-x86_64".into(),
        args,
        control_socket: qmp_socket,
        tap_name: tap_name.to_string(),
    })
}
