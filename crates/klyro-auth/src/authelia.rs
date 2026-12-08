use crate::session::random_hex_secret;

pub const CADDY_LOCAL_CA_PATH: &str =
    "/var/lib/caddy/.local/share/caddy/pki/authorities/local/root.crt";

/// Returns true for local/LAN hostnames that should use Caddy's built-in internal CA
/// rather than public Let's Encrypt ACME.
pub fn is_local_domain(domain: &str) -> bool {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    !d.contains('.')
        || d.ends_with(".local")
        || d.ends_with(".lan")
        || d.ends_with(".home.arpa")
        || d.ends_with(".internal")
        || d.ends_with(".localhost")
}

/// Normalizes a user-entered node hostname (e.g. `klyro`) into an HTTPS-ready domain (`klyro.local`),
/// while preserving any full domain the user explicitly entered (e.g. `klyro.example.com`).
pub fn normalize_appliance_domain(hostname_or_domain: &str) -> String {
    let trimmed = hostname_or_domain.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        return "klyro.local".into();
    }
    if trimmed.contains('.') {
        trimmed.to_ascii_lowercase()
    } else {
        format!("{}.local", trimmed.to_ascii_lowercase())
    }
}

/// Configuration inputs for generating a bundled Caddy + Authelia v4.38+ OIDC setup
/// under a single HTTPS hostname (`https://<domain>` + `https://<domain>/authelia`).
#[derive(Debug, Clone)]
pub struct AutheliaBootstrapConfig {
    pub domain: String,
    pub klyro_public_url: String,
    pub authelia_public_url: String,
    pub listen_addr: String,
    pub client_id: String,
    pub client_secret: String,
    pub client_secret_digest: String,
    pub admin_username: String,
    pub admin_display_name: String,
    pub admin_email: String,
    pub admin_password_hash: String,
    pub identity_validation_secret: String,
    pub session_secret: String,
    pub storage_encryption_key: String,
    pub oidc_hmac_secret: String,
    pub oidc_rsa_pem: Option<String>,
}

impl AutheliaBootstrapConfig {
    /// Creates a ready-to-write single-hostname Caddy + Authelia bootstrap bundle with fresh secrets.
    pub fn for_domain(hostname_or_domain: impl AsRef<str>) -> Self {
        let domain = normalize_appliance_domain(hostname_or_domain.as_ref());
        let klyro_url = format!("https://{domain}");
        let authelia_url = format!("https://{domain}/authelia");
        Self::generate(domain, klyro_url, authelia_url)
    }

    pub fn generate(
        domain: impl Into<String>,
        klyro_public_url: impl Into<String>,
        authelia_public_url: impl Into<String>,
    ) -> Self {
        let domain = domain.into();
        let client_secret = random_hex_secret(32);
        Self {
            klyro_public_url: klyro_public_url.into(),
            authelia_public_url: authelia_public_url.into(),
            listen_addr: "tcp://127.0.0.1:9091/authelia".into(),
            client_id: "klyro-ui".into(),
            client_secret_digest: format!("$plaintext${client_secret}"),
            client_secret,
            admin_username: "admin".into(),
            admin_display_name: "Klyro Administrator".into(),
            admin_email: format!("admin@{domain}"),
            admin_password_hash: "$argon2id$v=19$m=65536,t=3,p=4$REPLACE_VIA_AUTHELIA_CRYPTO_HASH"
                .into(),
            identity_validation_secret: random_hex_secret(32),
            session_secret: random_hex_secret(32),
            storage_encryption_key: random_hex_secret(32),
            oidc_hmac_secret: random_hex_secret(32),
            oidc_rsa_pem: None,
            domain,
        }
    }
}

/// Computes the Authelia session cookie domain so sibling subdomains (e.g. `app.example.com`
/// alongside `klyro.example.com`) share SSO login sessions automatically.
pub fn session_cookie_domain(domain: &str) -> String {
    let clean = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if is_local_domain(&clean) {
        return clean;
    }
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() >= 3 {
        parts[1..].join(".")
    } else {
        clean
    }
}

/// Renders `/etc/caddy/Caddyfile` terminating HTTPS for the appliance hostname and
/// reverse-proxying `/authelia*` to Authelia (`127.0.0.1:9091`) and `/` to `klyrod` (`127.0.0.1:8080`).
pub fn render_caddyfile(cfg: &AutheliaBootstrapConfig) -> String {
    let tls_directive = if is_local_domain(&cfg.domain) {
        "    tls internal\n\n"
    } else {
        ""
    };
    format!(
        r#"# Managed by Klyro first-boot setup
{domain} {{
{tls}    encode zstd gzip

    header {{
        X-Content-Type-Options "nosniff"
        Referrer-Policy "strict-origin-when-cross-origin"
    }}

    handle /authelia* {{
        reverse_proxy 127.0.0.1:9091
    }}

    handle {{
        reverse_proxy 127.0.0.1:8080 {{
            flush_interval -1
        }}
    }}
}}

import /etc/caddy/conf.d/*.caddy
"#,
        domain = cfg.domain,
        tls = tls_directive,
    )
}

/// Renders `/etc/authelia/configuration.yml` pre-wired to Klyro via OIDC 1.0 + PKCE (S256).
pub fn render_authelia_configuration(cfg: &AutheliaBootstrapConfig) -> String {
    let redirect = format!(
        "{}/auth/callback",
        cfg.klyro_public_url.trim_end_matches('/')
    );
    let jwks_key_yaml = match &cfg.oidc_rsa_pem {
        Some(pem) => {
            let indented = pem
                .trim()
                .lines()
                .map(|l| format!("          {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("|\n{indented}")
        }
        None => r#"{{ secret "/etc/authelia/oidc_rsa.pem" | mindent 10 "|" | msquote }}"#.into(),
    };
    format!(
        r#"---
theme: auto

server:
  address: '{listen}'

log:
  level: info

totp:
  issuer: 'Klyro'

webauthn:
  display_name: 'Klyro Appliance'

identity_validation:
  reset_password:
    jwt_secret: '{jwt_secret}'

authentication_backend:
  file:
    path: '/etc/authelia/users_database.yml'
    password:
      algorithm: argon2

access_control:
  default_policy: one_factor

session:
  secret: '{session_secret}'
  cookies:
    - domain: '{domain}'
      authelia_url: '{authelia_url}'
      default_redirection_url: '{klyro_url}'

regulation:
  max_retries: 5
  find_time: 2m
  ban_time: 5m

storage:
  encryption_key: '{storage_key}'
  local:
    path: '/var/lib/authelia/db.sqlite3'

notifier:
  filesystem:
    filename: '/var/lib/authelia/notification.txt'

identity_providers:
  oidc:
    hmac_secret: '{oidc_hmac}'
    jwks:
      - key_id: 'klyro-default'
        algorithm: 'RS256'
        use: 'sig'
        key: {jwks_key}
    clients:
      - client_id: '{client_id}'
        client_name: 'Klyro Control Plane'
        client_secret: '{client_secret_digest}'
        public: false
        authorization_policy: 'one_factor'
        require_pkce: true
        pkce_challenge_method: 'S256'
        redirect_uris:
          - '{redirect}'
        scopes:
          - 'openid'
          - 'profile'
          - 'email'
          - 'groups'
        userinfo_signed_response_alg: 'none'
        token_endpoint_auth_method: 'client_secret_basic'
"#,
        listen = cfg.listen_addr,
        jwt_secret = cfg.identity_validation_secret,
        session_secret = cfg.session_secret,
        domain = session_cookie_domain(&cfg.domain),
        authelia_url = cfg.authelia_public_url.trim_end_matches('/'),
        klyro_url = cfg.klyro_public_url.trim_end_matches('/'),
        storage_key = cfg.storage_encryption_key,
        oidc_hmac = cfg.oidc_hmac_secret,
        jwks_key = jwks_key_yaml,
        client_id = cfg.client_id,
        client_secret_digest = cfg.client_secret_digest,
        redirect = redirect,
    )
}

/// Renders `/etc/authelia/users_database.yml` placing the initial admin into `klyro-admins`.
pub fn render_authelia_users_db(cfg: &AutheliaBootstrapConfig) -> String {
    format!(
        r#"---
users:
  {username}:
    disabled: false
    displayname: '{display_name}'
    password: '{password_hash}'
    email: '{email}'
    groups:
      - 'klyro-admins'
"#,
        username = cfg.admin_username,
        display_name = cfg.admin_display_name,
        password_hash = cfg.admin_password_hash,
        email = cfg.admin_email,
    )
}

/// Renders `/etc/klyro/oidc.env` so `klyrod` connects automatically to the bundled Authelia IdP.
pub fn render_klyro_oidc_env(cfg: &AutheliaBootstrapConfig) -> String {
    let internal_url = cfg
        .listen_addr
        .strip_prefix("tcp://")
        .map(|rest| format!("http://{rest}"))
        .unwrap_or_else(|| "http://127.0.0.1:9091/authelia".into());
    let mut env = format!(
        "KLYRO_OIDC_ISSUER={}\n\
         KLYRO_OIDC_INTERNAL_URL={}\n\
         KLYRO_OIDC_CLIENT_ID={}\n\
         KLYRO_OIDC_CLIENT_SECRET={}\n\
         KLYRO_OIDC_REDIRECT_URI={}/auth/callback\n",
        cfg.authelia_public_url.trim_end_matches('/'),
        internal_url.trim_end_matches('/'),
        cfg.client_id,
        cfg.client_secret,
        cfg.klyro_public_url.trim_end_matches('/'),
    );
    if is_local_domain(&cfg.domain) {
        env.push_str(&format!("KLYRO_OIDC_CA_CERT={CADDY_LOCAL_CA_PATH}\n"));
    }
    env
}

/// Runs `authelia crypto hash generate <algorithm>` (e.g. `"argon2"` or `"pbkdf2"`)
/// and extracts the PHC `$argon2...` / `$pbkdf2...` digest string.
pub async fn hash_authelia_secret(algorithm: &str, secret: &str) -> Result<String, String> {
    let out = tokio::process::Command::new("authelia")
        .args(["crypto", "hash", "generate", algorithm, "--password", secret])
        .output()
        .await
        .map_err(|e| format!("failed to run authelia crypto hash ({algorithm}): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "authelia {algorithm} hash failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Digest:") {
            let hash = rest.trim();
            if hash.starts_with('$') {
                return Ok(hash.to_string());
            }
        }
        let trimmed = line.trim();
        if trimmed.starts_with("$argon2") || trimmed.starts_with("$pbkdf2") {
            return Ok(trimmed.to_string());
        }
    }
    Err(format!(
        "could not parse {algorithm} digest from authelia output: {stdout}"
    ))
}
