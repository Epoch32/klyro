use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::reincarnate::{
    apply_reincarnation_payload, collect_reincarnation_payload, open_reincarnation_bundle,
    seal_reincarnation_bundle,
};
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use klyro_core::manifest::OffloadRoute;
use klyro_vault::EncryptedBundle;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ExportRecoveryBody {
    pub passphrase: String,
    #[serde(default)]
    pub s3_route_id: Option<String>,
    #[serde(default)]
    pub s3_key: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RestoreRecoveryBody {
    pub passphrase: String,
    pub bundle: EncryptedBundle,
    #[serde(default)]
    pub dry_run: bool,
}

pub(crate) async fn http_recovery_status(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let summary = collect_reincarnation_payload(&svc).summarize();
    let s3_routes: Vec<String> = svc
        .raft
        .state()
        .offloads
        .iter()
        .filter(|(_, r)| matches!(r, OffloadRoute::S3(_)))
        .map(|(id, _)| id.clone())
        .collect();
    Ok(Json(serde_json::json!({
        "summary": summary,
        "s3_routes": s3_routes,
    })))
}

pub(crate) async fn http_export_recovery(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ExportRecoveryBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let payload = collect_reincarnation_payload(&svc);
    let summary = payload.summarize();
    let bundle = seal_reincarnation_bundle(&payload, body.passphrase.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let filename = format!(
        "klyro-recovery-{}-{}.klyro.json",
        summary.hostname,
        summary.created_at_ms / 1000
    );

    let mut uploaded_s3: Option<String> = None;
    if let Some(route_id) = body.s3_route_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let st = svc.raft.state();
        let Some(OffloadRoute::S3(s3)) = st.offloads.get(route_id) else {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("S3 offload route '{route_id}' not found"),
            ));
        };
        let key = body
            .s3_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("klyro-recovery/{filename}"));
        let bytes = serde_json::to_vec_pretty(&bundle)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        svc.s3_state
            .put_bucket_object(&s3.bucket, &key, "application/json".into(), bytes)
            .await
            .map_err(|(st, _, msg)| api_err(st, format!("S3 upload failed: {msg}")))?;
        uploaded_s3 = Some(format!("s3://{}/{key}", s3.bucket));
    }

    svc.tasks.record_instant(
        "system.recovery_export",
        "Export encrypted appliance recovery bundle",
        &summary.hostname,
        true,
        match &uploaded_s3 {
            Some(uri) => format!("Exported & uploaded encrypted bundle to {uri}"),
            None => format!("Exported encrypted bundle ({filename})"),
        },
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "filename": filename,
        "summary": summary,
        "uploaded_s3": uploaded_s3,
        "bundle": bundle,
    })))
}

pub(crate) async fn http_restore_recovery(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<RestoreRecoveryBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let payload = open_reincarnation_bundle(&body.bundle, body.passphrase.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let summary = apply_reincarnation_payload(&svc, &payload, body.dry_run)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    if !body.dry_run {
        svc.tasks.record_instant(
            "system.recovery_restore",
            format!("Reincarnated appliance state from '{}'", summary.hostname),
            &summary.hostname,
            true,
            format!(
                "Restored {} workload(s), {} secret(s), {} config file(s)",
                summary.workloads,
                summary.secrets,
                summary.data_files.len() + summary.system_files.len()
            ),
        );
        svc.tasks.notify_state_changed("workloads");
        svc.tasks.notify_state_changed("networking");
        svc.tasks.notify_state_changed("host");
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "applied": !body.dry_run,
        "summary": summary,
    })))
}
