use crate::ui;
use anyhow::{Context, Result, bail};
use klyro_vault::{EncryptedBundle, decrypt_with_passphrase};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
struct BundlePreview {
    hostname: String,
    created_at_ms: u64,
    #[serde(default)]
    providers: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    offloads: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    workloads: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    secrets_hex: BTreeMap<String, String>,
    #[serde(default)]
    data_files: BTreeMap<String, String>,
    #[serde(default)]
    system_files: BTreeMap<String, String>,
}

const ALLOWED_SYSTEM_PATHS: &[(&str, bool)] = &[
    ("/etc/caddy/Caddyfile", false),
    ("/etc/caddy/conf.d/klyro-routes.caddy", false),
    ("/etc/authelia/configuration.yml", true),
    ("/etc/authelia/users_database.yml", true),
    ("/etc/klyro/oidc.env", true),
    ("/etc/lldap/lldap_config.toml", true),
];

pub async fn run_restore(
    bundle_path: &Path,
    passphrase_arg: Option<String>,
    data_dir: &Path,
    dry_run: bool,
    no_restart: bool,
    json: bool,
) -> Result<bool> {
    let raw = fs::read_to_string(bundle_path)
        .with_context(|| format!("failed to read recovery bundle '{}'", bundle_path.display()))?;
    let encrypted: EncryptedBundle =
        serde_json::from_str(&raw).context("file is not a valid Klyro encrypted recovery bundle")?;

    let interactive = !json && passphrase_arg.is_none() && std::io::stdin().is_terminal();
    let passphrase = if let Some(p) = passphrase_arg {
        p
    } else if interactive {
        cliclack::intro("Klyro Bare-Metal Reincarnation Restore")?;
        cliclack::password("Recovery passphrase").interact()?
    } else {
        bail!("--passphrase is required when stdin is not interactive");
    };

    let plain = decrypt_with_passphrase(passphrase.trim(), &encrypted)
        .context("decryption failed — check your recovery passphrase")?;
    let payload: BundlePreview =
        serde_json::from_slice(&plain).context("decrypted recovery payload is malformed")?;

    if !json {
        ui::header_line(&format!("Recovery Bundle · {}", payload.hostname));
        ui::print_kv(&[
            ("Workloads", payload.workloads.len().to_string()),
            ("Providers", payload.providers.len().to_string()),
            ("Offload Routes", payload.offloads.len().to_string()),
            ("Vault Secrets", payload.secrets_hex.len().to_string()),
            ("Data Configs", payload.data_files.len().to_string()),
            ("System Files", payload.system_files.len().to_string()),
            ("Created (ms)", payload.created_at_ms.to_string()),
        ]);
    }

    if dry_run {
        if json {
            ui::print_json(&serde_json::json!({
                "ok": true,
                "dry_run": true,
                "hostname": payload.hostname,
                "workloads": payload.workloads.len(),
                "secrets": payload.secrets_hex.len(),
                "data_files": payload.data_files.keys().collect::<Vec<_>>(),
                "system_files": payload.system_files.keys().collect::<Vec<_>>(),
            }))?;
        } else {
            println!("{} Dry-run verified — no files modified.", ui::ok("✓"));
        }
        return Ok(true);
    }

    fs::create_dir_all(data_dir)
        .with_context(|| format!("failed to create {}", data_dir.display()))?;
    for (name, content) in &payload.data_files {
        if name.contains('/') || name.contains("..") {
            continue;
        }
        let target = data_dir.join(name);
        write_atomic(&target, content, matches!(name.as_str(), "wireguard.json" | "lldap.json" | "router.json"))?;
    }

    for (sys_path, is_secret) in ALLOWED_SYSTEM_PATHS {
        if let Some(content) = payload.system_files.get(*sys_path) {
            write_atomic(&PathBuf::from(sys_path), content, *is_secret)?;
        }
    }

    // Save the decrypted payload staging file (0600) so `klyrod` / operator can import Raft state too.
    let stage_path = data_dir.join("recovery-staged.json");
    write_atomic(&stage_path, &String::from_utf8_lossy(&plain), true)?;

    if !no_restart {
        for svc in ["lldap", "authelia", "caddy", "klyrod"] {
            let _ = tokio::process::Command::new("systemctl")
                .args(["restart", svc])
                .output()
                .await;
        }
    }

    if json {
        ui::print_json(&serde_json::json!({
            "ok": true,
            "restored": true,
            "hostname": payload.hostname,
            "staged_path": stage_path.display().to_string(),
        }))?;
    } else if interactive {
        cliclack::outro(format!(
            "Reincarnated '{}' configs into {}!",
            payload.hostname,
            data_dir.display()
        ))?;
    } else {
        println!(
            "{} Reincarnated '{}' into {}",
            ui::ok("✓"),
            ui::bold(&payload.hostname),
            data_dir.display()
        );
    }
    Ok(true)
}

fn write_atomic(path: &Path, content: &str, secret_mode: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("klyro-restore.tmp");
    fs::write(&tmp, content).with_context(|| format!("failed to write {}", tmp.display()))?;
    #[cfg(unix)]
    if secret_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}
