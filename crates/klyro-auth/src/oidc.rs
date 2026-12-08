use crate::AuthError;
use crate::rbac::{AuthenticatedUser, GroupRoleMapping};
use crate::session::{random_hex_secret, sha256_bytes, unix_now};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper::{Method, Request, Response, Uri};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::OnceCell;
use tokio_rustls::TlsConnector;

const PENDING_AUTH_TTL_SECS: u64 = 300;
static TLS_CONNECTOR: OnceCell<TlsConnector> = OnceCell::const_new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OidcConfig {
    pub issuer_url: String,
    #[serde(default)]
    pub internal_url: Option<String>,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    pub group_mapping: GroupRoleMapping,
    pub cookie_secure: bool,
}

impl OidcConfig {
    /// Loads OIDC configuration from environment variables (`KLYRO_OIDC_*`) if configured.
    pub fn from_env() -> Option<Self> {
        let issuer_url = std::env::var("KLYRO_OIDC_ISSUER").ok()?;
        let internal_url = std::env::var("KLYRO_OIDC_INTERNAL_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let client_id = std::env::var("KLYRO_OIDC_CLIENT_ID").unwrap_or_else(|_| "klyro-ui".into());
        let client_secret = std::env::var("KLYRO_OIDC_CLIENT_SECRET").unwrap_or_default();
        let redirect_uri = std::env::var("KLYRO_OIDC_REDIRECT_URI")
            .unwrap_or_else(|_| "http://127.0.0.1:8080/auth/callback".into());
        let cookie_secure = redirect_uri.starts_with("https://");
        Some(Self {
            issuer_url,
            internal_url,
            client_id,
            client_secret,
            redirect_uri,
            scopes: vec![
                "openid".into(),
                "profile".into(),
                "email".into(),
                "groups".into(),
            ],
            group_mapping: GroupRoleMapping::default(),
            cookie_secure,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct OidcDiscovery {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    id_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UserInfoResponse {
    sub: String,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
}

#[derive(Debug, Clone)]
struct PendingAuth {
    code_verifier: String,
    nonce: String,
    return_to: String,
    expires_at: u64,
}

#[derive(Clone)]
pub struct OidcClient {
    config: OidcConfig,
    discovery: Arc<RwLock<Option<OidcDiscovery>>>,
    pending: Arc<RwLock<HashMap<String, PendingAuth>>>,
}

impl OidcClient {
    pub fn new(config: OidcConfig) -> Self {
        Self {
            config,
            discovery: Arc::new(RwLock::new(None)),
            pending: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    /// Generates an OIDC Authorization Code + PKCE (S256) redirect URL for Authelia / any OIDC IdP.
    pub async fn begin_login(&self, return_to: Option<String>) -> Result<String, AuthError> {
        let disc = self.discover().await?;
        let state = random_hex_secret(16);
        let nonce = random_hex_secret(16);
        let (verifier, challenge) = generate_pkce_s256();
        let safe_return = sanitize_return_to(return_to.as_deref());

        let now = unix_now();
        if let Ok(mut map) = self.pending.write() {
            map.retain(|_, v| v.expires_at > now);
            map.insert(
                state.clone(),
                PendingAuth {
                    code_verifier: verifier,
                    nonce: nonce.clone(),
                    return_to: safe_return,
                    expires_at: now + PENDING_AUTH_TTL_SECS,
                },
            );
        }

        let scope = self.config.scopes.join(" ");
        let sep = if disc.authorization_endpoint.contains('?') {
            '&'
        } else {
            '?'
        };
        Ok(format!(
            "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={state}&nonce={nonce}&code_challenge={challenge}&code_challenge_method=S256",
            disc.authorization_endpoint,
            url_encode(&self.config.client_id),
            url_encode(&self.config.redirect_uri),
            url_encode(&scope),
        ))
    }

    /// Completes the OIDC callback: verifies CSRF `state`, exchanges `code` + PKCE `code_verifier`,
    /// fetches `userinfo`, and maps OIDC `groups` to a Klyro RBAC `Role`.
    pub async fn complete_login(
        &self,
        code: &str,
        state: &str,
    ) -> Result<(AuthenticatedUser, String), AuthError> {
        let pending = {
            let mut map = self
                .pending
                .write()
                .map_err(|_| AuthError::Internal("pending auth lock poisoned".into()))?;
            map.remove(state)
        }
        .ok_or(AuthError::InvalidState)?;

        if unix_now() >= pending.expires_at {
            return Err(AuthError::InvalidState);
        }

        let disc = self.discover().await?;
        // RFC 6749 §2.3.1 `client_secret_basic` (Authelia's default for confidential clients):
        // send client_id + client_secret in HTTP Basic Authorization, never duplicated in the form body.
        let basic_creds = BASE64_STD.encode(format!(
            "{}:{}",
            url_encode(&self.config.client_id),
            url_encode(&self.config.client_secret)
        ));
        let form_body = format!(
            "grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
            url_encode(code),
            url_encode(&self.config.redirect_uri),
            pending.code_verifier,
        );

        let token_raw = self
            .backend_request(
                Method::POST,
                &disc.token_endpoint,
                Some(("application/x-www-form-urlencoded", form_body)),
                Some(&format!("Basic {basic_creds}")),
            )
            .await?;
        let token_resp: TokenResponse = serde_json::from_slice(&token_raw)
            .map_err(|e| AuthError::Oidc(format!("invalid token response: {e}")))?;
        if let Some(id_token) = token_resp.id_token.as_deref() {
            verify_id_token_nonce(id_token, &pending.nonce)?;
        }

        let userinfo_raw = self
            .backend_request(
                Method::GET,
                &disc.userinfo_endpoint,
                None,
                Some(&format!("Bearer {}", token_resp.access_token)),
            )
            .await?;
        let info: UserInfoResponse = serde_json::from_slice(&userinfo_raw)
            .map_err(|e| AuthError::Oidc(format!("invalid userinfo response: {e}")))?;

        let role = self
            .config
            .group_mapping
            .resolve(&info.groups)
            .ok_or_else(|| {
                AuthError::Forbidden(
                    "OIDC user is not in any authorized Klyro group (klyro-admins/operators/viewers)"
                        .into(),
                )
            })?;

        let username = info
            .preferred_username
            .or(info.name)
            .unwrap_or_else(|| info.sub.clone());

        let user = AuthenticatedUser {
            sub: info.sub,
            username,
            email: info.email.unwrap_or_default(),
            role,
            groups: info.groups,
            auth_method: "oidc".into(),
        };
        Ok((user, pending.return_to))
    }

    async fn discover(&self) -> Result<OidcDiscovery, AuthError> {
        if let Ok(guard) = self.discovery.read()
            && let Some(cached) = guard.as_ref()
        {
            return Ok(cached.clone());
        }
        let url = format!(
            "{}/.well-known/openid-configuration",
            self.config.issuer_url.trim_end_matches('/')
        );
        let body = self.backend_request(Method::GET, &url, None, None).await?;
        let disc: OidcDiscovery = serde_json::from_slice(&body)
            .map_err(|e| AuthError::Oidc(format!("invalid OIDC discovery document: {e}")))?;
        if let Ok(mut guard) = self.discovery.write() {
            *guard = Some(disc.clone());
        }
        Ok(disc)
    }

    async fn backend_request(
        &self,
        method: Method,
        public_url: &str,
        content_and_body: Option<(&str, String)>,
        auth_header: Option<&str>,
    ) -> Result<Vec<u8>, AuthError> {
        let (target_url, forwarded) = self.resolve_backend_target(public_url);
        let fwd_ref = forwarded
            .as_ref()
            .map(|(host, proto)| (host.as_str(), proto.as_str()));
        http_request(method, &target_url, content_and_body, auth_header, fwd_ref).await
    }

    /// Rewrites issuer-scoped backend requests (discovery/token/userinfo) to `internal_url`
    /// (e.g. `http://127.0.0.1:9091/authelia`) while preserving the public `Host` and
    /// `X-Forwarded-Proto` headers so Authelia serves requests without routing out through
    /// public DNS / Cloudflare / hairpin NAT.
    pub(crate) fn resolve_backend_target(
        &self,
        public_url: &str,
    ) -> (String, Option<(String, String)>) {
        let Some(internal_raw) = self.config.internal_url.as_deref() else {
            return (public_url.to_string(), None);
        };
        let issuer_base = self.config.issuer_url.trim_end_matches('/');
        let Some(suffix) = public_url.strip_prefix(issuer_base) else {
            return (public_url.to_string(), None);
        };
        if !suffix.is_empty() && !suffix.starts_with('/') && !suffix.starts_with('?') {
            return (public_url.to_string(), None);
        }
        let Ok(pub_uri) = public_url.parse::<Uri>() else {
            return (public_url.to_string(), None);
        };
        let Some(pub_host) = pub_uri.host() else {
            return (public_url.to_string(), None);
        };
        let host_hdr = match pub_uri.port_u16() {
            Some(port) => format!("{pub_host}:{port}"),
            None => pub_host.to_string(),
        };
        let proto = pub_uri.scheme_str().unwrap_or("https").to_string();
        let target = format!("{}{suffix}", internal_raw.trim_end_matches('/'));
        (target, Some((host_hdr, proto)))
    }
}

pub fn generate_pkce_s256() -> (String, String) {
    let verifier = random_hex_secret(32);
    let digest = sha256_bytes(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

fn sanitize_return_to(raw: Option<&str>) -> String {
    match raw {
        Some(path) if path.starts_with('/') && !path.starts_with("//") => path.to_string(),
        _ => "/".into(),
    }
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn verify_id_token_nonce(id_token: &str, expected_nonce: &str) -> Result<(), AuthError> {
    #[derive(Deserialize)]
    struct Claims {
        #[serde(default)]
        nonce: Option<String>,
    }
    let payload_b64 = id_token
        .split('.')
        .nth(1)
        .ok_or_else(|| AuthError::Oidc("malformed OIDC id_token JWT".into()))?;
    let raw = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|e| AuthError::Oidc(format!("invalid id_token payload encoding: {e}")))?;
    let claims: Claims = serde_json::from_slice(&raw)
        .map_err(|e| AuthError::Oidc(format!("invalid id_token claims JSON: {e}")))?;
    match claims.nonce.as_deref() {
        Some(n) if n == expected_nonce => Ok(()),
        _ => Err(AuthError::InvalidState),
    }
}

async fn cached_tls_connector() -> &'static TlsConnector {
    TLS_CONNECTOR
        .get_or_init(|| async {
            tokio::task::spawn_blocking(|| {
                let mut root_store = rustls::RootCertStore::empty();
                for ca_path in [
                    std::env::var("KLYRO_OIDC_CA_CERT").ok(),
                    Some("/etc/ssl/certs/ca-certificates.crt".into()),
                    Some("/etc/ssl/cert.pem".into()),
                ]
                .into_iter()
                .flatten()
                {
                    if let Ok(pem) = std::fs::read(&ca_path) {
                        let mut reader = std::io::BufReader::new(pem.as_slice());
                        for cert in rustls_pemfile::certs(&mut reader).flatten() {
                            let _ = root_store.add(cert);
                        }
                    }
                }
                let tls_cfg = rustls::ClientConfig::builder()
                    .with_root_certificates(root_store)
                    .with_no_client_auth();
                TlsConnector::from(Arc::new(tls_cfg))
            })
            .await
            .expect("tls connector init task")
        })
        .await
}

async fn send_http1<S>(io: S, req: Request<Full<Bytes>>) -> Result<Response<Incoming>, AuthError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| AuthError::Oidc(format!("HTTP/1 handshake: {e}")))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    sender
        .send_request(req)
        .await
        .map_err(|e| AuthError::Oidc(format!("HTTP request failed: {e}")))
}

async fn http_request(
    method: Method,
    raw_url: &str,
    content_and_body: Option<(&str, String)>,
    auth_header: Option<&str>,
    forwarded: Option<(&str, &str)>,
) -> Result<Vec<u8>, AuthError> {
    let uri: Uri = raw_url
        .parse()
        .map_err(|e| AuthError::Oidc(format!("invalid URL '{raw_url}': {e}")))?;
    let scheme = uri.scheme_str().unwrap_or("http");
    let host = uri
        .host()
        .ok_or_else(|| AuthError::Oidc(format!("URL missing host: '{raw_url}'")))?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = uri.port_u16().unwrap_or(default_port);
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let host_header = if let Some((fwd_host, _)) = forwarded {
        fwd_host.to_string()
    } else if uri.port_u16().is_some() {
        format!("{host}:{port}")
    } else {
        host.to_string()
    };

    let mut req_builder = Request::builder()
        .method(method)
        .uri(path_and_query)
        .header("host", host_header)
        .header("user-agent", "klyro-control-plane/0.1")
        .header("accept", "application/json");
    if let Some((_, fwd_proto)) = forwarded {
        req_builder = req_builder.header("x-forwarded-proto", fwd_proto);
    }
    if let Some(auth) = auth_header {
        req_builder = req_builder.header(AUTHORIZATION, auth);
    }
    let body = if let Some((ct, text)) = content_and_body {
        req_builder = req_builder.header(CONTENT_TYPE, ct);
        Full::new(Bytes::from(text))
    } else {
        Full::new(Bytes::new())
    };
    let req = req_builder
        .body(body)
        .map_err(|e| AuthError::Oidc(format!("build HTTP request: {e}")))?;

    let tcp = TcpStream::connect((host, port))
        .await
        .map_err(|e| AuthError::Oidc(format!("connect to {host}:{port}: {e}")))?;

    let resp = if scheme == "https" {
        let connector = cached_tls_connector().await;
        let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|e| AuthError::Oidc(format!("invalid TLS server name '{host}': {e}")))?;
        let tls = connector
            .connect(server_name, tcp)
            .await
            .map_err(|e| AuthError::Oidc(format!("TLS handshake with {host}:{port}: {e}")))?;
        send_http1(tls, req).await?
    } else {
        send_http1(tcp, req).await?
    };

    let status = resp.status();
    let collected = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| AuthError::Oidc(format!("read HTTP body: {e}")))?
        .to_bytes();

    if !status.is_success() {
        return Err(AuthError::Oidc(format!(
            "OIDC endpoint returned HTTP {}: {}",
            status,
            String::from_utf8_lossy(&collected)
        )));
    }
    Ok(collected.to_vec())
}
