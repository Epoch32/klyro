//! Managed database engines (PostgreSQL, Valkey, MariaDB) with Vault-backed credentials,
//! Cluster PKI TLS, backups/verification, and ZFS copy-on-write branching.

pub mod ops;
pub mod presets;
pub mod runtime;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbEngine {
    Postgres,
    Valkey,
    Mariadb,
}

impl DbEngine {
    pub fn as_str(&self) -> &'static str {
        match self {
            DbEngine::Postgres => "postgres",
            DbEngine::Valkey => "valkey",
            DbEngine::Mariadb => "mariadb",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            DbEngine::Postgres => "PostgreSQL",
            DbEngine::Valkey => "Valkey",
            DbEngine::Mariadb => "MariaDB",
        }
    }

    pub fn default_port(&self) -> u16 {
        match self {
            DbEngine::Postgres => 5432,
            DbEngine::Valkey => 6379,
            DbEngine::Mariadb => 3306,
        }
    }

    pub fn data_mount_path(&self) -> &'static str {
        match self {
            DbEngine::Postgres => "/var/lib/postgresql/data",
            DbEngine::Valkey => "/data",
            DbEngine::Mariadb => "/var/lib/mysql",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DbStorageBackend {
    #[default]
    Directory,
    ZfsDataset,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbPreset {
    pub engine: DbEngine,
    pub name: String,
    pub tagline: String,
    pub default_version: String,
    pub versions: Vec<String>,
    pub default_port: u16,
    pub default_user: String,
    pub default_database: String,
    pub recommended_cpus: u32,
    pub recommended_mem_mib: u64,
    pub protocol: String,
    pub supports_query: bool,
    pub supports_branching: bool,
}

fn default_host_bind() -> String {
    "127.0.0.1".into()
}

fn default_maxmemory_policy() -> String {
    "allkeys-lru".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbInstanceRecord {
    pub id: String,
    pub name: String,
    pub engine: DbEngine,
    pub version: String,
    pub oci_image: String,
    #[serde(default = "default_host_bind")]
    pub host_bind: String,
    pub port: u16,
    pub username: String,
    pub database: String,
    pub vault_secret_path: String,
    pub cpus: u32,
    pub mem_mib: u64,
    #[serde(default)]
    pub max_connections: u32,
    #[serde(default = "default_maxmemory_policy")]
    pub maxmemory_policy: String,
    #[serde(default)]
    pub tls_enabled: bool,
    #[serde(default)]
    pub storage_backend: DbStorageBackend,
    #[serde(default)]
    pub zfs_dataset: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub parent_snapshot: Option<String>,
    #[serde(default)]
    pub expires_at_ms: Option<u64>,
    #[serde(default = "klyro_core::default_true")]
    pub autostart: bool,
    pub created_at_ms: u64,
    #[serde(default)]
    pub last_backup_at_ms: Option<u64>,
    #[serde(default)]
    pub last_verified_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbBackupRecord {
    pub id: String,
    pub db_id: String,
    pub filename: String,
    pub size_bytes: u64,
    pub created_at_ms: u64,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub verified_at_ms: Option<u64>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DbHealthStatus {
    pub reachable: bool,
    pub latency_ms: u64,
    pub data_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbInstanceView {
    #[serde(flatten)]
    pub record: DbInstanceRecord,
    pub state: String,
    pub data_dir: String,
    pub health: DbHealthStatus,
    pub backups_count: usize,
    pub connection_uri_redacted: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbCredentialsView {
    pub username: String,
    pub password: String,
    pub database: String,
    pub host: String,
    pub port: u16,
    pub tls_enabled: bool,
    pub uri: String,
    pub cli_command: String,
    pub env_snippet: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbQueryResult {
    pub ok: bool,
    pub output: String,
    pub error: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZfsParentOption {
    pub name: String,
    pub avail_bytes: u64,
}

pub fn databases_root(data_dir: &Path) -> PathBuf {
    data_dir.join("databases")
}

pub fn instance_dir(data_dir: &Path, id: &str) -> PathBuf {
    databases_root(data_dir).join(id)
}

pub fn backups_dir(data_dir: &Path, id: &str) -> PathBuf {
    instance_dir(data_dir, id).join("backups")
}

pub fn vault_secret_path(id: &str) -> String {
    format!("databases/{id}/password")
}

pub fn load_registry(data_dir: &Path) -> Vec<DbInstanceRecord> {
    klyro_core::util::load_json_or_default(&databases_root(data_dir).join("registry.json"))
}

pub fn save_registry(data_dir: &Path, items: &[DbInstanceRecord]) -> Result<(), String> {
    klyro_core::util::save_json_atomic(
        &databases_root(data_dir).join("registry.json"),
        &items,
        None,
    )
}

pub fn load_backups(data_dir: &Path, id: &str) -> Vec<DbBackupRecord> {
    klyro_core::util::load_json_or_default(&instance_dir(data_dir, id).join("backups.json"))
}

pub fn save_backups(
    data_dir: &Path,
    id: &str,
    items: &[DbBackupRecord],
) -> Result<(), String> {
    klyro_core::util::save_json_atomic(&instance_dir(data_dir, id).join("backups.json"), &items, None)
}

pub fn validate_db_id(raw: &str) -> Result<String, String> {
    let clean = raw.trim().to_ascii_lowercase();
    if clean.len() < 2
        || clean.len() > 40
        || !clean
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || clean.starts_with('-')
        || clean.ends_with('-')
    {
        return Err("database id must be 2..=40 lowercase letters, digits, or '-'".into());
    }
    Ok(clean)
}

pub fn validate_db_identifier(raw: &str, label: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 63 {
        return Err(format!("{label} must be 1..=63 characters"));
    }
    let bytes = clean.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err(format!("{label} must start with a letter or '_'"));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        return Err(format!("{label} may only contain ASCII letters, digits, or '_'"));
    }
    Ok(clean.to_string())
}

pub fn validate_host_bind(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty() {
        return Ok("127.0.0.1".into());
    }
    if clean.eq_ignore_ascii_case("localhost") {
        return Ok("127.0.0.1".into());
    }
    clean
        .parse::<IpAddr>()
        .map(|ip| ip.to_string())
        .map_err(|_| format!("invalid bind address '{clean}' (expected IP address or 'localhost')"))
}

pub fn validate_version_tag(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty()
        || clean.len() > 40
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!("invalid version tag '{clean}'"));
    }
    Ok(clean.to_string())
}

pub fn validate_zfs_dataset(raw: &str) -> Result<String, String> {
    let clean = raw.trim().trim_end_matches('/');
    if clean.is_empty()
        || clean.len() > 160
        || clean.starts_with('/')
        || clean.contains("..")
        || !clean.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/')
        })
    {
        return Err(format!("invalid ZFS dataset '{clean}'"));
    }
    Ok(clean.to_string())
}

pub fn allocate_port(existing: &[DbInstanceRecord], engine: DbEngine) -> u16 {
    let start = engine.default_port();
    let used: std::collections::BTreeSet<u16> = existing.iter().map(|r| r.port).collect();
    for port in start..u16::MAX {
        if !used.contains(&port) {
            return port;
        }
    }
    start
}

/// Generates a 24-character URL-safe alphanumeric database password.
pub fn generate_db_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let seed = klyro_vault::generate_ephemeral_subkey();
    let mut out = String::with_capacity(24);
    for b in &seed[..24] {
        let idx = (*b as usize) % ALPHABET.len();
        out.push(ALPHABET[idx] as char);
    }
    out
}

pub fn resolve_client_host(host_bind: &str) -> String {
    if host_bind == "0.0.0.0" || host_bind == "::" {
        "127.0.0.1".into()
    } else {
        host_bind.to_string()
    }
}
