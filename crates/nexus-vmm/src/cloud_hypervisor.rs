use crate::storage::resolve_disk_source;
use crate::{LaunchPlan, VmmError, deterministic_mac};
use nexus_core::manifest::VmWorkload;
use std::path::Path;

pub fn plan_cloud_hypervisor(
    id: &str,
    spec: &VmWorkload,
    tap_name: &str,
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

    let mem_arg = if spec.mounts.is_empty() {
        format!("size={}", spec.resources.memory.as_bytes())
    } else {
        // virtio-fs requires shared guest memory
        format!("size={},shared=on", spec.resources.memory.as_bytes())
    };
    args.push("--memory".into());
    args.push(mem_arg);

    let root_img = resolve_disk_source(&spec.image, images_dir)?;
    let mut disks = vec![format!("path={root_img}")];
    for disk in &spec.disks {
        let dev = resolve_disk_source(&disk.source, images_dir)?;
        disks.push(format!("path={dev}"));
    }
    args.push("--disk".into());
    args.extend(disks);

    let mac = deterministic_mac(id);
    args.push("--net".into());
    args.push(format!("tap={tap_name},mac={mac}"));

    if !spec.mounts.is_empty() {
        args.push("--fs".into());
        for (idx, (mount_path, _)) in spec.mounts.iter().enumerate() {
            let tag = mount_path.as_str().trim_start_matches('/').replace('/', "_");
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
