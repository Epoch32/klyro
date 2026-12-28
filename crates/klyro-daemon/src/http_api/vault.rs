use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use klyro_vault::{KeystoreStatus, VaultError};
use serde::Deserialize;

#[derive(Deserialize)]
struct PassphraseBody {
    passphrase: String,
}

#[derive(Deserialize)]
struct DisableSealedBootBody {
    passphrase: String,
    #[serde(default = "klyro_core::default_true")]
    prefer_systemd_creds: bool,
}

#[derive(Deserialize)]
struct ChangePassphraseBody {
    current_passphrase: String,
    new_passphrase: String,
}

#[derive(Deserialize, Default)]
struct MigrateSystemdCredsBody {
    #[serde(default = "default_auto_mode")]
    key_mode: String,
}

fn default_auto_mode() -> String {
    "auto".into()
}

pub(crate) fn vault_error_to_api(err: VaultError) -> ApiErr {
    match err {
        VaultError::AuthFailed => api_err(StatusCode::UNAUTHORIZED, err.to_string()),
        VaultError::Sealed => api_err(StatusCode::LOCKED, err.to_string()),
        VaultError::Crypto(_) => api_err(StatusCode::BAD_REQUEST, err.to_string()),
        VaultError::Io(_) | VaultError::Pki(_) => {
            api_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
        }
    }
}

async fn http_vault_status(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:status", klyro_rbac::ResourceKind::Host, None, false)?;
    let ks = svc.keystore.clone();
    let v = svc.vault.clone();
    let st = tokio::task::spawn_blocking(move || ks.status(&v))
        .await
        .unwrap_or_else(|_| svc.keystore.status(&svc.vault));
    Ok(Json(st))
}

async fn http_vault_unseal(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<PassphraseBody>,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:unseal", klyro_rbac::ResourceKind::Host, None, false)?;
    let ks = svc.keystore.clone();
    let v = svc.vault.clone();
    let pw = body.passphrase;
    let st = tokio::task::spawn_blocking(move || ks.unseal_from_sealed_file(&v, &pw))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(vault_error_to_api)?;
    svc.reconcile_after_unseal().await;
    svc.tasks.record_instant(
        "vault.unseal",
        "Unlocked Klyro Vault",
        "vault",
        true,
        "Master key unsealed into memory and secret-backed engines synced",
    );
    Ok(Json(st))
}

async fn http_vault_seal(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:seal", klyro_rbac::ResourceKind::Host, None, false)?;
    let st = svc
        .keystore
        .seal_live(&svc.vault)
        .map_err(vault_error_to_api)?;
    let _ = svc.sync_offload_engines(&svc.raft.state());
    svc.tasks.record_instant(
        "vault.seal",
        "Sealed Klyro Vault",
        "vault",
        true,
        "Master key zeroized from memory; secret-backed operations paused",
    );
    svc.tasks.notify_state_changed("host");
    svc.tasks.notify_state_changed("offloads");
    Ok(Json(st))
}

async fn http_enable_sealed_boot(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<PassphraseBody>,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:protection", klyro_rbac::ResourceKind::Host, None, false)?;
    let ks = svc.keystore.clone();
    let v = svc.vault.clone();
    let pw = body.passphrase;
    let st = tokio::task::spawn_blocking(move || ks.enable_sealed_boot(&v, &pw))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(vault_error_to_api)?;
    svc.tasks.record_instant(
        "vault.sealed_boot.enable",
        "Enabled Sealed Boot",
        "vault",
        true,
        "Unsealed on-disk master key removed; passphrase required on boot",
    );
    svc.tasks.notify_state_changed("host");
    Ok(Json(st))
}

async fn http_disable_sealed_boot(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<DisableSealedBootBody>,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:protection", klyro_rbac::ResourceKind::Host, None, false)?;
    let ks = svc.keystore.clone();
    let v = svc.vault.clone();
    let pw = body.passphrase;
    let prefer = body.prefer_systemd_creds;
    let was_sealed = v.is_sealed();
    let st = tokio::task::spawn_blocking(move || ks.disable_sealed_boot(&v, &pw, prefer))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(vault_error_to_api)?;
    if was_sealed {
        svc.reconcile_after_unseal().await;
    } else {
        svc.tasks.notify_state_changed("host");
    }
    svc.tasks.record_instant(
        "vault.sealed_boot.disable",
        "Disabled Sealed Boot",
        "vault",
        true,
        "Master key restored for unattended boot",
    );
    Ok(Json(st))
}

async fn http_change_sealed_boot_passphrase(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ChangePassphraseBody>,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:protection", klyro_rbac::ResourceKind::Host, None, false)?;
    let ks = svc.keystore.clone();
    let v = svc.vault.clone();
    let cur = body.current_passphrase;
    let next = body.new_passphrase;
    let st = tokio::task::spawn_blocking(move || ks.change_sealed_boot_passphrase(&v, &cur, &next))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(vault_error_to_api)?;
    svc.tasks.record_instant(
        "vault.sealed_boot.passphrase",
        "Rotated Sealed Boot passphrase",
        "vault",
        true,
        "Sealed master key re-encrypted and verified",
    );
    Ok(Json(st))
}

async fn http_migrate_systemd_creds(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<MigrateSystemdCredsBody>,
) -> Result<Json<KeystoreStatus>, ApiErr> {
    super::authorize_permission(&svc, &headers, "vault:protection", klyro_rbac::ResourceKind::Host, None, false)?;
    let ks = svc.keystore.clone();
    let v = svc.vault.clone();
    let mode = body.key_mode;
    let st = tokio::task::spawn_blocking(move || ks.migrate_to_systemd_creds(&v, &mode))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(vault_error_to_api)?;
    svc.tasks.record_instant(
        "vault.systemd_creds.migrate",
        "Migrated Vault key to systemd-creds",
        "vault",
        true,
        format!("Master key encrypted at {} and verified", st.active_path),
    );
    svc.tasks.notify_state_changed("host");
    Ok(Json(st))
}

pub(crate) fn vault_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/vault/status", get(http_vault_status))
        .route("/v1/vault/unseal", post(http_vault_unseal))
        .route("/v1/vault/seal", post(http_vault_seal))
        .route("/v1/vault/sealed-boot/enable", post(http_enable_sealed_boot))
        .route("/v1/vault/sealed-boot/disable", post(http_disable_sealed_boot))
        .route(
            "/v1/vault/sealed-boot/passphrase",
            post(http_change_sealed_boot_passphrase),
        )
        .route(
            "/v1/vault/systemd-creds/migrate",
            post(http_migrate_systemd_creds),
        )
}
