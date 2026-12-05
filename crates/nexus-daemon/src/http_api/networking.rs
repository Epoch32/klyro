use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::probe_host_interfaces;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use nexus_auth::Role;
use nexus_core::types::NetworkRef;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(crate) struct CreateNetworkBody {
    name: String,
    cidr: String,
}

#[derive(Deserialize)]
pub(crate) struct UpsertDnsRecordBody {
    fqdn: String,
    ip: String,
}

#[derive(Deserialize)]
pub(crate) struct UpdateDnsConfigBody {
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    upstream_servers: Option<Vec<String>>,
    #[serde(default)]
    enable_dhcp: Option<bool>,
}

pub(crate) async fn http_list_networks(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let pools = svc.workloads.ipam().snapshot();
    let networks: Vec<serde_json::Value> = pools
        .into_iter()
        .map(|(name, pool)| {
            let allocations: Vec<serde_json::Value> = pool
                .allocations()
                .into_iter()
                .map(|(owner, ip)| serde_json::json!({ "owner": owner, "ip": ip.to_string() }))
                .collect();
            serde_json::json!({
                "name": name,
                "cidr": pool.cidr(),
                "gateway": pool.gateway().to_string(),
                "prefix_len": pool.prefix_len(),
                "capacity": pool.capacity(),
                "allocated_count": allocations.len(),
                "allocations": allocations,
                "builtin": name == "sdn.default",
            })
        })
        .collect();

    let dns_settings = svc.dnsmasq.settings();
    let mut record_map: BTreeMap<String, (String, &'static str)> = BTreeMap::new();
    for (fqdn, ip) in svc.dns_zone.snapshot() {
        record_map.insert(fqdn, (ip.to_string(), "workload"));
    }
    for (fqdn, ip) in &dns_settings.custom_records {
        record_map.insert(fqdn.clone(), (ip.clone(), "custom"));
    }

    let dns_records: Vec<serde_json::Value> = record_map
        .into_iter()
        .map(|(fqdn, (ip, source))| {
            serde_json::json!({
                "fqdn": fqdn,
                "ip": ip,
                "kind": "A",
                "source": source,
            })
        })
        .collect();

    let dnsmasq = svc.dnsmasq.status();
    let interfaces = tokio::task::spawn_blocking(probe_host_interfaces)
        .await
        .unwrap_or_default();

    Ok(Json(serde_json::json!({
        "networks": networks,
        "dns_records": dns_records,
        "offload_gateway": svc.dns_zone.offload_gateway().to_string(),
        "dnsmasq": dnsmasq,
        "interfaces": interfaces,
    })))
}

pub(crate) async fn http_create_network(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateNetworkBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let raw_name = body.name.trim();
    let name = if raw_name.starts_with("sdn.") {
        raw_name.to_string()
    } else {
        format!("sdn.{raw_name}")
    };
    let _ = NetworkRef::parse(&name)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network name: {e}")))?;
    let gw = svc
        .workloads
        .ipam()
        .register_network(&name, body.cidr.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    svc.tasks.record_instant(
        "network.create",
        format!("Create SDN network '{name}'"),
        &name,
        true,
        format!("CIDR {} (gateway {gw})", body.cidr.trim()),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "name": name,
        "cidr": body.cidr.trim(),
        "gateway": gw.to_string(),
    })))
}

pub(crate) async fn http_delete_network(
    State(svc): State<ControlService>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if name == "sdn.default" {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "cannot delete built-in 'sdn.default' network",
        ));
    }
    let deleted = svc.workloads.ipam().remove_network(&name);
    if !deleted {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("network '{name}' not found"),
        ));
    }
    svc.tasks.record_instant(
        "network.delete",
        format!("Delete SDN network '{name}'"),
        &name,
        true,
        "Removed IPAM subnet pool",
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "deleted": name })))
}

pub(crate) async fn http_upsert_dns_record(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertDnsRecordBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (fqdn, ip) = svc
        .dnsmasq
        .upsert_custom_record(&body.fqdn, &body.ip)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.dns_zone.register(&fqdn, ip);
    let dnsmasq = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "dns.upsert",
        format!("Set DNS record '{fqdn}' → {ip}"),
        &fqdn,
        true,
        if dnsmasq.running {
            format!("Reloaded dnsmasq (pid {})", dnsmasq.pid.unwrap_or(0))
        } else {
            "Saved to dns.json".into()
        },
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "fqdn": fqdn,
        "ip": ip.to_string(),
        "dnsmasq": dnsmasq,
    })))
}

pub(crate) async fn http_delete_dns_record(
    State(svc): State<ControlService>,
    Path(fqdn): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let removed = svc
        .dnsmasq
        .remove_custom_record(&fqdn)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !removed {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("custom DNS record '{fqdn}' not found"),
        ));
    }
    svc.dns_zone.remove(&fqdn);
    let dnsmasq = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "dns.delete",
        format!("Delete DNS record '{fqdn}'"),
        &fqdn,
        true,
        "Removed custom record and reloaded dnsmasq",
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "deleted": fqdn,
        "dnsmasq": dnsmasq,
    })))
}

pub(crate) async fn http_update_dns_config(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpdateDnsConfigBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let settings = svc
        .dnsmasq
        .update_config(body.domain, body.upstream_servers, body.enable_dhcp)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let dnsmasq = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "dns.config",
        format!("Update SDN DNS config (.{})", settings.domain),
        &settings.domain,
        dnsmasq.running || !dnsmasq.installed,
        format!(
            "Upstreams: {} · DHCP: {}",
            if settings.upstream_servers.is_empty() {
                "1.1.1.1, 8.8.8.8".into()
            } else {
                settings.upstream_servers.join(", ")
            },
            if settings.enable_dhcp { "on" } else { "off" }
        ),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "settings": settings,
        "dnsmasq": dnsmasq,
    })))
}

pub(crate) async fn http_reload_dns(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let dnsmasq = svc.sync_dnsmasq().await;
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "dnsmasq": dnsmasq })))
}
