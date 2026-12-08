//! HTTP API for Learning-Mode Zero-Trust Microsegmentation.

use super::{ApiErr, RequireAdmin, RequireOperator, RequireViewer, api_err};
use crate::service::ControlService;
use crate::system::alerts::AlertSeverity;
use crate::system::microseg::{
    AddMicrosegRuleRequest, MicrosegMode, reconcile_microseg, resolve_workload_endpoints,
    scan_microseg_once,
};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;

pub(crate) fn microseg_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/networking/microseg", get(http_get_microseg))
        .route("/v1/networking/microseg/mode", put(http_set_mode))
        .route("/v1/networking/microseg/lockdown", post(http_lockdown))
        .route("/v1/networking/microseg/scan", post(http_scan_now))
        .route("/v1/networking/microseg/rules", post(http_add_rule))
        .route(
            "/v1/networking/microseg/rules/{id}",
            patch(http_toggle_rule).delete(http_delete_rule),
        )
        .route(
            "/v1/networking/microseg/violations/{id}/allow",
            post(http_allow_violation),
        )
        .route("/v1/networking/microseg/violations", delete(http_clear_violations))
        .route("/v1/networking/microseg/observed", delete(http_clear_observed))
        .route(
            "/v1/networking/microseg/quarantine/{workload_id}",
            post(http_set_quarantine),
        )
}

#[derive(Deserialize)]
struct SetModeBody {
    mode: MicrosegMode,
    #[serde(default)]
    alert_on_violation: Option<bool>,
}

#[derive(Deserialize)]
struct LockdownBody {
    #[serde(default = "klyro_core::default_true")]
    enforce: bool,
}

#[derive(Deserialize)]
struct ToggleRuleBody {
    enabled: bool,
}

#[derive(Deserialize)]
struct QuarantineBody {
    quarantined: bool,
}

async fn http_get_microseg(
    State(svc): State<ControlService>,
    _auth: RequireViewer,
) -> Json<serde_json::Value> {
    let endpoints = resolve_workload_endpoints(&svc);
    let overview = svc.microseg.overview(endpoints);
    Json(serde_json::to_value(overview).unwrap_or_default())
}

async fn http_set_mode(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    Json(body): Json<SetModeBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.microseg
        .set_mode(body.mode, body.alert_on_violation)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    svc.tasks.record_instant(
        "microseg.mode",
        format!("Zero-Trust Microsegmentation set to '{}'", body.mode.as_str()),
        "microseg",
        reconcile_err.is_none(),
        reconcile_err
            .clone()
            .unwrap_or_else(|| format!("Mode: {}", body.mode.as_str())),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}

async fn http_lockdown(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    body: Option<Json<LockdownBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let enforce = body.map(|b| b.enforce).unwrap_or(true);
    let added = svc
        .microseg
        .lockdown_observed(enforce)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    svc.tasks.record_instant(
        "microseg.lockdown",
        format!(
            "Locked down {added} learned east-west flow(s) ({})",
            if enforce { "enforce" } else { "audit" }
        ),
        "microseg",
        reconcile_err.is_none(),
        reconcile_err
            .clone()
            .unwrap_or_else(|| format!("Promoted {added} observed flow(s) into identity rules")),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "added_rules": added,
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}

async fn http_scan_now(
    State(svc): State<ControlService>,
    _auth: RequireOperator,
) -> Json<serde_json::Value> {
    let violations = scan_microseg_once(&svc).await;
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    Json(serde_json::json!({
        "new_violations": violations.len(),
        "overview": overview,
    }))
}

async fn http_add_rule(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    Json(body): Json<AddMicrosegRuleRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let rule = svc
        .microseg
        .add_rule(body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    svc.tasks.record_instant(
        "microseg.rule",
        format!(
            "Allow {} -> {} ({}:{})",
            rule.src_workload, rule.dst_workload, rule.protocol, rule.dst_port
        ),
        &rule.id,
        true,
        &rule.comment,
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "rule": rule,
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}

async fn http_toggle_rule(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
    Json(body): Json<ToggleRuleBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.microseg
        .toggle_rule(&id, body.enabled)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}

async fn http_delete_rule(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.microseg
        .delete_rule(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}

async fn http_allow_violation(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let rule = svc
        .microseg
        .allow_violation(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    svc.tasks.record_instant(
        "microseg.allow",
        format!(
            "Allowed flow {} -> {} ({}:{})",
            rule.src_workload, rule.dst_workload, rule.protocol, rule.dst_port
        ),
        &rule.id,
        true,
        "Promoted from unexpected flow alert",
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "rule": rule,
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}

async fn http_clear_violations(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.microseg
        .clear_violations()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    Ok(Json(serde_json::json!({ "overview": overview })))
}

async fn http_clear_observed(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.microseg
        .clear_observed()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    Ok(Json(serde_json::json!({ "overview": overview })))
}

async fn http_set_quarantine(
    State(svc): State<ControlService>,
    Path(workload_id): Path<String>,
    _auth: RequireOperator,
    Json(body): Json<QuarantineBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.microseg
        .set_quarantine(&workload_id, body.quarantined)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let reconcile_err = reconcile_microseg(&svc).await.err();
    let overview = svc.microseg.overview(resolve_workload_endpoints(&svc));
    let verb = if body.quarantined {
        "Quarantined"
    } else {
        "Released from quarantine"
    };
    svc.tasks.record_instant(
        "microseg.quarantine",
        format!("{verb} workload '{workload_id}'"),
        &workload_id,
        reconcile_err.is_none(),
        reconcile_err.clone().unwrap_or_else(|| verb.to_string()),
    );
    if body.quarantined {
        svc.alerts
            .emit(
                "microseg",
                &format!("zt:quarantine:{workload_id}"),
                AlertSeverity::Warning,
                format!("Workload '{workload_id}' quarantined"),
                format!("All east-west and forwarded traffic for '{workload_id}' is now dropped."),
            )
            .await;
    }
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "overview": overview,
        "apply_warning": reconcile_err,
    })))
}
