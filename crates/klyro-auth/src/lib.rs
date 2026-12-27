pub mod authelia;
pub mod lldap;
pub mod native;
pub mod oidc;
pub mod pass_types;
pub mod passes;
pub mod rbac;
pub mod session;

pub use native::{NativeUserPublic, NativeUserRecord, NativeUserStore};

pub use passes::{
    CreateGuestPassRequest, GuestPassManager, GuestPassPublicInfo, GuestPassSessionClaims,
    GuestPassSummary, PassScope, UpdateGuestPassRequest,
};

pub use authelia::{
    AutheliaBootstrapConfig, CADDY_LOCAL_CA_PATH, hash_authelia_secret, is_local_domain,
    normalize_appliance_domain, render_authelia_configuration, render_authelia_users_db,
    render_caddyfile, render_klyro_oidc_env, session_cookie_domain,
};
pub use oidc::{OidcClient, OidcConfig, OidcDiscovery, generate_pkce_s256};
pub use rbac::{AuthenticatedUser, GroupRoleMapping, Role};
pub use session::{ApiTokenRecord, ApiTokenStore, SESSION_COOKIE_NAME, SessionSigner};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::header::{AUTHORIZATION, COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_SESSION_TTL_SECS: u64 = 12 * 3600;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("unauthenticated")]
    Unauthenticated,
    #[error("invalid session token")]
    InvalidSession,
    #[error("session expired")]
    SessionExpired,
    #[error("invalid or expired OIDC state")]
    InvalidState,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("OIDC error: {0}")]
    Oidc(String),
    #[error("OIDC identity provider is not configured")]
    OidcNotConfigured,
    #[error("internal auth error: {0}")]
    Internal(String),
}

impl AuthError {
    pub fn status_code(&self) -> StatusCode {
        match self {
            Self::Unauthenticated | Self::InvalidSession | Self::SessionExpired => {
                StatusCode::UNAUTHORIZED
            }
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::InvalidState => StatusCode::BAD_REQUEST,
            Self::OidcNotConfigured => StatusCode::SERVICE_UNAVAILABLE,
            Self::Oidc(_) => StatusCode::BAD_GATEWAY,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

#[derive(Clone)]
pub struct AuthState {
    pub oidc: Option<OidcClient>,
    pub signer: SessionSigner,
    pub tokens: ApiTokenStore,
    pub users: NativeUserStore,
    pub enforce_auth: bool,
    pub session_ttl_secs: u64,
}

impl AuthState {
    pub fn new(
        master_key: &[u8],
        oidc_cfg: Option<OidcConfig>,
        enforce_auth: bool,
    ) -> Self {
        Self {
            oidc: oidc_cfg.map(OidcClient::new),
            signer: SessionSigner::from_master_key_bytes(master_key),
            tokens: ApiTokenStore::default(),
            users: NativeUserStore::default(),
            enforce_auth,
            session_ttl_secs: DEFAULT_SESSION_TTL_SECS,
        }
    }

    pub fn open(
        data_dir: &std::path::Path,
        master_key: &[u8],
        oidc_cfg: Option<OidcConfig>,
        enforce_auth: bool,
    ) -> Self {
        Self {
            oidc: oidc_cfg.map(OidcClient::new),
            signer: SessionSigner::from_master_key_bytes(master_key),
            tokens: ApiTokenStore::open(data_dir),
            users: NativeUserStore::open(data_dir),
            enforce_auth,
            session_ttl_secs: DEFAULT_SESSION_TTL_SECS,
        }
    }

    /// True whenever OIDC enforcement is enabled or at least one native user exists.
    pub fn auth_required(&self) -> bool {
        self.enforce_auth || self.users.has_users()
    }

    /// Resolves the caller from `Authorization: Bearer kl_...` or the signed `klyro_session` cookie.
    pub fn authenticate_headers(&self, headers: &HeaderMap) -> Result<AuthenticatedUser, AuthError> {
        if let Some(auth_hdr) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok())
            && let Some(bearer) = auth_hdr.strip_prefix("Bearer ")
        {
            return self
                .tokens
                .verify_bearer(bearer.trim())
                .ok_or(AuthError::Unauthenticated);
        }

        if let Some(cookie_hdr) = headers.get(COOKIE).and_then(|v| v.to_str().ok())
            && let Some(token) = extract_cookie(cookie_hdr, SESSION_COOKIE_NAME)
        {
            return self.signer.verify(token);
        }

        if !self.auth_required() {
            let is_bootstrap = self.oidc.is_none();
            return Ok(AuthenticatedUser {
                sub: if is_bootstrap { "local-bootstrap" } else { "local-dev" }.into(),
                username: if is_bootstrap { "local-admin" } else { "dev-admin" }.into(),
                email: "admin@localhost".into(),
                role: Role::Admin,
                groups: vec!["klyro-admins".into()],
                auth_method: if is_bootstrap { "local_bootstrap" } else { "dev_bypass" }.into(),
            });
        }

        Err(AuthError::Unauthenticated)
    }

    pub fn authorize(
        &self,
        headers: &HeaderMap,
        min_role: Role,
    ) -> Result<AuthenticatedUser, (StatusCode, Json<AuthErrorBody>)> {
        let user = self.authenticate_headers(headers).map_err(err_json)?;
        if !user.role.satisfies(min_role) {
            return Err(err_json(AuthError::Forbidden(format!(
                "requires role '{}' (caller has '{}')",
                min_role.as_str(),
                user.role.as_str()
            ))));
        }
        Ok(user)
    }
}

#[derive(Debug, Serialize)]
pub struct AuthErrorBody {
    pub error: String,
}

pub fn err_json(err: AuthError) -> (StatusCode, Json<AuthErrorBody>) {
    (
        err.status_code(),
        Json(AuthErrorBody {
            error: err.to_string(),
        }),
    )
}

#[derive(Debug, Deserialize)]
struct LoginQuery {
    return_to: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CallbackQuery {
    code: String,
    state: String,
}

#[derive(Debug, Serialize)]
struct AuthStatusBody {
    authenticated: bool,
    oidc_configured: bool,
    native_configured: bool,
    enforce_auth: bool,
    user: Option<AuthenticatedUser>,
}

#[derive(Debug, Deserialize)]
struct NativeLoginBody {
    username: String,
    password: String,
}

#[derive(Debug, Deserialize)]
struct NativeSetupBody {
    username: String,
    #[serde(default)]
    display_name: String,
    password: String,
}

#[derive(Debug, Deserialize)]
struct NativeCreateUserBody {
    username: String,
    #[serde(default)]
    display_name: String,
    #[serde(default = "default_viewer_role")]
    role: Role,
    password: String,
}

fn default_viewer_role() -> Role {
    Role::Viewer
}

#[derive(Debug, Deserialize)]
struct NativePasswordBody {
    #[serde(default)]
    username: Option<String>,
    password: String,
}

fn is_https_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.eq_ignore_ascii_case("https"))
}

fn issue_session_cookie(auth: &AuthState, user: &AuthenticatedUser, secure: bool) -> Result<HeaderValue, AuthError> {
    let cookie_val = auth.signer.issue(user, auth.session_ttl_secs)?;
    let secure_attr = if secure { "; Secure" } else { "" };
    let set_cookie = format!(
        "{SESSION_COOKIE_NAME}={cookie_val}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure_attr}",
        auth.session_ttl_secs
    );
    HeaderValue::from_str(&set_cookie).map_err(|_| AuthError::Internal("invalid cookie header".into()))
}

async fn handle_native_login(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<NativeLoginBody>,
) -> Response {
    let Some(user) = auth.users.verify_password(&body.username, &body.password) else {
        return err_json(AuthError::Unauthenticated).into_response();
    };
    let cookie = match issue_session_cookie(&auth, &user, is_https_request(&headers)) {
        Ok(c) => c,
        Err(e) => return err_json(e).into_response(),
    };
    let mut resp = (
        StatusCode::OK,
        Json(AuthStatusBody {
            authenticated: true,
            oidc_configured: auth.oidc.is_some(),
            native_configured: auth.users.has_users(),
            enforce_auth: auth.auth_required(),
            user: Some(user),
        }),
    )
        .into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie);
    resp
}

async fn handle_native_setup(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<NativeSetupBody>,
) -> Response {
    if auth.users.has_users() {
        return err_json(AuthError::Forbidden("native auth already initialized".into()))
            .into_response();
    }
    if let Err(e) = auth
        .users
        .create_user(&body.username, &body.display_name, Role::Admin, &body.password)
    {
        return err_json(e).into_response();
    }
    let Some(user) = auth.users.verify_password(&body.username, &body.password) else {
        return err_json(AuthError::Internal("failed to load newly created user".into()))
            .into_response();
    };
    let cookie = match issue_session_cookie(&auth, &user, is_https_request(&headers)) {
        Ok(c) => c,
        Err(e) => return err_json(e).into_response(),
    };
    let mut resp = (
        StatusCode::CREATED,
        Json(AuthStatusBody {
            authenticated: true,
            oidc_configured: auth.oidc.is_some(),
            native_configured: true,
            enforce_auth: true,
            user: Some(user),
        }),
    )
        .into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie);
    resp
}

async fn handle_native_list_users(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    if let Err(e) = auth.authorize(&headers, Role::Admin) {
        return e.into_response();
    }
    (StatusCode::OK, Json(serde_json::json!({ "users": auth.users.list() }))).into_response()
}

async fn handle_native_create_user(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<NativeCreateUserBody>,
) -> Response {
    if let Err(e) = auth.authorize(&headers, Role::Admin) {
        return e.into_response();
    }
    match auth
        .users
        .create_user(&body.username, &body.display_name, body.role, &body.password)
    {
        Ok(u) => (StatusCode::CREATED, Json(u)).into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_native_set_password(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<NativePasswordBody>,
) -> Response {
    let caller = match auth.authenticate_headers(&headers) {
        Ok(u) => u,
        Err(e) => return err_json(e).into_response(),
    };
    let target = body.username.as_deref().unwrap_or(&caller.username);
    if target != caller.username && !caller.role.satisfies(Role::Admin) {
        return err_json(AuthError::Forbidden("cannot change another user's password".into()))
            .into_response();
    }
    match auth.users.set_password(target, &body.password) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "updated": true }))).into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_native_delete_user(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    AxumPath(username): AxumPath<String>,
) -> Response {
    if let Err(e) = auth.authorize(&headers, Role::Admin) {
        return e.into_response();
    }
    match auth.users.delete_user(&username) {
        Ok(true) => (StatusCode::OK, Json(serde_json::json!({ "deleted": true }))).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "user not found" }))).into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_login(
    State(auth): State<AuthState>,
    Query(q): Query<LoginQuery>,
) -> Response {
    let Some(oidc) = &auth.oidc else {
        return err_json(AuthError::OidcNotConfigured).into_response();
    };
    match oidc.begin_login(q.return_to).await {
        Ok(url) => match HeaderValue::from_str(&url) {
            Ok(loc) => (StatusCode::FOUND, [(LOCATION, loc)]).into_response(),
            Err(_) => err_json(AuthError::Internal("invalid redirect header".into())).into_response(),
        },
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_callback(
    State(auth): State<AuthState>,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let Some(oidc) = &auth.oidc else {
        return err_json(AuthError::OidcNotConfigured).into_response();
    };
    let (user, return_to) = match oidc.complete_login(&q.code, &q.state).await {
        Ok(pair) => pair,
        Err(e) => return err_json(e).into_response(),
    };
    let cookie_val = match auth.signer.issue(&user, auth.session_ttl_secs) {
        Ok(tok) => tok,
        Err(e) => return err_json(e).into_response(),
    };
    let secure_attr = if oidc.config().cookie_secure {
        "; Secure"
    } else {
        ""
    };
    let set_cookie = format!(
        "{SESSION_COOKIE_NAME}={cookie_val}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure_attr}",
        auth.session_ttl_secs
    );

    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(v) = HeaderValue::from_str(&set_cookie) {
        resp.headers_mut().insert(SET_COOKIE, v);
    }
    if let Ok(loc) = HeaderValue::from_str(&return_to) {
        resp.headers_mut().insert(LOCATION, loc);
    }
    resp
}

async fn handle_logout() -> Response {
    let clear = format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    let mut resp = (StatusCode::OK, Json(serde_json::json!({ "logged_out": true }))).into_response();
    if let Ok(v) = HeaderValue::from_str(&clear) {
        resp.headers_mut().insert(SET_COOKIE, v);
    }
    resp
}

async fn handle_me(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    let native_configured = auth.users.has_users();
    let enforce_auth = auth.auth_required();
    match auth.authenticate_headers(&headers) {
        Ok(user) => (
            StatusCode::OK,
            Json(AuthStatusBody {
                authenticated: true,
                oidc_configured: auth.oidc.is_some(),
                native_configured,
                enforce_auth,
                user: Some(user),
            }),
        )
            .into_response(),
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            Json(AuthStatusBody {
                authenticated: false,
                oidc_configured: auth.oidc.is_some(),
                native_configured,
                enforce_auth,
                user: None,
            }),
        )
            .into_response(),
    }
}

/// Mounts OIDC and native auth endpoints onto an Axum router.
pub fn auth_router(auth: AuthState) -> Router {
    Router::new()
        .route("/auth/login", get(handle_login))
        .route("/auth/callback", get(handle_callback))
        .route("/auth/logout", post(handle_logout))
        .route("/auth/me", get(handle_me))
        .route("/auth/native/login", post(handle_native_login))
        .route("/auth/native/setup", post(handle_native_setup))
        .route(
            "/auth/native/users",
            get(handle_native_list_users).post(handle_native_create_user),
        )
        .route("/auth/native/password", post(handle_native_set_password))
        .route("/auth/native/users/{username}", delete(handle_native_delete_user))
        .with_state(auth)
}

fn extract_cookie<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    for part in cookie_header.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=')
            && k.trim() == name
        {
            return Some(v.trim());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_hmac_roundtrip_and_tamper_rejection() {
        let signer = SessionSigner::from_master_key_bytes(b"cluster-master-key-32bytes-test!");
        let user = AuthenticatedUser {
            sub: "u-1".into(),
            username: "hazel".into(),
            email: "hazel@klyro.local".into(),
            role: Role::Admin,
            groups: vec!["klyro-admins".into()],
            auth_method: "oidc".into(),
        };
        let token = signer.issue(&user, 3600).unwrap();
        assert_eq!(signer.verify(&token).unwrap(), user);

        let tampered = format!("{token}x");
        assert!(signer.verify(&tampered).is_err());

        let other_signer = SessionSigner::from_master_key_bytes(b"different-key");
        assert!(other_signer.verify(&token).is_err());
    }

    #[test]
    fn api_tokens_and_rbac_enforcement() {
        let auth = AuthState::new(b"master-key", None, true);
        let (viewer_tok, rec) = auth.tokens.create("monitoring", Role::Viewer);
        let (admin_tok, _) = auth.tokens.create("automation", Role::Admin);

        let mut viewer_headers = HeaderMap::new();
        viewer_headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {viewer_tok}")).unwrap(),
        );
        assert!(auth.authorize(&viewer_headers, Role::Viewer).is_ok());
        assert!(auth.authorize(&viewer_headers, Role::Operator).is_err());

        let mut admin_headers = HeaderMap::new();
        admin_headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {admin_tok}")).unwrap(),
        );
        assert!(auth.authorize(&admin_headers, Role::Admin).is_ok());

        assert!(auth.tokens.revoke(&rec.id));
        assert!(auth.authorize(&viewer_headers, Role::Viewer).is_err());
    }

    #[test]
    fn api_token_store_persists_across_reopen_with_0600_mode() {
        let dir = std::env::temp_dir().join(format!(
            "klyro_token_persist_{}_{}",
            std::process::id(),
            session::random_hex_secret(4)
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let store = ApiTokenStore::open(&dir);
        let (tok_keep, rec_keep) = store.create("ci-deploy", Role::Operator);
        let (tok_revoke, rec_revoke) = store.create("temp-script", Role::Viewer);

        // Public HTTP serialization of ApiTokenRecord must never expose secret_sha256.
        let public_json = serde_json::to_string(&rec_keep).unwrap();
        assert!(!public_json.contains("secret_sha256"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(dir.join("auth").join("api_tokens.json")).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        assert!(store.revoke(&rec_revoke.id));
        drop(store);

        // Simulate daemon restart by opening a fresh ApiTokenStore on the same data_dir.
        let reopened = ApiTokenStore::open(&dir);
        assert_eq!(reopened.list().len(), 1);
        let user = reopened.verify_bearer(&tok_keep).expect("persisted token must verify");
        assert_eq!(user.role, Role::Operator);
        assert_eq!(user.username, "token:ci-deploy");
        assert!(reopened.verify_bearer(&tok_revoke).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_valid_authelia_oidc_pkce_bundle() {
        let local_cfg = AutheliaBootstrapConfig::for_domain("klyro");
        assert_eq!(local_cfg.domain, "klyro.local");
        let yaml = render_authelia_configuration(&local_cfg);
        assert!(yaml.contains("tcp://127.0.0.1:9091/authelia"));
        assert!(yaml.contains("client_id: 'klyro-ui'"));
        assert!(yaml.contains("require_pkce: true"));
        assert!(yaml.contains("pkce_challenge_method: 'S256'"));
        assert!(yaml.contains("https://klyro.local/auth/callback"));

        let caddy_local = render_caddyfile(&local_cfg);
        assert!(caddy_local.contains("klyro.local {"));
        assert!(caddy_local.contains("tls internal"));
        assert!(caddy_local.contains("reverse_proxy 127.0.0.1:9091"));
        assert!(caddy_local.contains("reverse_proxy 127.0.0.1:8080"));

        let env_local = render_klyro_oidc_env(&local_cfg);
        assert!(env_local.contains("KLYRO_OIDC_ISSUER=https://klyro.local/authelia"));
        assert!(env_local.contains("KLYRO_OIDC_INTERNAL_URL=http://127.0.0.1:9091/authelia"));
        assert!(env_local.contains("KLYRO_OIDC_CA_CERT="));

        let public_cfg = AutheliaBootstrapConfig::for_domain("klyro.example.com");
        let caddy_pub = render_caddyfile(&public_cfg);
        assert!(caddy_pub.contains("klyro.example.com {"));
        assert!(!caddy_pub.contains("tls internal"));
        let env_pub = render_klyro_oidc_env(&public_cfg);
        assert!(env_pub.contains("KLYRO_OIDC_INTERNAL_URL=http://127.0.0.1:9091/authelia"));
        assert!(!env_pub.contains("KLYRO_OIDC_CA_CERT="));

        let users = render_authelia_users_db(&local_cfg);
        assert!(users.contains("klyro-admins"));
    }

    #[test]
    fn oidc_client_rewrites_issuer_urls_to_internal_loopback() {
        let client = OidcClient::new(OidcConfig {
            issuer_url: "https://klyro.example.com/authelia".into(),
            internal_url: Some("http://127.0.0.1:9091/authelia".into()),
            client_id: "klyro-ui".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://klyro.example.com/auth/callback".into(),
            scopes: vec!["openid".into()],
            group_mapping: GroupRoleMapping::default(),
            cookie_secure: true,
        });
        let (target, fwd) = client
            .resolve_backend_target("https://klyro.example.com/authelia/api/oidc/token");
        assert_eq!(target, "http://127.0.0.1:9091/authelia/api/oidc/token");
        assert_eq!(fwd, Some(("klyro.example.com".into(), "https".into())));

        let (other, other_fwd) =
            client.resolve_backend_target("https://other.example.com/authelia/api/oidc/token");
        assert_eq!(other, "https://other.example.com/authelia/api/oidc/token");
        assert_eq!(other_fwd, None);

        let (prefix_clash, clash_fwd) =
            client.resolve_backend_target("https://klyro.example.com/authelia2/token");
        assert_eq!(prefix_clash, "https://klyro.example.com/authelia2/token");
        assert_eq!(clash_fwd, None);
    }
}
