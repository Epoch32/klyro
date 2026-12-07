use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::authelia::config::{
    AutheliaAccessRule, AutheliaManagedConfig, AutheliaRegulation, AutheliaSmtpConfig,
    CONFIG_YML_PATH, NOTIFICATION_TXT_PATH, apply_managed_configuration, create_oidc_client,
    delete_oidc_client, extract_existing_secrets, load_managed_config, read_latest_notification,
};
use crate::system::authelia::lldap::{
    LLDAP_LDAP_URL, bootstrap_lldap, create_group, create_user, delete_group, delete_user,
    is_lldap_active, is_lldap_installed, list_directory, load_lldap_state, update_user,
};
use crate::system::host::systemd_active;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;
use std::fs;

#[derive(Deserialize)]
pub(crate) struct EnableLldapBody {
    admin_password: String,
    #[serde(default)]
    domain: String,
}

#[derive(Deserialize)]
pub(crate) struct CreateUserBody {
    username: String,
    #[serde(default)]
    display_name: String,
    email: String,
    password: String,
    #[serde(default)]
    groups: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct UpdateUserBody {
    display_name: Option<String>,
    email: Option<String>,
    groups: Option<Vec<String>>,
    new_password: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct CreateGroupBody {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct UpdateAutheliaConfigBody {
    default_policy: String,
    #[serde(default)]
    totp_issuer: String,
    #[serde(default)]
    webauthn_display_name: String,
    regulation: AutheliaRegulation,
    notifier: AutheliaSmtpConfig,
    #[serde(default)]
    access_rules: Vec<AutheliaAccessRule>,
}

#[derive(Deserialize)]
pub(crate) struct CreateOidcClientBody {
    client_id: String,
    #[serde(default)]
    client_name: String,
    redirect_uris: Vec<String>,
    #[serde(default)]
    public: bool,
    #[serde(default = "default_one_factor")]
    authorization_policy: String,
    #[serde(default = "default_true")]
    require_pkce: bool,
}

fn default_one_factor() -> String {
    "one_factor".into()
}
fn default_true() -> bool {
    true
}

pub(crate) async fn http_get_authelia(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let authelia_configured = std::path::Path::new(CONFIG_YML_PATH).is_file();
    let authelia_active = systemd_active("authelia").as_deref() == Some("active");
    let lldap_installed = is_lldap_installed();
    let lldap_active = is_lldap_active().await;
    let lldap_state = load_lldap_state(&svc.data_dir);
    let lldap_configured = lldap_state.is_some();

    let cfg = load_managed_config(&svc.data_dir);
    let existing = fs::read_to_string(CONFIG_YML_PATH)
        .ok()
        .map(|raw| extract_existing_secrets(&raw))
        .unwrap_or_default();

    let domain = if !cfg.domain.is_empty() {
        cfg.domain.clone()
    } else {
        existing.domain.clone().unwrap_or_default()
    };
    let portal_url = existing.authelia_url.clone().unwrap_or_else(|| {
        if domain.is_empty() {
            String::new()
        } else {
            format!("https://{domain}/authelia")
        }
    });
    let discovery_url = if portal_url.is_empty() {
        String::new()
    } else {
        format!(
            "{}/.well-known/openid-configuration",
            portal_url.trim_end_matches('/')
        )
    };

    let (users, groups, directory_error) = if lldap_configured && lldap_active {
        match list_directory(&svc.data_dir).await {
            Ok((u, g)) => (u, g, None),
            Err(e) => (Vec::new(), Vec::new(), Some(e)),
        }
    } else {
        (Vec::new(), Vec::new(), None)
    };

    let oidc_clients: Vec<serde_json::Value> = cfg
        .oidc_clients
        .iter()
        .map(|c| {
            serde_json::json!({
                "client_id": c.client_id,
                "client_name": c.client_name,
                "public": c.public,
                "authorization_policy": c.authorization_policy,
                "require_pkce": c.require_pkce,
                "redirect_uris": c.redirect_uris,
                "scopes": c.scopes,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "authelia_configured": authelia_configured,
        "authelia_active": authelia_active,
        "lldap_installed": lldap_installed,
        "lldap_active": lldap_active,
        "lldap_configured": lldap_configured,
        "directory_error": directory_error,
        "domain": domain,
        "portal_url": portal_url,
        "discovery_url": discovery_url,
        "ldap_address": LLDAP_LDAP_URL,
        "ldap_base_dn": lldap_state.as_ref().map(|s| s.base_dn.clone()),
        "latest_notification": read_latest_notification(),
        "config": {
            "default_policy": cfg.default_policy,
            "totp_issuer": cfg.totp_issuer,
            "webauthn_display_name": cfg.webauthn_display_name,
            "regulation": cfg.regulation,
            "notifier": {
                "mode": cfg.notifier.mode,
                "address": cfg.notifier.address,
                "username": cfg.notifier.username,
                "has_password": !cfg.notifier.password.is_empty(),
                "sender": cfg.notifier.sender,
            },
            "access_rules": cfg.access_rules,
        },
        "users": users,
        "groups": groups,
        "oidc_clients": oidc_clients,
    })))
}

pub(crate) async fn http_enable_lldap(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<EnableLldapBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut cfg = load_managed_config(&svc.data_dir);
    let domain = if !body.domain.trim().is_empty() {
        body.domain.trim().to_string()
    } else if !cfg.domain.is_empty() {
        cfg.domain.clone()
    } else {
        svc.routes
            .default_base_domain()
            .unwrap_or_else(|| "klyro.local".into())
    };
    cfg.domain = domain.clone();

    let st = bootstrap_lldap(&svc.data_dir, &domain, &body.admin_password)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;

    if std::path::Path::new(CONFIG_YML_PATH).is_file() {
        apply_managed_configuration(&svc.data_dir, &cfg)
            .await
            .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    }

    svc.tasks.record_instant(
        "authelia.lldap.enable",
        "Connected Authelia to LLDAP Directory",
        "lldap",
        true,
        format!("LLDAP active ({}) and wired into Authelia", st.base_dn),
    );
    svc.tasks.notify_state_changed("host");
    Ok(Json(serde_json::json!({
        "ok": true,
        "base_dn": st.base_dn,
        "message": "LLDAP directory initialized and connected to Authelia",
    })))
}

pub(crate) async fn http_create_lldap_user(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateUserBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    create_user(
        &svc.data_dir,
        &body.username,
        &body.display_name,
        &body.email,
        &body.password,
        body.groups,
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "authelia.user.create",
        format!("Created SSO user '{}'", body.username.trim()),
        body.username.trim(),
        true,
        "Added user via LLDAP GraphQL API",
    );
    Ok(Json(serde_json::json!({ "ok": true, "username": body.username.trim() })))
}

pub(crate) async fn http_update_lldap_user(
    State(svc): State<ControlService>,
    Path(username): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateUserBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    update_user(
        &svc.data_dir,
        &username,
        body.display_name,
        body.email,
        body.groups,
        body.new_password,
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "authelia.user.update",
        format!("Updated SSO user '{username}'"),
        &username,
        true,
        "Updated user via LLDAP GraphQL API",
    );
    Ok(Json(serde_json::json!({ "ok": true, "username": username })))
}

pub(crate) async fn http_delete_lldap_user(
    State(svc): State<ControlService>,
    Path(username): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    delete_user(&svc.data_dir, &username)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "authelia.user.delete",
        format!("Deleted SSO user '{username}'"),
        &username,
        true,
        "Removed user via LLDAP GraphQL API",
    );
    Ok(Json(serde_json::json!({ "deleted": true, "username": username })))
}

pub(crate) async fn http_create_lldap_group(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateGroupBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let grp = create_group(&svc.data_dir, &body.name)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(grp).unwrap_or_default()))
}

pub(crate) async fn http_delete_lldap_group(
    State(svc): State<ControlService>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    delete_group(&svc.data_dir, id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_update_authelia_config(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpdateAutheliaConfigBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let prev = load_managed_config(&svc.data_dir);
    let mut notifier = body.notifier;
    if notifier.password.is_empty() && notifier.mode == "smtp" {
        notifier.password = prev.notifier.password.clone();
    }
    let next = AutheliaManagedConfig {
        domain: prev.domain,
        default_policy: if body.default_policy == "two_factor" {
            "two_factor".into()
        } else {
            "one_factor".into()
        },
        totp_issuer: if body.totp_issuer.trim().is_empty() {
            "Klyro".into()
        } else {
            body.totp_issuer.trim().to_string()
        },
        webauthn_display_name: if body.webauthn_display_name.trim().is_empty() {
            "Klyro Appliance".into()
        } else {
            body.webauthn_display_name.trim().to_string()
        },
        regulation: body.regulation,
        notifier,
        access_rules: body
            .access_rules
            .into_iter()
            .filter(|r| !r.domain.trim().is_empty())
            .collect(),
        oidc_clients: prev.oidc_clients,
    };
    apply_managed_configuration(&svc.data_dir, &next)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    crate::system::sso::ensure_local_oidc_loopback();
    svc.tasks.record_instant(
        "authelia.config",
        "Updated Authelia SSO policy & configuration",
        "authelia",
        true,
        format!("Validated & restarted Authelia (default: {})", next.default_policy),
    );
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub(crate) async fn http_create_oidc_client(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateOidcClientBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (client, plain_secret) = create_oidc_client(
        &svc.data_dir,
        &body.client_id,
        &body.client_name,
        body.redirect_uris,
        body.public,
        &body.authorization_policy,
        body.require_pkce,
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "authelia.oidc.create",
        format!("Registered OIDC app '{}'", client.client_id),
        &client.client_id,
        true,
        "Added OIDC client & reloaded Authelia",
    );
    Ok(Json(serde_json::json!({
        "client_id": client.client_id,
        "client_name": client.client_name,
        "client_secret": plain_secret,
        "public": client.public,
        "redirect_uris": client.redirect_uris,
    })))
}

pub(crate) async fn http_delete_oidc_client(
    State(svc): State<ControlService>,
    Path(client_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    delete_oidc_client(&svc.data_dir, &client_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "authelia.oidc.delete",
        format!("Removed OIDC app '{client_id}'"),
        &client_id,
        true,
        "Removed OIDC client & reloaded Authelia",
    );
    Ok(Json(serde_json::json!({ "deleted": true, "client_id": client_id })))
}

pub(crate) async fn http_clear_authelia_notification(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let _ = fs::write(NOTIFICATION_TXT_PATH, "");
    Ok(Json(serde_json::json!({ "cleared": true })))
}
