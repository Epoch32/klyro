//! Time-Travel Sandboxes: instant CoW workload forks with ephemeral published routes
//! and automatic self-destruct TTL reaping.

use crate::service::ControlService;
use crate::system::now_unix_ms;
use crate::system::routes::PublishedRoute;
use klyro_core::manifest::Workload;
use klyro_core::types::Identifier;
use klyro_raft::StateCommand;
use klyro_vmm::cloud_init::CloudInitConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

const MAX_TTL_MINUTES: u32 = 7 * 24 * 60; // 7 days max
const MIN_TTL_MINUTES: u32 = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxLease {
    pub workload_id: String,
    pub source_id: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub ttl_minutes: u32,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_hostname: Option<String>,
    #[serde(default)]
    pub disk_cloned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SandboxLeaseView {
    #[serde(flatten)]
    pub lease: SandboxLease,
    pub remaining_secs: i64,
    pub expired: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ForkSandboxRequest {
    #[serde(default)]
    pub sandbox_id: Option<String>,
    #[serde(default = "default_ttl_minutes")]
    pub ttl_minutes: u32,
    #[serde(default)]
    pub note: String,
    #[serde(default = "klyro_core::default_true")]
    pub start_now: bool,
    #[serde(default)]
    pub publish_route: bool,
    #[serde(default)]
    pub route_hostname: Option<String>,
    #[serde(default)]
    pub route_port: Option<u16>,
}

fn default_ttl_minutes() -> u32 {
    120
}

#[derive(Debug, Clone, Serialize)]
pub struct ForkSandboxResult {
    pub lease: SandboxLeaseView,
    pub started: bool,
    pub route_error: Option<String>,
}

#[derive(Clone)]
pub struct SandboxManager {
    file_path: PathBuf,
    leases: Arc<RwLock<BTreeMap<String, SandboxLease>>>,
}

impl SandboxManager {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("sandboxes.json");
        let list: Vec<SandboxLease> = klyro_core::util::load_json_or_default(&file_path);
        let map = list
            .into_iter()
            .map(|l| (l.workload_id.clone(), l))
            .collect();
        Self {
            file_path,
            leases: Arc::new(RwLock::new(map)),
        }
    }

    fn persist_locked(&self, map: &BTreeMap<String, SandboxLease>) -> Result<(), String> {
        let list: Vec<&SandboxLease> = map.values().collect();
        klyro_core::util::save_json_atomic(&self.file_path, &list, None)
    }

    pub fn list(&self) -> Vec<SandboxLeaseView> {
        let now = now_unix_ms();
        let map = self.leases.read().expect("sandboxes read");
        let mut views: Vec<SandboxLeaseView> = map
            .values()
            .cloned()
            .map(|lease| to_view(lease, now))
            .collect();
        views.sort_by_key(|v| v.lease.expires_at_ms);
        views
    }

    pub fn get(&self, workload_id: &str) -> Option<SandboxLease> {
        self.leases
            .read()
            .expect("sandboxes read")
            .get(workload_id)
            .cloned()
    }

    pub fn record(&self, lease: SandboxLease) -> Result<SandboxLeaseView, String> {
        let now = now_unix_ms();
        let mut map = self.leases.write().expect("sandboxes write");
        map.insert(lease.workload_id.clone(), lease.clone());
        self.persist_locked(&map)?;
        Ok(to_view(lease, now))
    }

    /// Extends a sandbox's self-destruct timer by `extra_minutes` (clamped to 7 days from now).
    pub fn extend(&self, workload_id: &str, extra_minutes: u32) -> Result<SandboxLeaseView, String> {
        let add = extra_minutes.clamp(MIN_TTL_MINUTES, MAX_TTL_MINUTES);
        let now = now_unix_ms();
        let max_expiry = now.saturating_add(u64::from(MAX_TTL_MINUTES) * 60_000);
        let mut map = self.leases.write().expect("sandboxes write");
        let lease = map
            .get_mut(workload_id)
            .ok_or_else(|| format!("sandbox '{workload_id}' not found"))?;
        let base = lease.expires_at_ms.max(now);
        lease.expires_at_ms = base
            .saturating_add(u64::from(add) * 60_000)
            .min(max_expiry);
        lease.ttl_minutes = lease.ttl_minutes.saturating_add(add).min(MAX_TTL_MINUTES);
        let updated = lease.clone();
        self.persist_locked(&map)?;
        Ok(to_view(updated, now))
    }

    /// Cancels the self-destruct lease so the sandbox becomes a permanent workload.
    pub fn promote(&self, workload_id: &str) -> Result<SandboxLease, String> {
        let mut map = self.leases.write().expect("sandboxes write");
        let removed = map
            .remove(workload_id)
            .ok_or_else(|| format!("sandbox '{workload_id}' not found"))?;
        self.persist_locked(&map)?;
        Ok(removed)
    }

    /// Removes a lease if present (used on manual deletion or incineration).
    pub fn remove(&self, workload_id: &str) -> Option<SandboxLease> {
        let mut map = self.leases.write().expect("sandboxes write");
        let removed = map.remove(workload_id);
        if removed.is_some() {
            let _ = self.persist_locked(&map);
        }
        removed
    }

    pub fn expired_ids(&self, now_ms: u64) -> Vec<String> {
        self.leases
            .read()
            .expect("sandboxes read")
            .values()
            .filter(|l| now_ms >= l.expires_at_ms)
            .map(|l| l.workload_id.clone())
            .collect()
    }
}

fn to_view(lease: SandboxLease, now_ms: u64) -> SandboxLeaseView {
    let diff_ms = lease.expires_at_ms as i128 - now_ms as i128;
    let remaining_secs = (diff_ms / 1000) as i64;
    SandboxLeaseView {
        expired: diff_ms <= 0,
        remaining_secs: remaining_secs.max(0),
        lease,
    }
}

pub(crate) fn generate_sandbox_id(source_id: &str, salt: u64) -> String {
    let suffix = format!("{:04x}", (salt ^ (salt >> 16)) & 0xffff);
    let max_prefix = 24usize;
    let clean: String = source_id
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-')
        .take(max_prefix)
        .collect();
    let base = if clean.is_empty() || !clean.as_bytes()[0].is_ascii_lowercase() {
        "sbx".to_string()
    } else {
        clean
    };
    format!("{base}_sbx_{suffix}")
}

/// Forks an existing VM, LXC, or OCI workload into an isolated Time-Travel Sandbox
/// with instant CoW disk/rootfs cloning, optional ephemeral Caddy route, and TTL countdown.
pub async fn fork_workload_sandbox(
    svc: &ControlService,
    source_id: &str,
    req: ForkSandboxRequest,
) -> Result<ForkSandboxResult, String> {
    let ttl_minutes = req.ttl_minutes.clamp(MIN_TTL_MINUTES, MAX_TTL_MINUTES);
    let now = now_unix_ms();

    let mut st = (*svc.raft.state()).clone();
    let Some(source) = st.workloads.get(source_id).cloned() else {
        return Err(format!("source workload '{source_id}' not found"));
    };

    let sandbox_id = match req.sandbox_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => custom.to_string(),
        None => generate_sandbox_id(source_id, now),
    };
    Identifier::parse(&sandbox_id).map_err(|e| format!("invalid sandbox_id: {e}"))?;
    if st.workloads.contains_key(&sandbox_id) {
        return Err(format!("workload '{sandbox_id}' already exists"));
    }

    let mut cloned = source;
    let mut disk_cloned = false;
    match &mut cloned {
        Workload::Vm(vm) => {
            vm.dns_name = None;
            vm.start_on_boot = false;
            if let Some(ci_map) = &vm.cloud_init {
                let mut ci = CloudInitConfig::from_manifest_map(ci_map);
                ci.hostname = sandbox_id.replace('_', "-");
                vm.cloud_init = Some(ci.to_manifest_map());
            }
            let src_disk = svc.data_dir.join("disks").join(format!("{source_id}.raw"));
            let dst_disk = svc.data_dir.join("disks").join(format!("{sandbox_id}.raw"));
            if tokio::fs::try_exists(&src_disk).await.unwrap_or(false) {
                crate::workloads::live_state::cow_copy_file(&src_disk, &dst_disk).await?;
                disk_cloned = true;
            }
        }
        Workload::Lxc(lxc) => {
            lxc.dns_name = None;
            lxc.start_on_boot = false;
            let src_rootfs = svc.data_dir.join("lxc").join(source_id).join("rootfs");
            let dst_dir = svc.data_dir.join("lxc").join(&sandbox_id);
            let dst_rootfs = dst_dir.join("rootfs");
            if tokio::fs::try_exists(&src_rootfs).await.unwrap_or(false) {
                tokio::fs::create_dir_all(&dst_dir)
                    .await
                    .map_err(|e| format!("mkdir sandbox rootfs: {e}"))?;
                let out = Command::new("cp")
                    .args(["-a", "--reflink=auto"])
                    .arg(&src_rootfs)
                    .arg(&dst_rootfs)
                    .output()
                    .await
                    .map_err(|e| format!("failed to CoW clone LXC rootfs: {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "LXC sandbox clone failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
                disk_cloned = true;
            }
        }
        Workload::Oci(oci) => {
            oci.dns_name = None;
            oci.start_on_boot = false;
        }
    }

    st.workloads.insert(sandbox_id.clone(), cloned.clone());
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| e.to_string())?;
    svc.sync_workload_dns(&svc.raft.state());
    let _ = svc.sync_dnsmasq().await;

    let mut started = false;
    if req.start_now
        && svc
            .workloads
            .start(&sandbox_id, &cloned, &svc.dns_zone, false)
            .await
            .is_ok()
    {
        started = true;
    }

    let mut published_hostname = None;
    let mut route_error = None;
    if req.publish_route {
        let plan_ip = svc
            .workloads
            .plan(&sandbox_id, &cloned)
            .map(|p| p.ip.to_string())
            .ok();
        let parent_route = svc
            .routes
            .list()
            .into_iter()
            .find(|r| r.workload_id.as_deref() == Some(source_id));

        let desired_host = req
            .route_hostname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                parent_route.as_ref().and_then(|pr| {
                    let (_, domain) = pr.hostname.split_once('.')?;
                    Some(format!("{}.{domain}", sandbox_id.replace('_', "-")))
                })
            });
        let desired_port = req
            .route_port
            .filter(|&p| p > 0)
            .or_else(|| parent_route.as_ref().map(|pr| pr.upstream_port));

        if let (Some(ip), Some(hostname), Some(port)) = (plan_ip, desired_host, desired_port) {
            let new_route = PublishedRoute {
                hostname: hostname.clone(),
                workload_id: Some(sandbox_id.clone()),
                upstream_host: ip,
                upstream_port: port,
                upstream_scheme: parent_route
                    .as_ref()
                    .map(|pr| pr.upstream_scheme.clone())
                    .unwrap_or_else(|| "http".into()),
                tls_insecure_skip_verify: parent_route
                    .as_ref()
                    .map(|pr| pr.tls_insecure_skip_verify)
                    .unwrap_or(false),
                protect_sso: parent_route.as_ref().map(|pr| pr.protect_sso).unwrap_or(false),
                tls_internal: parent_route
                    .as_ref()
                    .map(|pr| pr.tls_internal)
                    .unwrap_or(false),
                enabled: true,
                wake_on_http: false,
                idle_sleep_mins: None,
                created_at_ms: now,
            };
            match svc.routes.upsert(new_route).await {
                Ok(saved) => {
                    published_hostname = Some(saved.hostname);
                    svc.tasks.notify_state_changed("networking");
                }
                Err(e) => route_error = Some(e),
            }
        } else {
            route_error = Some(
                "specify route_hostname + route_port (or publish a route on the parent workload)"
                    .into(),
            );
        }
    }

    let lease = SandboxLease {
        workload_id: sandbox_id.clone(),
        source_id: source_id.to_string(),
        created_at_ms: now,
        expires_at_ms: now.saturating_add(u64::from(ttl_minutes) * 60_000),
        ttl_minutes,
        note: req.note.trim().to_string(),
        published_hostname: published_hostname.clone(),
        disk_cloned,
    };
    let view = svc.sandboxes.record(lease)?;

    svc.tasks.record_instant(
        "sandbox.fork",
        format!("Forked sandbox '{sandbox_id}' from '{source_id}' ({ttl_minutes}m TTL)"),
        &sandbox_id,
        true,
        match &published_hostname {
            Some(h) => format!("CoW sandbox ready · https://{h}"),
            None => "CoW sandbox ready with auto-incineration timer".into(),
        },
    );
    svc.tasks.notify_state_changed("workloads");

    Ok(ForkSandboxResult {
        lease: view,
        started,
        route_error,
    })
}

/// Force-stops a sandbox, deletes it from Raft, removes its CoW disk/rootfs/logs,
/// and tears down any auto-published ephemeral Caddy route.
pub async fn incinerate_sandbox(
    svc: &ControlService,
    workload_id: &str,
    reason: &str,
) -> Result<String, String> {
    let lease = svc.sandboxes.remove(workload_id);

    let mut st = (*svc.raft.state()).clone();
    if let Some(wk) = st.workloads.remove(workload_id) {
        let _ = svc.workloads.stop(workload_id, &wk, true).await;
        svc.raft
            .commit(StateCommand::ApplyBundle {
                providers: st.providers,
                offloads: st.offloads,
                workloads: st.workloads,
            })
            .await
            .map_err(|e| e.to_string())?;
        svc.sync_workload_dns(&svc.raft.state());
        let _ = svc.sync_dnsmasq().await;
    } else if lease.is_none() {
        return Err(format!("sandbox '{workload_id}' not found"));
    }

    // Reclaim sandbox disk, cloud-init ISO, LXC rootfs, and logs asynchronously.
    let _ = tokio::fs::remove_file(svc.data_dir.join("disks").join(format!("{workload_id}.raw"))).await;
    let _ = tokio::fs::remove_file(
        svc.data_dir
            .join("disks")
            .join(format!("{workload_id}-cidata.iso")),
    )
    .await;
    let _ = tokio::fs::remove_dir_all(svc.data_dir.join("lxc").join(workload_id)).await;
    let _ = tokio::fs::remove_file(svc.data_dir.join("logs").join(format!("{workload_id}.log"))).await;

    if let Some(hostname) = lease.as_ref().and_then(|l| l.published_hostname.as_deref()) {
        let _ = svc.routes.remove(hostname).await;
        svc.tasks.notify_state_changed("networking");
    }

    let msg = format!("Incinerated sandbox '{workload_id}' ({reason})");
    svc.tasks
        .record_instant("sandbox.incinerate", msg.clone(), workload_id, true, reason);
    svc.tasks.notify_state_changed("workloads");
    info!("{msg}");
    Ok(msg)
}

/// Background reaper waking every 15 seconds to incinerate expired Time-Travel Sandboxes.
pub fn spawn_sandbox_reaper(svc: ControlService) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        loop {
            interval.tick().await;
            let expired = svc.sandboxes.expired_ids(now_unix_ms());
            for id in expired {
                if let Err(err) = incinerate_sandbox(&svc, &id, "TTL expired").await {
                    warn!("failed to incinerate expired sandbox '{id}': {err}");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_identifiers_for_sandbox_forks() {
        let id = generate_sandbox_id("jellyfin-prod", 0x1234_5678);
        assert!(Identifier::parse(&id).is_ok(), "invalid id: {id}");
        assert!(id.starts_with("jellyfin-prod_sbx_"));
    }

    #[test]
    fn manages_sandbox_ttl_extend_expire_and_promote() {
        let dir = std::env::temp_dir().join(format!("klyro_sandbox_test_{}", now_unix_ms()));
        let _ = std::fs::remove_dir_all(&dir);
        let mgr = SandboxManager::open(&dir);

        let base = now_unix_ms();
        mgr.record(SandboxLease {
            workload_id: "app_sbx_0001".into(),
            source_id: "app".into(),
            created_at_ms: base,
            expires_at_ms: base + 60_000,
            ttl_minutes: 1,
            note: "upgrade test".into(),
            published_hostname: Some("app-sbx.home.arpa".into()),
            disk_cloned: true,
        })
        .unwrap();

        assert!(mgr.expired_ids(base + 30_000).is_empty());
        assert_eq!(mgr.expired_ids(base + 120_000), vec!["app_sbx_0001"]);

        let ext = mgr.extend("app_sbx_0001", 60).unwrap();
        assert!(ext.remaining_secs >= 3500);

        let promoted = mgr.promote("app_sbx_0001").unwrap();
        assert_eq!(promoted.source_id, "app");
        assert!(mgr.list().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
