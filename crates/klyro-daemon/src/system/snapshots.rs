use crate::service::ControlService;
use crate::system::now_unix_ms;
use klyro_core::manifest::Workload;
use klyro_raft::StateCommand;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalSnapshotRecord {
    pub id: String,
    pub workload_id: String,
    pub workload_kind: String,
    pub note: String,
    pub size_bytes: u64,
    pub created_at_ms: u64,
    pub has_disk: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SnapshotsIndex {
    snapshots: Vec<LocalSnapshotRecord>,
}

#[derive(Clone)]
pub struct LocalSnapshotManager {
    root_dir: PathBuf,
    index: Arc<RwLock<SnapshotsIndex>>,
}

impl LocalSnapshotManager {
    pub fn new(data_dir: &Path) -> Self {
        let root_dir = data_dir.join("snapshots");
        let initial = klyro_core::util::load_json_or_default(&root_dir.join("index.json"));
        Self {
            root_dir,
            index: Arc::new(RwLock::new(initial)),
        }
    }

    fn index_path(&self) -> PathBuf {
        self.root_dir.join("index.json")
    }

    fn save_index(&self, idx: &SnapshotsIndex) {
        let _ = klyro_core::util::save_json_atomic(&self.index_path(), idx, None);
    }

    pub fn list_for_workload(&self, workload_id: &str) -> Vec<LocalSnapshotRecord> {
        let mut items: Vec<LocalSnapshotRecord> = self
            .index
            .read()
            .expect("snapshots index read")
            .snapshots
            .iter()
            .filter(|s| s.workload_id == workload_id)
            .cloned()
            .collect();
        items.sort_by_key(|s| std::cmp::Reverse(s.created_at_ms));
        items
    }

    pub fn get(&self, workload_id: &str, snap_id: &str) -> Option<LocalSnapshotRecord> {
        self.index
            .read()
            .expect("snapshots index read")
            .snapshots
            .iter()
            .find(|s| s.workload_id == workload_id && s.id == snap_id)
            .cloned()
    }

    pub fn record(&self, rec: LocalSnapshotRecord) {
        let mut idx = self.index.write().expect("snapshots index write");
        idx.snapshots.retain(|s| !(s.workload_id == rec.workload_id && s.id == rec.id));
        idx.snapshots.push(rec);
        self.save_index(&idx);
    }

    pub fn remove_record(&self, workload_id: &str, snap_id: &str) -> Option<LocalSnapshotRecord> {
        let mut idx = self.index.write().expect("snapshots index write");
        let pos = idx
            .snapshots
            .iter()
            .position(|s| s.workload_id == workload_id && s.id == snap_id)?;
        let rec = idx.snapshots.remove(pos);
        self.save_index(&idx);
        Some(rec)
    }

    pub fn snap_dir(&self, workload_id: &str, snap_id: &str) -> PathBuf {
        self.root_dir.join(workload_id).join(snap_id)
    }
}

fn kind_label(w: &Workload) -> &'static str {
    match w {
        Workload::Vm(_) => "vm",
        Workload::Lxc(_) => "lxc",
        Workload::Oci(_) => "oci",
    }
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if meta.is_dir() {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for e in entries.flatten() {
                total = total.saturating_add(dir_size(&e.path()));
            }
        }
        return total;
    }
    0
}

async fn reflink_copy(src: &Path, dst: &Path) -> Result<(), String> {
    let status = Command::new("cp")
        .args(["-a", "--reflink=auto", "--sparse=always"])
        .arg(src)
        .arg(dst)
        .status()
        .await
        .map_err(|e| format!("failed to invoke cp: {e}"))?;
    if !status.success() {
        return Err(format!("cp exited with {status}"));
    }
    Ok(())
}

/// Takes a fast local snapshot (CoW reflink on Btrfs/XFS, sparse copy on ext4) of a workload's
/// Raft manifest + VM raw disk / cidata ISO or LXC rootfs.
pub async fn create_local_snapshot(
    svc: &ControlService,
    workload_id: &str,
    note: String,
) -> Result<LocalSnapshotRecord, String> {
    let wk = svc
        .raft
        .state()
        .workloads
        .get(workload_id)
        .cloned()
        .ok_or_else(|| format!("workload '{workload_id}' not found"))?;

    let snap_id = format!("snap-{}", now_unix_ms());
    let snap_dir = svc.snapshots.snap_dir(workload_id, &snap_id);
    fs::create_dir_all(&snap_dir)
        .map_err(|e| format!("create snapshot dir failed: {e}"))?;

    let manifest_json = serde_json::to_vec_pretty(&wk).map_err(|e| e.to_string())?;
    fs::write(snap_dir.join("manifest.json"), &manifest_json)
        .map_err(|e| format!("write snapshot manifest failed: {e}"))?;

    let mut has_disk = false;
    match &wk {
        Workload::Vm(_) => {
            let disk = svc.data_dir.join("disks").join(format!("{workload_id}.raw"));
            if disk.exists() {
                reflink_copy(&disk, &snap_dir.join("root.raw")).await?;
                has_disk = true;
            }
            let cidata = svc
                .data_dir
                .join("disks")
                .join(format!("{workload_id}-cidata.iso"));
            if cidata.exists() {
                let _ = reflink_copy(&cidata, &snap_dir.join("cidata.iso")).await;
            }
        }
        Workload::Lxc(_) => {
            let lxc_dir = svc.data_dir.join("lxc").join(workload_id);
            if lxc_dir.exists() {
                reflink_copy(&lxc_dir, &snap_dir.join("lxc")).await?;
                has_disk = true;
            }
        }
        Workload::Oci(_) => {}
    }

    let size_bytes = dir_size(&snap_dir);
    let rec = LocalSnapshotRecord {
        id: snap_id,
        workload_id: workload_id.to_string(),
        workload_kind: kind_label(&wk).into(),
        note: note.trim().to_string(),
        size_bytes,
        created_at_ms: now_unix_ms(),
        has_disk,
    };
    svc.snapshots.record(rec.clone());
    Ok(rec)
}

/// Rolls a workload back to a previously saved local snapshot (stops workload, restores disk/rootfs
/// and manifest in Raft, and optionally restarts it).
pub async fn rollback_local_snapshot(
    svc: &ControlService,
    workload_id: &str,
    snap_id: &str,
    restart: bool,
) -> Result<(), String> {
    let _rec = svc
        .snapshots
        .get(workload_id, snap_id)
        .ok_or_else(|| format!("snapshot '{snap_id}' not found for '{workload_id}'"))?;
    let snap_dir = svc.snapshots.snap_dir(workload_id, snap_id);
    let manifest_raw = fs::read(snap_dir.join("manifest.json"))
        .map_err(|e| format!("snapshot manifest missing: {e}"))?;
    let restored_wk: Workload =
        serde_json::from_slice(&manifest_raw).map_err(|e| format!("corrupt manifest: {e}"))?;

    if let Some(current) = svc.raft.state().workloads.get(workload_id).cloned() {
        let _ = svc.workloads.stop(workload_id, &current, false).await;
    }

    match &restored_wk {
        Workload::Vm(_) => {
            let snap_disk = snap_dir.join("root.raw");
            if snap_disk.exists() {
                let dst = svc.data_dir.join("disks").join(format!("{workload_id}.raw"));
                if let Some(parent) = dst.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::remove_file(&dst);
                reflink_copy(&snap_disk, &dst).await?;
            }
            let snap_ci = snap_dir.join("cidata.iso");
            if snap_ci.exists() {
                let dst = svc
                    .data_dir
                    .join("disks")
                    .join(format!("{workload_id}-cidata.iso"));
                let _ = fs::remove_file(&dst);
                let _ = reflink_copy(&snap_ci, &dst).await;
            }
        }
        Workload::Lxc(_) => {
            let snap_lxc = snap_dir.join("lxc");
            if snap_lxc.exists() {
                let dst = svc.data_dir.join("lxc").join(workload_id);
                let _ = fs::remove_dir_all(&dst);
                if let Some(parent) = dst.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                reflink_copy(&snap_lxc, &dst).await?;
            }
        }
        Workload::Oci(_) => {}
    }

    let mut st = (*svc.raft.state()).clone();
    st.workloads
        .insert(workload_id.to_string(), restored_wk.clone());
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| e.to_string())?;
    svc.sync_workload_dns(&svc.raft.state());

    if restart {
        svc.workloads
            .start(workload_id, &restored_wk, &svc.dns_zone, false)
            .await?;
    }
    Ok(())
}

pub fn delete_local_snapshot(
    svc: &ControlService,
    workload_id: &str,
    snap_id: &str,
) -> Result<(), String> {
    svc.snapshots
        .remove_record(workload_id, snap_id)
        .ok_or_else(|| format!("snapshot '{snap_id}' not found"))?;
    let _ = fs::remove_dir_all(svc.snapshots.snap_dir(workload_id, snap_id));
    Ok(())
}

/// Runs once shortly after daemon startup: mounts auto-mount tiered cloud filesystems first,
/// then starts every workload marked `start_on_boot = true`.
pub fn spawn_boot_orchestrator(svc: ControlService) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        if svc.wireguard.is_enabled()
            && let Err(e) = svc.wireguard.apply_live().await
        {
            warn!(error = %e, "auto-start WireGuard VPN on boot failed");
        }
        if svc.vault.is_sealed() {
            info!("vault is sealed — deferring auto cloud mounts until unsealed");
        } else {
            crate::system::cloud_mounts::mount_all_auto_cloud_mounts(&svc).await;
        }

        let targets: Vec<(String, Workload)> = svc
            .raft
            .state()
            .workloads
            .iter()
            .filter(|(_, w)| w.start_on_boot())
            .map(|(id, w)| (id.clone(), w.clone()))
            .collect();

        if targets.is_empty() {
            return;
        }
        let _ = svc.sync_dnsmasq().await;
        for (id, wk) in targets {
            match svc.workloads.start(&id, &wk, &svc.dns_zone, false).await {
                Ok(_) => info!(workload = %id, "auto-started workload on boot"),
                Err(e) => warn!(workload = %id, error = %e, "auto-start on boot failed"),
            }
        }
        svc.tasks.notify_state_changed("workloads");
    });
}
