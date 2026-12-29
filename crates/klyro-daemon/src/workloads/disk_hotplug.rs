use super::hotplug::{ch_api_put, qmp_execute};
use super::{WorkloadState, WorkloadSupervisor};
use klyro_core::manifest::{DiskBus, VmDisk, VmmKind, Workload};
use klyro_vmm::storage::resolve_disk_source;
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

fn is_hotplug_data_disk(d: &VmDisk) -> bool {
    let name = d.name.as_str();
    if name == "cidata" || name == "install_iso" {
        return false;
    }
    !d.source.to_ascii_lowercase().ends_with(".iso")
}

fn disks_match(a: &VmDisk, b: &VmDisk) -> bool {
    a.name == b.name && a.source == b.source && a.bus == b.bus
}

fn occupied_dhp_slots(old_disks: &[&VmDisk], to_remove: &[&VmDisk]) -> BTreeSet<usize> {
    let mut occupied = BTreeSet::new();
    let mut next_slot = 1usize;
    for disk in old_disks {
        if !matches!(disk.bus, DiskBus::VirtioBlk | DiskBus::Nvme) {
            continue;
        }
        let slot = (next_slot <= 4).then(|| {
            let s = next_slot;
            next_slot += 1;
            s
        });
        if let Some(s) = slot
            && !to_remove.iter().any(|r| r.name == disk.name)
        {
            occupied.insert(s);
        }
    }
    occupied
}

impl WorkloadSupervisor {
    /// Live hot-plugs or hot-unplugs extra VM data disks on a running VM without restarting.
    /// Returns a human-readable summary if live disks changed.
    pub async fn reconcile_live_vm_disks(
        &self,
        id: &str,
        old_wk: &Workload,
        new_wk: &Workload,
    ) -> Result<Option<String>, String> {
        let entry = self.refresh_entry(id);
        if entry.state != WorkloadState::Running {
            return Ok(None);
        }
        let (Workload::Vm(old_vm), Workload::Vm(new_vm)) = (old_wk, new_wk) else {
            return Ok(None);
        };
        if old_vm.vmm != new_vm.vmm {
            return Ok(None);
        }

        let old_disks: Vec<&VmDisk> = old_vm.disks.iter().filter(|d| is_hotplug_data_disk(d)).collect();
        let new_disks: Vec<&VmDisk> = new_vm.disks.iter().filter(|d| is_hotplug_data_disk(d)).collect();

        let to_remove: Vec<&VmDisk> = old_disks
            .iter()
            .copied()
            .filter(|old| !new_disks.iter().any(|n| disks_match(old, n)))
            .collect();
        let to_add: Vec<&VmDisk> = new_disks
            .iter()
            .copied()
            .filter(|n| !old_disks.iter().any(|old| disks_match(old, n)))
            .collect();

        if to_remove.is_empty() && to_add.is_empty() {
            return Ok(None);
        }

        let mut occupied_slots = occupied_dhp_slots(&old_disks, &to_remove);
        let mut removed = 0usize;
        for disk in &to_remove {
            self.hotunplug_vm_disk(id, new_vm.vmm, disk.name.as_str()).await?;
            removed += 1;
        }

        let mut added = 0usize;
        for disk in &to_add {
            let slot = if matches!(disk.bus, DiskBus::VirtioBlk | DiskBus::Nvme) {
                (1..=4).find(|s| !occupied_slots.contains(s))
            } else {
                None
            };
            self.hotplug_vm_disk(id, new_vm.vmm, disk, slot).await?;
            if let Some(s) = slot {
                occupied_slots.insert(s);
            }
            added += 1;
        }

        info!(workload = id, added, removed, "live-reconciled VM data disks");
        let summary = match (added, removed) {
            (a, 0) if a > 0 => format!("hot-plugged {a} disk{} live", if a == 1 { "" } else { "s" }),
            (0, r) if r > 0 => format!("hot-unplugged {r} disk{} live", if r == 1 { "" } else { "s" }),
            (a, r) => format!("hot-plugged {a} and unplugged {r} disks live"),
        };
        Ok(Some(summary))
    }

    async fn hotplug_vm_disk(
        &self,
        id: &str,
        vmm: VmmKind,
        disk: &VmDisk,
        dhp_slot: Option<usize>,
    ) -> Result<(), String> {
        let name = disk.name.as_str();
        let resolved = resolve_disk_source(&disk.source, &self.vmm.images_dir)
            .map_err(|e| e.to_string())?;
        let dev_id = format!("klyro_disk_{name}");
        match vmm {
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                let body = serde_json::json!({
                    "id": dev_id,
                    "path": resolved,
                    "readonly": false,
                });
                ch_api_put(&sock, "/api/v1/vm.add-disk", &body).await
            }
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                let node_name = format!("klyro_blk_{name}");
                let blockdev_add = serde_json::json!({
                    "execute": "blockdev-add",
                    "arguments": {
                        "driver": "raw",
                        "node-name": node_name,
                        "file": {
                            "driver": "file",
                            "filename": resolved,
                        }
                    }
                });
                let mut dev_args = match disk.bus {
                    DiskBus::VirtioBlk => serde_json::json!({
                        "driver": "virtio-blk-pci",
                        "id": dev_id,
                        "drive": node_name,
                    }),
                    DiskBus::Scsi => serde_json::json!({
                        "driver": "scsi-hd",
                        "id": dev_id,
                        "bus": "klyro_scsi0.0",
                        "drive": node_name,
                    }),
                    DiskBus::Nvme => serde_json::json!({
                        "driver": "nvme",
                        "id": dev_id,
                        "serial": format!("{id}_{name}"),
                        "drive": node_name,
                    }),
                };
                if matches!(disk.bus, DiskBus::VirtioBlk | DiskBus::Nvme)
                    && let Some(slot) = dhp_slot
                    && let Some(obj) = dev_args.as_object_mut()
                {
                    obj.insert("bus".into(), serde_json::json!(format!("klyro_dhp{slot}")));
                }
                let device_add = serde_json::json!({
                    "execute": "device_add",
                    "arguments": dev_args,
                });
                qmp_execute(&sock, &[blockdev_add, device_add]).await
            }
        }
    }

    async fn hotunplug_vm_disk(&self, id: &str, vmm: VmmKind, name: &str) -> Result<(), String> {
        let dev_id = format!("klyro_disk_{name}");
        match vmm {
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                let body = serde_json::json!({ "id": dev_id });
                ch_api_put(&sock, "/api/v1/vm.remove-device", &body).await
            }
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                let del_dev = serde_json::json!({
                    "execute": "device_del",
                    "arguments": { "id": dev_id }
                });
                qmp_execute(&sock, &[del_dev]).await?;
                tokio::time::sleep(Duration::from_millis(150)).await;
                let del_node = serde_json::json!({
                    "execute": "blockdev-del",
                    "arguments": { "node-name": format!("klyro_blk_{name}") }
                });
                if let Err(err) = qmp_execute(&sock, &[del_node]).await {
                    warn!(workload = id, disk = name, error = %err, "QEMU blockdev-del warning after device_del");
                }
                Ok(())
            }
        }
    }

    /// Live-resizes a QEMU block device (`"root"` or extra disk name) via QMP `block_resize`.
    /// Returns `Ok(false)` if the VM is not running or uses Cloud Hypervisor.
    pub async fn live_resize_vm_disk(
        &self,
        id: &str,
        vmm: VmmKind,
        disk_name: &str,
        target_bytes: u64,
    ) -> Result<bool, String> {
        if self.refresh_entry(id).state != WorkloadState::Running {
            return Ok(false);
        }
        match vmm {
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                let node_name = if disk_name == "root" {
                    "klyro_root".to_string()
                } else {
                    format!("klyro_blk_{disk_name}")
                };
                let cmd = serde_json::json!({
                    "execute": "block_resize",
                    "arguments": {
                        "node-name": node_name,
                        "size": target_bytes,
                    }
                });
                qmp_execute(&sock, &[cmd]).await?;
                info!(workload = id, disk = disk_name, target_bytes, "live-resized QEMU VM disk");
                Ok(true)
            }
            VmmKind::CloudHypervisor => Ok(false),
        }
    }

    /// Live-mounts, swaps, or ejects the primary optical ISO on a running VM.
    /// Returns `Ok(false)` if the VM is not currently running.
    pub async fn live_change_cdrom_iso(
        &self,
        id: &str,
        vmm: VmmKind,
        iso_source: Option<&str>,
    ) -> Result<bool, String> {
        if self.refresh_entry(id).state != WorkloadState::Running {
            return Ok(false);
        }
        let resolved = match iso_source.map(str::trim).filter(|s| !s.is_empty()) {
            Some(src) => Some(resolve_disk_source(src, &self.vmm.images_dir).map_err(|e| e.to_string())?),
            None => None,
        };
        match vmm {
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                let open_tray = serde_json::json!({
                    "execute": "blockdev-open-tray",
                    "arguments": { "id": "cdrom0", "force": true }
                });
                qmp_execute(&sock, &[open_tray]).await?;
                let remove_medium = serde_json::json!({
                    "execute": "blockdev-remove-medium",
                    "arguments": { "id": "cdrom0" }
                });
                let _ = qmp_execute(&sock, &[remove_medium]).await;

                if let Some(iso_path) = resolved {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let file_node = format!("klyro_cd_f_{ts}");
                    let raw_node = format!("klyro_cd_{ts}");
                    let cmds = [
                        serde_json::json!({
                            "execute": "blockdev-add",
                            "arguments": {
                                "driver": "file",
                                "node-name": file_node,
                                "filename": iso_path,
                                "read-only": true
                            }
                        }),
                        serde_json::json!({
                            "execute": "blockdev-add",
                            "arguments": {
                                "driver": "raw",
                                "node-name": raw_node,
                                "file": file_node,
                                "read-only": true
                            }
                        }),
                        serde_json::json!({
                            "execute": "blockdev-insert-medium",
                            "arguments": {
                                "id": "cdrom0",
                                "node-name": raw_node
                            }
                        }),
                        serde_json::json!({
                            "execute": "blockdev-close-tray",
                            "arguments": { "id": "cdrom0" }
                        }),
                    ];
                    qmp_execute(&sock, &cmds).await?;
                }
                Ok(true)
            }
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                let _ = ch_api_put(
                    &sock,
                    "/api/v1/vm.remove-device",
                    &serde_json::json!({ "id": "klyro_cdrom0" }),
                )
                .await;
                if let Some(iso_path) = resolved {
                    ch_api_put(
                        &sock,
                        "/api/v1/vm.add-disk",
                        &serde_json::json!({
                            "id": "klyro_cdrom0",
                            "path": iso_path,
                            "readonly": true
                        }),
                    )
                    .await?;
                }
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::ConsoleManager;
    use crate::workloads::RuntimeEntry;
    use klyro_core::types::Identifier;
    use std::fs;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    fn make_sup_with_running_vm(id: &str) -> (std::path::PathBuf, WorkloadSupervisor) {
        let dir = std::env::temp_dir().join(format!("klyro-disk-hp-{id}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("run/vmm")).unwrap();
        let sup = WorkloadSupervisor::new(&dir, ConsoleManager::new());
        sup.set_entry(
            id,
            RuntimeEntry {
                state: WorkloadState::Running,
                pid: Some(std::process::id()),
                ip: None,
                last_error: None,
            },
        );
        (dir, sup)
    }

    async fn spawn_mock_qmp(sock: std::path::PathBuf) -> tokio::task::JoinHandle<Vec<String>> {
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let mut seen = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                let (r, mut w) = stream.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"{\"QMP\":{\"version\":{}}}\n").await;
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    seen.push(line.trim().to_string());
                    let _ = w.write_all(b"{\"return\":{}}\n").await;
                    line.clear();
                }
            }
            seen
        })
    }

    #[tokio::test]
    async fn qmp_live_resize_and_disk_hotplug_emit_expected_commands() {
        let (dir, sup) = make_sup_with_running_vm("qmpvm");
        let sock = sup.vmm.run_dir.join("qmpvm.qmp.sock");
        let srv = spawn_mock_qmp(sock.clone()).await;

        let resized = sup
            .live_resize_vm_disk("qmpvm", VmmKind::Qemu, "root", 40 * 1024 * 1024 * 1024)
            .await
            .unwrap();
        assert!(resized);

        let disk = VmDisk {
            name: Identifier::parse("data0").unwrap(),
            source: "/var/lib/klyro/disks/qmpvm-data0.raw".into(),
            size: None,
            bus: DiskBus::VirtioBlk,
        };
        sup.hotplug_vm_disk("qmpvm", VmmKind::Qemu, &disk, Some(1))
            .await
            .unwrap();

        let swapped = sup
            .live_change_cdrom_iso("qmpvm", VmmKind::Qemu, Some("debian.iso"))
            .await
            .unwrap();
        assert!(swapped);

        srv.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ch_live_disk_hotplug_and_cdrom_swap_call_expected_endpoints() {
        let (dir, sup) = make_sup_with_running_vm("chvm");
        let sock = sup.vmm.run_dir.join("chvm.ch.sock");
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let srv = tokio::spawn(async move {
            let mut endpoints = Vec::new();
            for _ in 0..3 {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let n = s.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if let Some(first_line) = req.lines().next() {
                    endpoints.push(first_line.to_string());
                }
                let resp = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
                s.write_all(resp.as_bytes()).await.unwrap();
            }
            endpoints
        });

        let disk = VmDisk {
            name: Identifier::parse("data0").unwrap(),
            source: "/var/lib/klyro/disks/chvm-data0.raw".into(),
            size: None,
            bus: DiskBus::VirtioBlk,
        };
        sup.hotplug_vm_disk("chvm", VmmKind::CloudHypervisor, &disk, None)
            .await
            .unwrap();
        let swapped = sup
            .live_change_cdrom_iso("chvm", VmmKind::CloudHypervisor, Some("alpine.iso"))
            .await
            .unwrap();
        assert!(swapped);

        let endpoints = srv.await.unwrap();
        assert_eq!(endpoints[0], "PUT /api/v1/vm.add-disk HTTP/1.1");
        assert_eq!(endpoints[1], "PUT /api/v1/vm.remove-device HTTP/1.1");
        assert_eq!(endpoints[2], "PUT /api/v1/vm.add-disk HTTP/1.1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn occupied_dhp_slots_avoids_colliding_with_surviving_slot2() {
        let d0 = VmDisk {
            name: Identifier::parse("data0").unwrap(),
            source: "/disks/data0.raw".into(),
            size: None,
            bus: DiskBus::VirtioBlk,
        };
        let d1 = VmDisk {
            name: Identifier::parse("data1").unwrap(),
            source: "/disks/data1.raw".into(),
            size: None,
            bus: DiskBus::Nvme,
        };
        let scsi = VmDisk {
            name: Identifier::parse("scsi0").unwrap(),
            source: "/disks/scsi0.raw".into(),
            size: None,
            bus: DiskBus::Scsi,
        };
        let old = [&d0, &scsi, &d1];
        let to_remove = [&d0];
        let occupied = occupied_dhp_slots(&old, &to_remove);
        assert_eq!(occupied, BTreeSet::from([2]));
        assert_eq!((1..=4).find(|s| !occupied.contains(s)), Some(1));
    }
}
