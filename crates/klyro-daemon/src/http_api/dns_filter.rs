use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::dns_filter::{BlocklistSource, clean_domain};
use crate::system::now_unix_ms;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct UpdateDnsFilterBody {
    pub enabled: Option<bool>,
    pub log_queries: Option<bool>,
    pub allowlist: Option<Vec<String>>,
    pub denylist: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct UpsertBlocklistBody {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct QueryLogParams {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub blocked_only: bool,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_true() -> bool {
    true
}
fn default_limit() -> usize {
    120
}

pub(crate) async fn http_get_dns_filter(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let cfg = svc.dns_filter.config();
    let queries = svc.dns_filter.read_query_log("", false, 60);
    Ok(Json(serde_json::json!({
        "config": cfg,
        "queries": queries,
    })))
}

pub(crate) async fn http_update_dns_filter(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpdateDnsFilterBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let cfg = svc
        .dns_filter
        .mutate_config(|c| {
            if let Some(en) = body.enabled {
                c.enabled = en;
            }
            if let Some(lq) = body.log_queries {
                c.log_queries = lq;
            }
            if let Some(allow) = body.allowlist {
                c.allowlist = allow.into_iter().filter_map(|d| clean_domain(&d)).collect();
            }
            if let Some(deny) = body.denylist {
                c.denylist = deny.into_iter().filter_map(|d| clean_domain(&d)).collect();
            }
            Ok(())
        })
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let _ = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "dns.filter",
        "Updated DNS Ad-Blocker settings",
        "dnsmasq",
        true,
        format!(
            "{} · {} blocked domain(s)",
            if cfg.enabled { "Enabled" } else { "Disabled" },
            cfg.total_blocked_domains
        ),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "config": cfg })))
}

pub(crate) async fn http_upsert_blocklist(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertBlocklistBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let url = body.url.trim().to_string();
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "blocklist URL must start with https:// or http://",
        ));
    }
    let id = if body.id.trim().is_empty() {
        format!("list-{}", now_unix_ms())
    } else {
        body.id.trim().to_string()
    };
    let cfg = svc
        .dns_filter
        .mutate_config(|c| {
            if let Some(existing) = c.lists.iter_mut().find(|l| l.id == id) {
                existing.name = body.name.trim().to_string();
                existing.url = url;
                existing.enabled = body.enabled;
            } else {
                c.lists.push(BlocklistSource {
                    id,
                    name: if body.name.trim().is_empty() {
                        url.clone()
                    } else {
                        body.name.trim().to_string()
                    },
                    url,
                    enabled: body.enabled,
                    domain_count: 0,
                    last_synced_ms: None,
                    last_error: None,
                });
            }
            Ok(())
        })
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let _ = svc.sync_dnsmasq().await;
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "config": cfg })))
}

pub(crate) async fn http_delete_blocklist(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let cfg = svc
        .dns_filter
        .mutate_config(|c| {
            c.lists.retain(|l| l.id != id);
            Ok(())
        })
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let _ = svc.sync_dnsmasq().await;
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "config": cfg })))
}

pub(crate) async fn http_sync_blocklists(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let cfg = svc
        .dns_filter
        .sync_lists()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let _ = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "dns.filter_sync",
        "Synced DNS blocklists",
        "dnsmasq",
        true,
        format!("Compiled {} unique blocked domains", cfg.total_blocked_domains),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "config": cfg })))
}

pub(crate) async fn http_dns_query_log(
    State(svc): State<ControlService>,
    Query(q): Query<QueryLogParams>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = svc.dns_filter.read_query_log(&q.q, q.blocked_only, q.limit);
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}
