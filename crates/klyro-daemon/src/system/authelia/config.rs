use super::lldap::load_lldap_state;
use super::render::render_managed_configuration;
use crate::system::sso::hash_authelia_secret;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const CONFIG_YML_PATH: &str = "/etc/authelia/configuration.yml";
pub const NOTIFICATION_TXT_PATH: &str = "/var/lib/authelia/notification.txt";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutheliaAccessRule {
    pub domain: String,
    pub policy: String, // "bypass" | "one_factor" | "two_factor" | "deny"
    #[serde(default)]
    pub subject: String, // optional e.g. "group:klyro-admins"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutheliaRegulation {
    pub max_retries: u32,
    pub find_time: String,
    pub ban_time: String,
}

impl Default for AutheliaRegulation {
    fn default() -> Self {
        Self {
            max_retries: 5,
            find_time: "2m".into(),
            ban_time: "5m".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutheliaSmtpConfig {
    pub mode: String, // "filesystem" | "smtp"
    #[serde(default)]
    pub address: String, // e.g. "submission://smtp.gmail.com:587"
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub sender: String,
}

impl Default for AutheliaSmtpConfig {
    fn default() -> Self {
        Self {
            mode: "filesystem".into(),
            address: String::new(),
            username: String::new(),
            password: String::new(),
            sender: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutheliaOidcClient {
    pub client_id: String,
    pub client_name: String,
    #[serde(default)]
    pub client_secret_digest: String,
    #[serde(default)]
    pub public: bool,
    #[serde(default = "default_one_factor")]
    pub authorization_policy: String,
    #[serde(default = "default_true")]
    pub require_pkce: bool,
    pub redirect_uris: Vec<String>,
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
}

fn default_one_factor() -> String {
    "one_factor".into()
}
fn default_true() -> bool {
    true
}
pub(crate) fn default_scopes() -> Vec<String> {
    vec![
        "openid".into(),
        "profile".into(),
        "email".into(),
        "groups".into(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutheliaManagedConfig {
    pub domain: String,
    pub default_policy: String, // "one_factor" | "two_factor"
    pub totp_issuer: String,
    pub webauthn_display_name: String,
    #[serde(default)]
    pub regulation: AutheliaRegulation,
    #[serde(default)]
    pub notifier: AutheliaSmtpConfig,
    #[serde(default)]
    pub access_rules: Vec<AutheliaAccessRule>,
    #[serde(default)]
    pub oidc_clients: Vec<AutheliaOidcClient>,
}

impl Default for AutheliaManagedConfig {
    fn default() -> Self {
        Self {
            domain: String::new(),
            default_policy: "one_factor".into(),
            totp_issuer: "Klyro".into(),
            webauthn_display_name: "Klyro Appliance".into(),
            regulation: AutheliaRegulation::default(),
            notifier: AutheliaSmtpConfig::default(),
            access_rules: Vec::new(),
            oidc_clients: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExtractedSecrets {
    pub domain: Option<String>,
    pub authelia_url: Option<String>,
    pub klyro_url: Option<String>,
    pub jwt_secret: Option<String>,
    pub session_secret: Option<String>,
    pub storage_key: Option<String>,
    pub oidc_hmac: Option<String>,
    pub klyro_client_id: Option<String>,
    pub klyro_client_digest: Option<String>,
}

fn extract_yaml_scalar(line: &str, key: &str) -> Option<String> {
    let rest = line.trim().strip_prefix(key)?;
    let val = rest.trim().trim_matches('\'').trim_matches('"');
    (!val.is_empty()).then(|| val.to_string())
}

/// Reads existing Authelia secrets from `/etc/authelia/configuration.yml` so editing policies,
/// SMTP, or OIDC clients never rotates keys or breaks existing sessions / SQLite DB!
pub fn extract_existing_secrets(raw: &str) -> ExtractedSecrets {
    let mut out = ExtractedSecrets::default();
    let mut section = "";
    let mut in_klyro_client = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if indent == 0 && trimmed.ends_with(':') {
            section = trimmed.trim_end_matches(':');
            in_klyro_client = false;
            continue;
        }
        match section {
            "identity_validation" => {
                if let Some(v) = extract_yaml_scalar(trimmed, "jwt_secret:") {
                    out.jwt_secret = Some(v);
                }
            }
            "session" => {
                if let Some(v) = extract_yaml_scalar(trimmed, "secret:") {
                    out.session_secret = Some(v);
                } else if let Some(v) = extract_yaml_scalar(trimmed, "authelia_url:") {
                    out.authelia_url = Some(v);
                } else if let Some(v) = extract_yaml_scalar(trimmed, "default_redirection_url:") {
                    out.klyro_url = Some(v.clone());
                    if let Some(host) = v.strip_prefix("https://").or_else(|| v.strip_prefix("http://")) {
                        out.domain = Some(host.split('/').next().unwrap_or("").to_string());
                    }
                }
            }
            "storage" => {
                if let Some(v) = extract_yaml_scalar(trimmed, "encryption_key:") {
                    out.storage_key = Some(v);
                }
            }
            "identity_providers" => {
                if let Some(v) = extract_yaml_scalar(trimmed, "hmac_secret:") {
                    out.oidc_hmac = Some(v);
                } else if trimmed.contains("client_id:") {
                    if trimmed.contains("klyro-ui") {
                        in_klyro_client = true;
                        out.klyro_client_id = Some("klyro-ui".into());
                    } else if trimmed.contains("nexus-ui") {
                        in_klyro_client = true;
                        out.klyro_client_id = Some("nexus-ui".into());
                    } else {
                        in_klyro_client = false;
                    }
                } else if in_klyro_client
                    && let Some(v) = extract_yaml_scalar(trimmed, "client_secret:")
                {
                    out.klyro_client_digest = Some(v);
                }
            }
            _ => {}
        }
    }
    out
}

pub fn load_managed_config(data_dir: &Path) -> AutheliaManagedConfig {
    let path = data_dir.join("authelia.json");
    let mut cfg = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<AutheliaManagedConfig>(&s).ok())
        .unwrap_or_default();
    if cfg.domain.is_empty()
        && let Ok(raw) = fs::read_to_string(CONFIG_YML_PATH)
    {
        let sec = extract_existing_secrets(&raw);
        if let Some(d) = sec.domain {
            cfg.domain = d;
        }
    }
    cfg
}

pub fn save_managed_config(data_dir: &Path, cfg: &AutheliaManagedConfig) -> Result<(), String> {
    let path = data_dir.join("authelia.json");
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("write authelia.json: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("rename authelia.json: {e}"))?;
    Ok(())
}

/// Validates rendered config against `authelia validate-config` before atomically applying and restarting.
pub async fn apply_managed_configuration(
    data_dir: &Path,
    cfg: &AutheliaManagedConfig,
) -> Result<(), String> {
    let raw = fs::read_to_string(CONFIG_YML_PATH)
        .map_err(|_| "Authelia is not configured yet — bootstrap HTTPS + SSO first".to_string())?;
    let secrets = extract_existing_secrets(&raw);
    let rsa_pem = fs::read_to_string("/etc/authelia/oidc_rsa.pem")
        .map_err(|e| format!("read /etc/authelia/oidc_rsa.pem: {e}"))?;

    let lldap_state = load_lldap_state(data_dir);
    let rendered = render_managed_configuration(cfg, &secrets, &rsa_pem, lldap_state.as_ref())?;
    let tmp_path = PathBuf::from("/etc/authelia/configuration.yml.new");
    fs::write(&tmp_path, &rendered).map_err(|e| format!("write temp config: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }

    let val = tokio::process::Command::new("authelia")
        .args(["validate-config", "--config"])
        .arg(&tmp_path)
        .output()
        .await
        .map_err(|e| format!("failed to run authelia validate-config: {e}"))?;
    if !val.status.success() {
        let _ = fs::remove_file(&tmp_path);
        let stderr = String::from_utf8_lossy(&val.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&val.stdout).trim().to_string();
        return Err(format!(
            "Authelia rejected config: {}",
            if !stderr.is_empty() { stderr } else { stdout }
        ));
    }

    fs::rename(&tmp_path, CONFIG_YML_PATH).map_err(|e| format!("replace configuration.yml: {e}"))?;
    save_managed_config(data_dir, cfg)?;

    let st = tokio::process::Command::new("systemctl")
        .args(["restart", "authelia"])
        .output()
        .await
        .map_err(|e| format!("systemctl restart authelia failed: {e}"))?;
    if !st.status.success() {
        return Err(format!(
            "authelia restart failed: {}",
            String::from_utf8_lossy(&st.stderr).trim()
        ));
    }
    Ok(())
}

pub async fn create_oidc_client(
    data_dir: &Path,
    client_id: &str,
    client_name: &str,
    redirect_uris: Vec<String>,
    public: bool,
    authorization_policy: &str,
    require_pkce: bool,
) -> Result<(AutheliaOidcClient, Option<String>), String> {
    let cid = client_id.trim().to_ascii_lowercase();
    if cid.is_empty()
        || cid == "klyro-ui"
        || !cid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(
            "client_id must be letters, digits, '-' or '_' (and cannot be 'klyro-ui')".into(),
        );
    }
    let clean_uris: Vec<String> = redirect_uris
        .into_iter()
        .map(|u| u.trim().to_string())
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .collect();
    if clean_uris.is_empty() {
        return Err("at least one valid http(s):// redirect URI is required".into());
    }

    let mut cfg = load_managed_config(data_dir);
    if cfg.oidc_clients.iter().any(|c| c.client_id == cid) {
        return Err(format!("OIDC client '{cid}' already exists"));
    }

    let (plain_secret, digest) = if public {
        (None, String::new())
    } else {
        let plain = klyro_auth::session::random_hex_secret(24);
        let hashed = hash_authelia_secret("pbkdf2", &plain).await?;
        (Some(plain), hashed)
    };

    let client = AutheliaOidcClient {
        client_id: cid,
        client_name: if client_name.trim().is_empty() {
            client_id.trim().to_string()
        } else {
            client_name.trim().to_string()
        },
        client_secret_digest: digest,
        public,
        authorization_policy: if authorization_policy == "two_factor" {
            "two_factor".into()
        } else {
            "one_factor".into()
        },
        require_pkce,
        redirect_uris: clean_uris,
        scopes: default_scopes(),
    };

    cfg.oidc_clients.push(client.clone());
    apply_managed_configuration(data_dir, &cfg).await?;
    Ok((client, plain_secret))
}

pub async fn delete_oidc_client(data_dir: &Path, client_id: &str) -> Result<(), String> {
    if client_id == "klyro-ui" {
        return Err("cannot delete built-in 'klyro-ui' OIDC client".into());
    }
    let mut cfg = load_managed_config(data_dir);
    let before = cfg.oidc_clients.len();
    cfg.oidc_clients.retain(|c| c.client_id != client_id);
    if cfg.oidc_clients.len() == before {
        return Err(format!("OIDC client '{client_id}' not found"));
    }
    apply_managed_configuration(data_dir, &cfg).await
}

/// Reads the latest filesystem notification (e.g. 2FA registration or password reset link).
pub fn read_latest_notification() -> Option<String> {
    let raw = fs::read_to_string(NOTIFICATION_TXT_PATH).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Keep the most recent ~30 lines so huge files don't clutter the UI
    let lines: Vec<&str> = trimmed.lines().collect();
    let start = lines.len().saturating_sub(30);
    Some(lines[start..].join("\n"))
}
