pub mod domain;
pub mod native;
pub mod oidc;
pub mod pass_types;
pub mod passes;
pub mod passkeys;
pub mod rate_limit;
pub mod rbac;
pub mod session;

pub use passkeys::PasskeyStore;
pub use rate_limit::LoginRateLimiter;

pub use domain::{
    CADDY_LOCAL_CA_PATH, is_local_domain, normalize_appliance_domain, render_caddyfile,
    session_cookie_domain,
};
pub use native::{NativeUserPublic, NativeUserRecord, NativeUserStore};

pub use passes::{
    CreateGuestPassRequest, GuestPassManager, GuestPassPublicInfo, GuestPassSessionClaims,
    GuestPassSummary, PassScope, UpdateGuestPassRequest,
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
    pub passkeys: PasskeyStore,
    pub login_limiter: LoginRateLimiter,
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
            passkeys: PasskeyStore::default(),
            login_limiter: LoginRateLimiter::new(),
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
            passkeys: PasskeyStore::open(data_dir),
            login_limiter: LoginRateLimiter::new(),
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
            let (user, iat) = self.signer.verify_with_iat(token)?;
            if user.auth_method == "native" && !self.users.is_session_valid(&user.username, iat) {
                return Err(AuthError::SessionExpired);
            }
            return Ok(user);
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

fn client_ip_from_headers(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("direct")
        .to_string()
}

fn login_rate_key(headers: &HeaderMap, username: &str) -> String {
    format!(
        "{}:{}",
        client_ip_from_headers(headers),
        username.trim().to_ascii_lowercase()
    )
}

async fn handle_native_login(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<NativeLoginBody>,
) -> Response {
    let client_ip = client_ip_from_headers(&headers);
    let user_norm = body.username.trim().to_ascii_lowercase();
    let rate_key = login_rate_key(&headers, &body.username);
    if let Some(retry_after) = auth.login_limiter.check(&rate_key) {
        eprintln!("klyro-auth: login_rate_limited ip={client_ip} user={user_norm}");
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(AuthErrorBody {
                error: "too many failed login attempts; please try again later".into(),
            }),
        )
            .into_response();
        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert("retry-after", v);
        }
        return resp;
    }
    let Some(user) = auth.users.verify_password(&body.username, &body.password) else {
        auth.login_limiter.record_failure(&rate_key);
        eprintln!("klyro-auth: login_failed ip={client_ip} user={user_norm}");
        return err_json(AuthError::Unauthenticated).into_response();
    };
    auth.login_limiter.clear(&rate_key);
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

/// Forward-auth verification endpoint for Caddy/reverse proxies (`forward_auth 127.0.0.1:8080`).
/// Returns `200` with `Remote-User`, `Remote-Groups`, and `Remote-Email` headers when authenticated,
/// `302` to `/` for browser HTML requests, or `401` otherwise.
async fn handle_verify(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    match auth.authenticate_headers(&headers) {
        Ok(user) => {
            let mut resp = StatusCode::OK.into_response();
            let hdrs = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&user.username) {
                hdrs.insert("Remote-User", v);
            }
            if let Ok(v) = HeaderValue::from_str(&user.groups.join(",")) {
                hdrs.insert("Remote-Groups", v);
            }
            if let Ok(v) = HeaderValue::from_str(&user.email) {
                hdrs.insert("Remote-Email", v);
            }
            resp
        }
        Err(_) => {
            let wants_html = headers
                .get(axum::http::header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|a| a.contains("text/html"));
            if wants_html {
                let mut resp = StatusCode::FOUND.into_response();
                resp.headers_mut().insert(LOCATION, HeaderValue::from_static("/"));
                resp
            } else {
                StatusCode::UNAUTHORIZED.into_response()
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct PasskeyRegFinishBody {
    challenge_id: String,
    credential: webauthn_rs::prelude::RegisterPublicKeyCredential,
}

#[derive(Debug, Deserialize)]
struct PasskeyAuthStartBody {
    username: String,
}

#[derive(Debug, Deserialize)]
struct PasskeyAuthFinishBody {
    challenge_id: String,
    credential: webauthn_rs::prelude::PublicKeyCredential,
}

async fn handle_passkey_list(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    let caller = match auth.authenticate_headers(&headers) {
        Ok(u) => u,
        Err(e) => return err_json(e).into_response(),
    };
    let count = auth.passkeys.count_for(&caller.username);
    (StatusCode::OK, Json(serde_json::json!({ "count": count }))).into_response()
}

async fn handle_passkey_clear(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    let caller = match auth.authenticate_headers(&headers) {
        Ok(u) => u,
        Err(e) => return err_json(e).into_response(),
    };
    match auth.passkeys.clear_for(&caller.username) {
        Ok(removed) => (StatusCode::OK, Json(serde_json::json!({ "removed": removed }))).into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_passkey_reg_start(State(auth): State<AuthState>, headers: HeaderMap) -> Response {
    let caller = match auth.authenticate_headers(&headers) {
        Ok(u) => u,
        Err(e) => return err_json(e).into_response(),
    };
    let (rp_id, rp_origin) = match passkeys::rp_from_headers(&headers) {
        Ok(pair) => pair,
        Err(e) => return err_json(e).into_response(),
    };
    match auth
        .passkeys
        .start_registration(&caller.username, &caller.username, &rp_id, &rp_origin)
    {
        Ok((cid, options)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "challenge_id": cid, "options": options })),
        )
            .into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_passkey_reg_finish(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<PasskeyRegFinishBody>,
) -> Response {
    let caller = match auth.authenticate_headers(&headers) {
        Ok(u) => u,
        Err(e) => return err_json(e).into_response(),
    };
    match auth
        .passkeys
        .finish_registration(&body.challenge_id, &caller.username, &body.credential)
    {
        Ok(count) => (StatusCode::OK, Json(serde_json::json!({ "count": count }))).into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_passkey_auth_start(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<PasskeyAuthStartBody>,
) -> Response {
    let (rp_id, rp_origin) = match passkeys::rp_from_headers(&headers) {
        Ok(pair) => pair,
        Err(e) => return err_json(e).into_response(),
    };
    match auth
        .passkeys
        .start_authentication(&body.username, &rp_id, &rp_origin)
    {
        Ok((cid, options)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "challenge_id": cid, "options": options })),
        )
            .into_response(),
        Err(e) => err_json(e).into_response(),
    }
}

async fn handle_passkey_auth_finish(
    State(auth): State<AuthState>,
    headers: HeaderMap,
    Json(body): Json<PasskeyAuthFinishBody>,
) -> Response {
    let username = match auth
        .passkeys
        .finish_authentication(&body.challenge_id, &body.credential)
    {
        Ok(u) => u,
        Err(e) => return err_json(e).into_response(),
    };
    let Some(user) = auth.users.get_auth_user(&username) else {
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

/// Mounts native auth, passkeys, forward-auth verify, and optional OIDC endpoints onto an Axum router.
pub fn auth_router(auth: AuthState) -> Router {
    Router::new()
        .route("/auth/login", get(handle_login))
        .route("/auth/callback", get(handle_callback))
        .route("/auth/logout", post(handle_logout))
        .route("/auth/me", get(handle_me))
        .route("/auth/verify", get(handle_verify))
        .route("/auth/native/login", post(handle_native_login))
        .route("/auth/native/setup", post(handle_native_setup))
        .route(
            "/auth/native/users",
            get(handle_native_list_users).post(handle_native_create_user),
        )
        .route("/auth/native/password", post(handle_native_set_password))
        .route("/auth/native/users/{username}", delete(handle_native_delete_user))
        .route("/auth/passkey/list", get(handle_passkey_list))
        .route("/auth/passkey", delete(handle_passkey_clear))
        .route("/auth/passkey/register/start", post(handle_passkey_reg_start))
        .route("/auth/passkey/register/finish", post(handle_passkey_reg_finish))
        .route("/auth/passkey/login/start", post(handle_passkey_auth_start))
        .route("/auth/passkey/login/finish", post(handle_passkey_auth_finish))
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
mod tests;
