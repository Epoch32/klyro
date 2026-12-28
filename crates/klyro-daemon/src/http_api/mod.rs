mod alerts;
mod backups;
mod cloud_mounts;
mod cluster;
mod console;
mod databases;
mod databases_ops;
mod disk_ops;
mod display;
mod dns_filter;
mod firewall;
mod games;
mod host;
mod host_manage;
mod host_pci;
mod microseg;
mod nas_files;
mod nas_iscsi;
mod nas_mergerfs;
mod nas_replication;
mod nas_shares;
mod nas_webdav;
mod nas_zfs;
mod networking;
mod observatory;
mod offload;
pub(crate) mod offload_ops;
mod party;
mod party_media;
mod party_upload;
mod car;
mod passes;
mod passes_portal;
mod rbac;
mod rbac_ops;
mod reincarnate;
mod remote_access;
mod router;
mod router_pbr;
mod router_diagnostics;
mod routes;
mod sandboxes;
mod telemetry_ws;
mod vault;
mod wake;
mod wallboard;
mod wasm_functions;
mod wireguard;
mod workload_actions;
mod workload_clone;
mod workload_edit;
mod workload_files;
pub(crate) mod workload_ops;
mod workload_state;
mod workload_storage;
mod workloads;

use self::backups::*;
use self::cloud_mounts::*;
use self::cluster::*;
use self::console::*;
use self::display::*;
use self::dns_filter::*;
use self::firewall::*;
use self::games::*;
use self::host::*;
use self::host_manage::*;
use self::host_pci::*;
use self::networking::*;
use self::offload::*;
use self::offload_ops::*;
use self::reincarnate::*;
use self::router::*;
use self::router_pbr::*;
use self::router_diagnostics::*;
use self::routes::*;
use self::telemetry_ws::*;
use self::wasm_functions::*;
use self::wireguard::*;
use self::workload_actions::*;
use self::workload_clone::*;
use self::workload_edit::*;
use self::workload_files::*;
use self::workload_ops::*;
use self::workload_state::*;
use self::wake::*;
use self::workload_storage::*;
use self::workloads::*;

use crate::service::ControlService;
use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post, put};
use axum::{Json, Router};
use klyro_auth::{AuthErrorBody, auth_router};
use std::path::PathBuf;

pub(crate) type ApiErr = (StatusCode, Json<AuthErrorBody>);

pub(crate) fn api_err(status: StatusCode, msg: impl Into<String>) -> ApiErr {
    (status, Json(AuthErrorBody { error: msg.into() }))
}

macro_rules! role_extractor {
    ($name:ident, $role:expr) => {
        pub(crate) struct $name;

        impl axum::extract::FromRequestParts<ControlService> for $name {
            type Rejection = ApiErr;

            async fn from_request_parts(
                parts: &mut axum::http::request::Parts,
                state: &ControlService,
            ) -> Result<Self, Self::Rejection> {
                state.auth.authorize(&parts.headers, $role).map(|_| Self)
            }
        }
    };
}

role_extractor!(RequireViewer, klyro_auth::Role::Viewer);
role_extractor!(RequireOperator, klyro_auth::Role::Operator);
role_extractor!(RequireAdmin, klyro_auth::Role::Admin);

pub(crate) struct AuthUser(pub klyro_auth::AuthenticatedUser);

impl axum::extract::FromRequestParts<ControlService> for AuthUser {
    type Rejection = ApiErr;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &ControlService,
    ) -> Result<Self, Self::Rejection> {
        state
            .auth
            .authorize(&parts.headers, klyro_auth::Role::Viewer)
            .map(Self)
    }
}

pub(crate) fn extract_client_ip(headers: &axum::http::HeaderMap) -> Option<String> {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty())
    {
        return Some(first.to_string());
    }
    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub(crate) fn subject_from_user(
    user: &klyro_auth::AuthenticatedUser,
    headers: &axum::http::HeaderMap,
) -> klyro_rbac::Subject {
    let legacy_role = match user.role {
        klyro_auth::Role::Viewer => klyro_rbac::LegacyRole::Viewer,
        klyro_auth::Role::Operator => klyro_rbac::LegacyRole::Operator,
        klyro_auth::Role::Admin => klyro_rbac::LegacyRole::Admin,
    };
    let token_id = if user.auth_method == "api_token" {
        Some(user.sub.clone())
    } else {
        None
    };
    klyro_rbac::Subject {
        username: user.username.clone(),
        groups: user.groups.clone(),
        legacy_role,
        token_id,
        source_ip: extract_client_ip(headers),
    }
}

/// Evaluates fine-grained RBAC (`<domain>:<action>`, scope, delegations, time gates, CIDRs).
pub(crate) fn authorize_permission(
    svc: &ControlService,
    headers: &axum::http::HeaderMap,
    permission: &str,
    resource_kind: klyro_rbac::ResourceKind,
    resource_id: Option<&str>,
    consume_use: bool,
) -> Result<klyro_auth::AuthenticatedUser, ApiErr> {
    let user = svc
        .auth
        .authenticate_headers(headers)
        .map_err(|e| api_err(e.status_code(), e.to_string()))?;
    let subject = subject_from_user(&user, headers);
    let source_ip = subject.source_ip.clone();
    let dec = svc.rbac.evaluate(&klyro_rbac::AccessCheckRequest {
        subject,
        permission: permission.to_string(),
        resource_kind,
        resource_id: resource_id.map(ToString::to_string),
        project_id: None,
        now_ms: None,
        consume_use,
    });
    if !dec.allowed {
        svc.rbac.record_audit(
            &user.username,
            permission,
            &format!(
                "{}:{}",
                resource_kind.as_str(),
                resource_id.unwrap_or("*")
            ),
            if dec.time_gate_blocked {
                "time_gated"
            } else {
                "deny"
            },
            &dec.reason,
            source_ip.as_deref(),
        );
        return Err(api_err(StatusCode::FORBIDDEN, dec.reason));
    }
    Ok(user)
}

pub(crate) async fn stream_file_body(
    path: &std::path::Path,
) -> std::io::Result<(axum::body::Body, Option<u64>)> {
    let file = tokio::fs::File::open(path).await?;
    let len = file.metadata().await.ok().map(|m| m.len());
    let stream = futures_util::stream::try_unfold(file, |mut f| async move {
        let mut buf = vec![0u8; 64 * 1024];
        let n = tokio::io::AsyncReadExt::read(&mut f, &mut buf).await?;
        if n == 0 {
            Ok::<_, std::io::Error>(None)
        } else {
            buf.truncate(n);
            Ok(Some((axum::body::Bytes::from(buf), f)))
        }
    });
    Ok((axum::body::Body::from_stream(stream), len))
}

async fn http_health() -> &'static str {
    "ok\n"
}

fn resolve_web_root() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("KLYRO_WEB_DIR").map(PathBuf::from),
        Some(PathBuf::from("web/dist")),
        Some(PathBuf::from("/usr/share/klyro/web")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.join("index.html").is_file())
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

async fn serve_web_ui(uri: Uri) -> Response {
    let req_path = uri.path();
    if req_path.starts_with("/v1/") || req_path.starts_with("/auth/") {
        return api_err(StatusCode::NOT_FOUND, "endpoint not found").into_response();
    }
    let Some(root) = resolve_web_root() else {
        return (
            StatusCode::OK,
            [(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"))],
            "Klyro daemon is running. Build web UI with: npm run build --prefix web\n",
        )
            .into_response();
    };

    let rel = req_path.trim_start_matches('/');
    if rel.contains("..") || rel.contains('\\') {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let candidate = if rel.is_empty() {
        root.join("index.html")
    } else {
        let p = root.join(rel);
        if p.is_file() { p } else { root.join("index.html") }
    };

    match tokio::fs::read(&candidate).await {
        Ok(bytes) => {
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static(content_type_for(&candidate)),
            );
            let cache = if rel.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(cache));
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(crate) fn sse_no_buffer_headers() -> [(axum::http::header::HeaderName, HeaderValue); 2] {
    [
        (
            CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-transform"),
        ),
        (
            axum::http::header::HeaderName::from_static("x-accel-buffering"),
            HeaderValue::from_static("no"),
        ),
    ]
}

pub fn build_http_router(svc: ControlService) -> Router {
    let auth_routes = auth_router(svc.auth.clone());
    let api_routes = Router::new()
        .route("/healthz", get(http_health))
        .route("/v1/status", get(http_status))
        .route("/v1/telemetry/ws", get(http_telemetry_ws))
        .route("/v1/host", get(http_host))
        .route("/v1/host/components/install", post(http_install_component))
        .route("/v1/host/services/{name}/{action}", post(http_control_service))
        .route("/v1/host/systemd", get(http_list_systemd))
        .route("/v1/host/systemd/{unit}/logs", get(http_systemd_logs))
        .route("/v1/host/systemd/{unit}/{action}", post(http_control_systemd))
        .route("/v1/host/packages", get(http_list_packages))
        .route("/v1/host/packages/refresh", post(http_refresh_packages))
        .route("/v1/host/packages/upgrade", post(http_upgrade_packages))
        .route("/v1/host/packages/manage", post(http_manage_packages))
        .route("/v1/host/processes", get(http_list_processes))
        .route("/v1/host/processes/{pid}/signal", post(http_signal_process))
        .route("/v1/host/power", post(http_host_power))
        .route("/v1/host/disks", get(http_list_disks))
        .route("/v1/host/disks/mount", post(http_mount_disk))
        .route("/v1/host/disks/unmount", post(http_unmount_disk))
        .route("/v1/host/pci", get(http_list_host_pci))
        .route("/v1/host/pci/{addr}/vfio", post(http_set_host_pci_vfio))
        .route("/v1/host/logs", get(http_host_logs))
        .route("/v1/host/logs/stream", get(http_host_logs_stream))
        .route("/v1/firewall", get(http_get_firewall))
        .route("/v1/firewall/config", put(http_update_firewall_config))
        .route("/v1/firewall/rules", post(http_add_firewall_rule))
        .route("/v1/firewall/rules/{id}", delete(http_delete_firewall_rule))
        .route("/v1/firewall/forwards", post(http_add_port_forward))
        .route("/v1/firewall/forwards/{id}", delete(http_delete_port_forward))
        .route("/v1/firewall/apply", post(http_apply_firewall))
        .route("/v1/router", get(http_get_router))
        .route("/v1/router/validate", post(http_validate_router))
        .route("/v1/router/apply", post(http_apply_router))
        .route("/v1/router/vlans", post(http_create_router_vlan))
        .route(
            "/v1/router/vlans/{id}",
            put(http_update_router_vlan).delete(http_delete_router_vlan),
        )
        .route("/v1/router/zones", post(http_create_router_zone))
        .route(
            "/v1/router/zones/{id}",
            put(http_update_router_zone).delete(http_delete_router_zone),
        )
        .route("/v1/router/zone-policies", post(http_create_zone_policy))
        .route("/v1/router/zone-policies/{id}", delete(http_delete_zone_policy))
        .route("/v1/router/static-routes", post(http_create_static_route))
        .route(
            "/v1/router/static-routes/{id}/toggle",
            post(http_toggle_static_route),
        )
        .route("/v1/router/static-routes/{id}", delete(http_delete_static_route))
        .route("/v1/router/vpn-gateways", post(http_create_vpn_gateway))
        .route("/v1/router/vpn-gateways/{id}/toggle", post(http_toggle_vpn_gateway))
        .route("/v1/router/vpn-gateways/{id}", delete(http_delete_vpn_gateway))
        .route("/v1/router/policy-routes", post(http_create_policy_route))
        .route(
            "/v1/router/policy-routes/{id}/toggle",
            post(http_toggle_policy_route),
        )
        .route("/v1/router/policy-routes/{id}", delete(http_delete_policy_route))
        .route("/v1/router/dhcp/leases", get(http_list_dhcp_leases))
        .route("/v1/router/dhcp/reservations", post(http_create_dhcp_reservation))
        .route(
            "/v1/router/dhcp/reservations/{id}",
            delete(http_delete_dhcp_reservation),
        )
        .route("/v1/router/qos", post(http_create_qos_rule))
        .route("/v1/router/qos/{id}/toggle", post(http_toggle_qos_rule))
        .route("/v1/router/qos/{id}", delete(http_delete_qos_rule))
        .route("/v1/router/conntrack", get(http_list_conntrack))
        .route("/v1/router/conntrack/drop", post(http_drop_conntrack))
        .route("/v1/router/pcap", post(http_capture_pcap))
        .route("/v1/vpn/wireguard", get(http_get_wireguard))
        .route("/v1/vpn/wireguard/config", put(http_update_wireguard_config))
        .route("/v1/vpn/wireguard/peers", post(http_create_wireguard_peer))
        .route("/v1/vpn/wireguard/peers/{id}", delete(http_delete_wireguard_peer))
        .route("/v1/vpn/wireguard/peers/{id}/toggle", post(http_toggle_wireguard_peer))
        .route("/v1/tasks", get(http_list_tasks))
        .route("/v1/events", get(http_events_sse))
        .route("/v1/telemetry", get(http_telemetry))
        .route("/v1/networks", get(http_list_networks).post(http_create_network))
        .route("/v1/networks/{name}", delete(http_delete_network))
        .route("/v1/networks/dns/records", post(http_upsert_dns_record))
        .route("/v1/networks/dns/records/{fqdn}", delete(http_delete_dns_record))
        .route("/v1/networks/dns/config", put(http_update_dns_config))
        .route("/v1/networks/dns/reload", post(http_reload_dns))
        .route("/v1/networking/dns-filter", get(http_get_dns_filter))
        .route("/v1/networking/dns-filter/config", put(http_update_dns_filter))
        .route("/v1/networking/dns-filter/lists", post(http_upsert_blocklist))
        .route("/v1/networking/dns-filter/lists/{id}", delete(http_delete_blocklist))
        .route("/v1/networking/dns-filter/sync", post(http_sync_blocklists))
        .route("/v1/networking/dns-filter/queries", get(http_dns_query_log))
        .route("/v1/routes", get(http_list_routes).post(http_upsert_route))
        .route("/v1/routes/config", put(http_update_routes_config))
        .route("/v1/routes/tls", put(http_update_routes_tls))
        .route("/v1/routes/reload", post(http_reload_routes))
        .route("/v1/routes/{hostname}", put(http_update_route).delete(http_delete_route))
        .route("/v1/storage", get(http_storage))
        .route("/v1/images/registry", get(http_search_registry))
        .route("/v1/images/oci-tags", get(http_oci_tags))
        .route("/v1/images/pull", post(http_pull_image))
        .route("/v1/images/{name}", delete(http_delete_image))
        .route("/v1/offloads", get(http_offloads).post(http_create_offload))
        .route("/v1/offloads/{id}", delete(http_delete_offload))
        .route("/v1/offloads/{id}/credentials", get(http_get_offload_credentials))
        .route("/v1/offloads/{id}/credentials/rotate", post(http_rotate_offload_credentials))
        .route(
            "/v1/offloads/{id}/objects",
            get(http_list_offload_objects).post(http_upload_offload_object),
        )
        .route(
            "/v1/offloads/{id}/objects/{*key}",
            get(http_download_offload_object).delete(http_delete_offload_object),
        )
        .route("/v1/offloads/{id}/cache/clear", post(http_clear_offload_cache))
        .route("/v1/offloads/{id}/spend/reset", post(http_reset_offload_spend))
        .route("/v1/providers", post(http_create_provider))
        .route("/v1/providers/{id}", delete(http_delete_provider))
        .route("/v1/providers/{id}/test", post(http_test_provider))
        .route("/v1/backups", get(http_list_backups).post(http_create_backup))
        .route("/v1/backups/{id}", delete(http_delete_backup))
        .route("/v1/backups/{id}/restore", post(http_restore_backup))
        .route("/v1/backups/schedules", post(http_create_backup_schedule))
        .route("/v1/backups/schedules/{id}", delete(http_delete_backup_schedule))
        .route("/v1/cloud-mounts", get(http_list_cloud_mounts).post(http_create_cloud_mount))
        .route("/v1/cloud-mounts/{route_id}", delete(http_delete_cloud_mount))
        .route("/v1/cloud-mounts/{route_id}/mount", post(http_mount_cloud_route))
        .route("/v1/cloud-mounts/{route_id}/unmount", post(http_unmount_cloud_route))
        .route("/v1/cluster/nodes", get(http_cluster_nodes))
        .route("/v1/cluster/join", post(http_join_cluster))
        .route("/v1/cluster/join-token", post(http_join_token))
        .route("/v1/games/catalog", get(http_games_catalog))
        .route("/v1/games/steam/lookup", get(http_games_steam_lookup))
        .route("/v1/games", get(http_list_game_servers).post(http_create_game_server))
        .route(
            "/v1/games/{id}",
            get(http_get_game_server)
                .put(http_update_game_server)
                .delete(http_delete_game_server),
        )
        .route("/v1/games/{id}/action", post(http_game_server_action))
        .route("/v1/games/{id}/satisfactory/claim", post(http_satisfactory_claim))
        .route("/v1/games/{id}/logs", get(http_game_server_logs))
        .route(
            "/v1/games/{id}/files",
            get(http_read_game_file).put(http_write_game_file),
        )
        .route("/v1/workloads", get(http_list_workloads).post(http_create_workload))
        .route("/v1/workloads/import-compose", post(http_import_compose))
        .route("/v1/workloads/{id}", put(http_update_workload).delete(http_delete_workload))
        .route("/v1/workloads/{id}/inspect", get(http_inspect_workload))
        .route("/v1/workloads/{id}/metrics", get(http_workload_metrics))
        .route("/v1/workloads/{id}/ports", get(http_detect_workload_ports))
        .route("/v1/workloads/{id}/pull-recreate", post(http_pull_recreate_oci))
        .route("/v1/workloads/{id}/migrate", post(http_migrate_workload))
        .route(
            "/v1/workloads/{id}/snapshots",
            get(http_list_workload_snapshots).post(http_create_workload_snapshot),
        )
        .route(
            "/v1/workloads/{id}/snapshots/{snap_id}",
            delete(http_delete_workload_snapshot),
        )
        .route(
            "/v1/workloads/{id}/snapshots/{snap_id}/rollback",
            post(http_rollback_workload_snapshot),
        )
        .route("/v1/workloads/{id}/cloud-init", put(http_update_cloud_init))
        .route("/v1/workloads/{id}/logs", get(http_workload_logs))
        .route("/v1/workloads/{id}/logs/stream", get(http_workload_logs_stream))
        .route("/v1/workloads/{id}/display/info", get(http_workload_display_info))
        .route("/v1/workloads/{id}/display/ws", get(http_workload_display_ws))
        .route("/v1/workloads/{id}/start", post(http_start_workload))
        .route("/v1/workloads/{id}/stop", post(http_stop_workload))
        .route("/v1/workloads/{id}/restart", post(http_restart_workload))
        .route("/v1/workloads/{id}/pause", post(http_pause_workload))
        .route("/v1/workloads/{id}/resume", post(http_resume_workload))
        .route("/v1/workloads/{id}/sleep", post(http_sleep_workload))
        .route("/v1/workloads/{id}/wake", post(http_wake_workload))
        .route(
            "/v1/workloads/{id}/sleep-policy",
            get(http_get_sleep_policy).put(http_update_sleep_policy),
        )
        .route("/_klyro/wake", any(http_wake_proxy_entry))
        .route("/_klyro/wake-status", get(http_wake_status))
        .route(
            "/v1/workloads/{id}/checkpoints",
            get(http_list_checkpoints).post(http_create_checkpoint),
        )
        .route(
            "/v1/workloads/{id}/checkpoints/{ckpt_id}",
            delete(http_delete_checkpoint),
        )
        .route(
            "/v1/workloads/{id}/checkpoints/{ckpt_id}/restore",
            post(http_restore_checkpoint),
        )
        .route(
            "/v1/workloads/{id}/checkpoints/{ckpt_id}/branch",
            post(http_branch_checkpoint),
        )
        .route("/v1/workloads/{id}/clone", post(http_clone_workload))
        .route("/v1/workloads/{id}/save-template", post(http_save_workload_template))
        .route("/v1/workloads/{id}/mounts/quick-share", post(http_quick_share_mount))
        .route("/v1/workloads/{id}/files/roots", get(http_workload_file_roots))
        .route(
            "/v1/workloads/{id}/files",
            get(http_list_workload_files).delete(http_delete_workload_file),
        )
        .route("/v1/workloads/{id}/files/read", get(http_read_workload_file))
        .route("/v1/workloads/{id}/files/write", put(http_write_workload_file))
        .route("/v1/workloads/{id}/files/mkdir", post(http_mkdir_workload_file))
        .route("/v1/workloads/{id}/files/download", get(http_download_workload_file))
        .route(
            "/v1/workloads/{id}/files/upload",
            post(http_upload_workload_file)
                .layer(axum::extract::DefaultBodyLimit::max(50 * 1024 * 1024)),
        )
        .route("/v1/console/sessions", get(http_list_console_sessions).post(http_create_console_session))
        .route("/v1/console/sessions/{id}/stream", get(http_console_stream))
        .route("/v1/console/sessions/{id}/ws", get(http_console_ws))
        .route("/v1/console/sessions/{id}/input", post(http_console_input))
        .route("/v1/console/sessions/{id}", delete(http_close_console_session))
        .route("/v1/secrets", get(http_list_secrets).post(http_put_secret))
        .route("/v1/secrets/{*path}", delete(http_delete_secret))
        .route("/v1/manifests/apply", post(http_apply_manifests))
        .route("/v1/updates/check", get(http_check_updates))
        .route("/v1/updates/apply", post(http_apply_updates))
        .route("/v1/updates/channel", post(http_set_channel))
        .route("/v1/updates/snapshots", get(http_list_snapshots))
        .route("/v1/updates/rollback", post(http_rollback_update))
        .route("/v1/tokens", get(http_list_tokens).post(http_create_token))
        .route("/v1/tokens/{id}", delete(http_delete_token))
        .route("/v1/system/recovery/status", get(http_recovery_status))
        .route("/v1/system/recovery/export", post(http_export_recovery))
        .route("/v1/system/recovery/restore", post(http_restore_recovery))
        .route("/v1/functions", get(http_list_functions).post(http_upsert_function))
        .route("/v1/functions/{id}", delete(http_delete_function))
        .route("/v1/functions/{id}/invoke", post(http_invoke_function))
        .route("/edge/{id}", any(http_edge_gateway))
        .merge(disk_ops::disk_ops_router())
        .merge(nas_zfs::zfs_router())
        .merge(nas_mergerfs::pooling_router())
        .merge(nas_shares::shares_router())
        .merge(nas_webdav::webdav_router())
        .merge(nas_files::nas_files_router())
        .merge(nas_replication::replication_router())
        .merge(nas_iscsi::iscsi_router())
        .merge(observatory::observatory_router())
        .merge(alerts::alerts_router())
        .merge(sandboxes::sandboxes_router())
        .merge(microseg::microseg_router())
        .merge(remote_access::remote_access_router())
        .merge(party::party_router())
        .merge(passes::passes_router())
        .merge(car::car_router())
        .merge(wallboard::wallboard_router())
        .merge(vault::vault_router())
        .merge(databases::databases_router())
        .merge(rbac::rbac_router())
        .with_state(svc);

    api_routes.merge(auth_routes).fallback(serve_web_ui)
}
