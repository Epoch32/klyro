use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use klyro_core::manifest::Workload;
use klyro_raft::StateCommand;
use klyro_sdn::ActiveDhcpLease;
use klyro_vmm::cloud_init::CloudInitConfig;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct UpdateCloudInitBody {
    pub cloud_init: CloudInitConfig,
    #[serde(default)]
    pub reset_disk: bool,
    #[serde(default)]
    pub restart: bool,
}

pub(crate) async fn http_update_cloud_init(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateCloudInitBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let Workload::Vm(vm) = wk else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "cloud-init is only supported on VM workloads",
        ));
    };

    vm.cloud_init = if body.cloud_init.is_active() {
        Some(body.cloud_init.to_manifest_map())
    } else {
        None
    };
    let updated_wk = wk.clone();

    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if body.reset_disk || body.restart {
        let _ = svc.workloads.stop(&id, &updated_wk, false).await;
    }
    if body.reset_disk {
        svc.workloads.reset_vm_disk(&id);
    }
    if body.restart {
        svc.workloads
            .start(&id, &updated_wk, &svc.dns_zone, false)
            .await
            .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    }

    let msg = if body.reset_disk && body.restart {
        format!("Saved cloud-init, reset VM disk, and rebooted '{id}'")
    } else if body.restart {
        format!("Saved cloud-init seed ISO and restarted '{id}'")
    } else {
        format!("Saved cloud-init configuration for '{id}'")
    };
    svc.tasks.record_instant(
        "workload.cloud_init",
        format!("Update cloud-init on '{id}'"),
        &id,
        true,
        &msg,
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

#[derive(Deserialize)]
pub(crate) struct MigrateWorkloadBody {
    pub target_node: u64,
    #[serde(default)]
    pub restart: bool,
}

/// Matches a live dnsmasq DHCP lease to a workload NIC by MAC address first,
/// falling back to exact workload ID / short DNS label when MAC is unknown (e.g. LXC).
pub(crate) fn match_dhcp_lease(
    leases: &[ActiveDhcpLease],
    workload_id: &str,
    dns_name: &str,
    mac: &str,
) -> Option<String> {
    let norm_mac = mac.trim().to_ascii_lowercase();
    if !norm_mac.is_empty()
        && let Some(lease) = leases
            .iter()
            .find(|l| l.mac.trim().eq_ignore_ascii_case(&norm_mac))
    {
        return Some(lease.ip.clone());
    }
    let id_norm = workload_id.trim().to_ascii_lowercase();
    let short_dns = dns_name
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    leases
        .iter()
        .find(|l| {
            let h = l.hostname.trim().to_ascii_lowercase();
            !h.is_empty() && h != "*" && (h == id_norm || (!short_dns.is_empty() && h == short_dns))
        })
        .map(|l| l.ip.clone())
}

pub(crate) fn validate_pci_list(raw: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = crate::system::host_manage::validate_pci_address(trimmed)?;
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}

pub(crate) async fn http_workload_metrics(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let snap = svc.workloads.sample_metrics(&id, &wk);
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_migrate_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<MigrateWorkloadBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let (_, members) = svc.cluster_members();
    if !members.iter().any(|m| m.node_id == body.target_node) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("cluster node '{}' not found", body.target_node),
        ));
    }

    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("workload '{id}' not found"),
        ));
    };
    if matches!(wk, Workload::Kubernetes(_)) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "migrating Kubernetes cluster workloads is not supported",
        ));
    }

    let local_node = svc.raft.status().node_id;
    let from_node = wk.target_node().unwrap_or(local_node);
    let was_running = svc
        .workloads
        .summary(&id, wk)
        .map(|s| s.state == crate::workloads::WorkloadState::Running)
        .unwrap_or(false);

    let mut stopped_local = false;
    if was_running && body.target_node != local_node {
        let _ = svc.workloads.stop(&id, wk, false).await;
        stopped_local = true;
    }

    wk.set_target_node(Some(body.target_node));
    let updated = wk.clone();

    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());

    let mut started_local = false;
    if body.target_node == local_node
        && (body.restart || was_running)
        && svc
            .workloads
            .start(&id, &updated, &svc.dns_zone, false)
            .await
            .is_ok()
    {
        started_local = true;
    }

    let message = if body.target_node == local_node {
        format!("Assigned workload '{id}' to local node-{local_node}")
    } else if stopped_local {
        format!(
            "Stopped local instance and migrated workload '{id}' placement from node-{from_node} to node-{}",
            body.target_node
        )
    } else {
        format!(
            "Migrated workload '{id}' placement from node-{from_node} to node-{}",
            body.target_node
        )
    };
    svc.tasks.record_instant(
        "workload.migrate",
        format!("Migrate '{id}' -> node-{}", body.target_node),
        &id,
        true,
        &message,
    );
    svc.tasks.notify_state_changed("workloads");

    Ok(Json(serde_json::json!({
        "ok": true,
        "workload_id": id,
        "from_node": from_node,
        "target_node": body.target_node,
        "stopped_local": stopped_local,
        "started_local": started_local,
        "message": message,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_lease(mac: &str, ip: &str, hostname: &str) -> ActiveDhcpLease {
        ActiveDhcpLease {
            expires_epoch: 1_900_000_000,
            mac: mac.into(),
            ip: ip.into(),
            hostname: hostname.into(),
            client_id: "*".into(),
        }
    }

    #[test]
    fn matches_dhcp_lease_by_mac_first_then_hostname() {
        let leases = vec![
            sample_lease("52:54:00:aa:bb:cc", "10.42.20.55", "debian"),
            sample_lease("52:54:00:11:22:33", "10.88.0.42", "web_lxc"),
        ];
        assert_eq!(
            match_dhcp_lease(&leases, "vm1", "vm1.klyro", "52:54:00:AA:BB:CC").as_deref(),
            Some("10.42.20.55")
        );
        assert_eq!(
            match_dhcp_lease(&leases, "web_lxc", "web.klyro", "").as_deref(),
            Some("10.88.0.42")
        );
        assert_eq!(match_dhcp_lease(&leases, "other", "", ""), None);
    }

    #[test]
    fn validates_and_dedupes_pci_passthrough_list() {
        let list = vec!["01:00.0".into(), "0000:01:00.0".into(), " 0000:02:00.1 ".into()];
        assert_eq!(
            validate_pci_list(&list).unwrap(),
            vec!["0000:01:00.0", "0000:02:00.1"]
        );
        assert!(validate_pci_list(&["bad-pci".into()]).is_err());
    }
}
