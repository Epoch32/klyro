use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::host_manage::{list_host_pci_devices, set_pci_vfio_binding};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct SetPciVfioBody {
    pub bind: bool,
}

pub(crate) async fn http_list_host_pci(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = tokio::task::spawn_blocking(list_host_pci_devices)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_set_host_pci_vfio(
    State(svc): State<ControlService>,
    Path(addr): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SetPciVfioBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let target_addr = addr.clone();
    let bind = body.bind;
    let message = tokio::task::spawn_blocking(move || set_pci_vfio_binding(&target_addr, bind))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    svc.tasks.record_instant(
        "host.pci_vfio",
        if bind {
            format!("Bind PCI {addr} to vfio-pci")
        } else {
            format!("Release PCI {addr} from vfio-pci")
        },
        &addr,
        true,
        &message,
    );
    svc.tasks.notify_state_changed("host");

    let snap = tokio::task::spawn_blocking(list_host_pci_devices)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": message,
        "pci": snap,
    })))
}
