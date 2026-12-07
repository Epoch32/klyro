use super::host::read_hostname;
use super::now_unix_ms;
use crate::service::ControlService;
use klyro_core::manifest::{OffloadRoute, Provider, Workload};
use klyro_raft::StateCommand;
use klyro_vault::{EncryptedBundle, decrypt_with_passphrase, encrypt_with_passphrase};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode_hex(raw: &str) -> Result<Vec<u8>, String> {
    let s = raw.trim();
    #[allow(clippy::manual_is_multiple_of)]
    if s.len() % 2 != 0 {
        return Err("odd hex length".into());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for chunk in s.as_bytes().chunks_exact(2) {
        let pair = std::str::from_utf8(chunk).map_err(|_| "invalid utf8 hex")?;
        let byte = u8::from_str_radix(pair, 16).map_err(|_| "invalid hex byte")?;
        out.push(byte);
    }
    Ok(out)
}

const DATA_FILES: &[&str] = &[
    "router.json",
    "firewall.json",
    "routes.json",
    "routes-config.json",
    "wireguard.json",
    "dns.json",
    "dns-filter.json",
    "lldap.json",
    "backups.json",
    "cloud-mounts.json",
];

const SYSTEM_FILES: &[(&str, bool)] = &[
    ("/etc/caddy/Caddyfile", false),
    ("/etc/caddy/conf.d/klyro-routes.caddy", false),
    ("/etc/authelia/configuration.yml", true),
    ("/etc/authelia/users_database.yml", true),
    ("/etc/klyro/oidc.env", true),
    ("/etc/lldap/lldap_config.toml", true),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReincarnationPayload {
    pub schema_version: u32,
    pub created_at_ms: u64,
    pub hostname: String,
    pub providers: BTreeMap<String, Provider>,
    pub offloads: BTreeMap<String, OffloadRoute>,
    pub workloads: BTreeMap<String, Workload>,
    pub secrets_hex: BTreeMap<String, String>,
    pub data_files: BTreeMap<String, String>,
    pub system_files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReincarnationSummary {
    pub hostname: String,
    pub created_at_ms: u64,
    pub providers: usize,
    pub offloads: usize,
    pub workloads: usize,
    pub secrets: usize,
    pub data_files: Vec<String>,
    pub system_files: Vec<String>,
}

impl ReincarnationPayload {
    pub fn summarize(&self) -> ReincarnationSummary {
        ReincarnationSummary {
            hostname: self.hostname.clone(),
            created_at_ms: self.created_at_ms,
            providers: self.providers.len(),
            offloads: self.offloads.len(),
            workloads: self.workloads.len(),
            secrets: self.secrets_hex.len(),
            data_files: self.data_files.keys().cloned().collect(),
            system_files: self.system_files.keys().cloned().collect(),
        }
    }
}

pub fn collect_reincarnation_payload(svc: &ControlService) -> ReincarnationPayload {
    let st = svc.raft.state();
    let mut secrets_hex = BTreeMap::new();
    for (path, sealed) in &st.secrets {
        if let Ok(plain) = svc.vault.unseal(path, sealed) {
            secrets_hex.insert(path.clone(), encode_hex(&plain));
        }
    }

    let mut data_files = BTreeMap::new();
    for name in DATA_FILES {
        let p = svc.data_dir.join(name);
        if let Ok(raw) = fs::read_to_string(&p) {
            data_files.insert((*name).to_string(), raw);
        }
    }

    let mut system_files = BTreeMap::new();
    for (path, _) in SYSTEM_FILES {
        if let Ok(raw) = fs::read_to_string(path) {
            system_files.insert((*path).to_string(), raw);
        }
    }

    ReincarnationPayload {
        schema_version: 1,
        created_at_ms: now_unix_ms(),
        hostname: read_hostname(),
        providers: st.providers,
        offloads: st.offloads,
        workloads: st.workloads,
        secrets_hex,
        data_files,
        system_files,
    }
}

pub fn seal_reincarnation_bundle(
    payload: &ReincarnationPayload,
    passphrase: &str,
) -> Result<EncryptedBundle, String> {
    let bytes = serde_json::to_vec(payload).map_err(|e| format!("serialize payload: {e}"))?;
    encrypt_with_passphrase(passphrase, &bytes).map_err(|e| e.to_string())
}

pub fn open_reincarnation_bundle(
    bundle: &EncryptedBundle,
    passphrase: &str,
) -> Result<ReincarnationPayload, String> {
    let plain = decrypt_with_passphrase(passphrase, bundle).map_err(|e| e.to_string())?;
    serde_json::from_slice(&plain).map_err(|e| format!("invalid recovery payload JSON: {e}"))
}

fn write_atomic_file(path: &Path, content: &str, secret_mode: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("klyro-restore.tmp");
    fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    if secret_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

pub async fn apply_reincarnation_payload(
    svc: &ControlService,
    payload: &ReincarnationPayload,
    dry_run: bool,
) -> Result<ReincarnationSummary, String> {
    let summary = payload.summarize();
    if dry_run {
        return Ok(summary);
    }

    // 1. Re-seal Vault secrets into Raft using the target host's master key.
    for (path, hex) in &payload.secrets_hex {
        let plain = decode_hex(hex).map_err(|e| format!("invalid hex for secret '{path}': {e}"))?;
        let sealed = svc.vault.seal(path, &plain).map_err(|e| e.to_string())?;
        svc.raft
            .commit(StateCommand::PutSecret {
                path: path.clone(),
                sealed,
            })
            .await
            .map_err(|e| format!("commit secret '{path}': {e}"))?;
    }

    // 2. Commit providers, offloads, and workloads atomically into Raft.
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: payload.providers.clone(),
            offloads: payload.offloads.clone(),
            workloads: payload.workloads.clone(),
        })
        .await
        .map_err(|e| format!("commit Raft bundle: {e}"))?;

    // 3. Restore data_dir JSON configs (strict allowlist of filenames).
    for name in DATA_FILES {
        if let Some(content) = payload.data_files.get(*name) {
            let secret = matches!(*name, "wireguard.json" | "lldap.json" | "router.json");
            write_atomic_file(&svc.data_dir.join(name), content, secret)?;
        }
    }

    // 4. Restore system appliance configs when running as root.
    let is_root = unsafe { libc::geteuid() == 0 };
    if is_root {
        for (path, is_secret) in SYSTEM_FILES {
            if let Some(content) = payload.system_files.get(*path) {
                let _ = write_atomic_file(Path::new(path), content, *is_secret);
            }
        }
    }

    let _ = svc.sync_live_engines(&svc.raft.state());
    let _ = svc.sync_dnsmasq().await;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_reopens_reincarnation_bundle_cleanly() {
        let mut data_files = BTreeMap::new();
        data_files.insert("router.json".into(), "{}".into());
        let mut secrets = BTreeMap::new();
        secrets.insert("caddy/cloudflare_api_token".into(), encode_hex(b"cf-secret"));
        let payload = ReincarnationPayload {
            schema_version: 1,
            created_at_ms: 1_700_000_000_000,
            hostname: "klyro-node-1".into(),
            providers: BTreeMap::new(),
            offloads: BTreeMap::new(),
            workloads: BTreeMap::new(),
            secrets_hex: secrets,
            data_files,
            system_files: BTreeMap::new(),
        };
        let sealed = seal_reincarnation_bundle(&payload, "super-recovery-phrase").unwrap();
        let reopened = open_reincarnation_bundle(&sealed, "super-recovery-phrase").unwrap();
        assert_eq!(reopened.hostname, "klyro-node-1");
        assert_eq!(reopened.summarize().secrets, 1);
        assert_eq!(reopened.summarize().data_files, vec!["router.json"]);
        assert!(open_reincarnation_bundle(&sealed, "wrong-phrase").is_err());
    }
}
