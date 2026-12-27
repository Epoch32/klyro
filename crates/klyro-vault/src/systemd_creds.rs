use crate::keystore::{
    SYSTEMD_CRED_DIR, SYSTEMD_CRED_NAME, SYSTEMD_CRED_PATH, SYSTEMD_DROPIN_DIR,
    SYSTEMD_DROPIN_PATH, SystemdCredsCaps,
};
use crate::{MasterKey, VaultError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use zeroize::Zeroizing;

pub(crate) fn find_systemd_creds_bin() -> Option<PathBuf> {
    let fallback = Path::new("/usr/bin/systemd-creds");
    if fallback.is_file() {
        return Some(fallback.to_path_buf());
    }
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join("systemd-creds");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    return rest.split_whitespace().nth(1) == Some("0");
                }
            }
        }
        false
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub(crate) fn probe_caps(allow_system_paths: bool, credential_injected: bool) -> SystemdCredsCaps {
    let bin = find_systemd_creds_bin();
    let available = bin.is_some();
    let systemd_active = Path::new("/run/systemd/system").is_dir();
    let tpm2_status = match bin {
        Some(path) => match Command::new(path).arg("has-tpm2").output() {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                stdout
                    .lines()
                    .next()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "no".into())
            }
            Err(_) => "unavailable".into(),
        },
        None => "unavailable".into(),
    };
    let tpm2_available = tpm2_status == "yes";
    let dropin_installed = allow_system_paths && Path::new(SYSTEMD_DROPIN_PATH).is_file();

    SystemdCredsCaps {
        available,
        systemd_active,
        tpm2_status,
        tpm2_available,
        credential_injected,
        dropin_installed,
    }
}

pub(crate) fn decrypt_cred_file(path: &Path) -> Result<MasterKey, VaultError> {
    let bin = find_systemd_creds_bin()
        .ok_or_else(|| VaultError::Crypto("systemd-creds binary not found on host".into()))?;
    let out = Command::new(bin)
        .args([
            "decrypt",
            &format!("--name={SYSTEMD_CRED_NAME}"),
            &path.display().to_string(),
            "-",
        ])
        .output()
        .map_err(|e| VaultError::Crypto(format!("failed to invoke systemd-creds: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(VaultError::Crypto(format!(
            "systemd-creds decrypt failed: {}",
            stderr.trim()
        )));
    }
    let raw = Zeroizing::new(out.stdout);
    let text = std::str::from_utf8(&raw)
        .map_err(|_| VaultError::Crypto("decrypted credential is not valid UTF-8".into()))?;
    MasterKey::decode_b64(text)
}

pub(crate) fn write_systemd_cred(
    target: &Path,
    allow_system_paths: bool,
    key: &MasterKey,
    key_mode: &str,
) -> Result<PathBuf, VaultError> {
    if !matches!(key_mode, "auto" | "host" | "tpm2" | "host+tpm2") {
        return Err(VaultError::Crypto(format!(
            "unsupported systemd-creds key mode '{key_mode}' (expected auto, host, tpm2, or host+tpm2)"
        )));
    }
    let bin = find_systemd_creds_bin().ok_or_else(|| {
        VaultError::Crypto("systemd-creds binary is not available on this host".into())
    })?;

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        if parent == Path::new(SYSTEMD_CRED_DIR) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }

    // Best-effort host key initialization before encrypting.
    let _ = Command::new(&bin)
        .arg("setup")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let tmp_name = format!(
        ".{}.tmp.{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("klyro-master.cred"),
        std::process::id()
    );
    let tmp_path = target
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);

    let mut child = Command::new(&bin)
        .args([
            "encrypt",
            &format!("--name={SYSTEMD_CRED_NAME}"),
            &format!("--with-key={key_mode}"),
            "-",
            &tmp_path.display().to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| VaultError::Crypto(format!("failed to spawn systemd-creds: {e}")))?;

    let mut encoded = Zeroizing::new(String::with_capacity(48));
    encoded.push_str(&key.encode_b64());
    encoded.push('\n');
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(encoded.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| VaultError::Crypto(format!("failed waiting on systemd-creds: {e}")))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(VaultError::Crypto(format!(
            "systemd-creds encrypt failed: {}",
            stderr.trim()
        )));
    }

    // Verify decryption round-trip before replacing the live credential.
    let verified = match decrypt_cred_file(&tmp_path) {
        Ok(k) => k,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
    };
    if verified.key_id() != key.key_id() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(VaultError::Crypto(
            "systemd-creds round-trip key ID mismatch".into(),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp_path, target)?;

    if allow_system_paths {
        install_systemd_dropin()?;
    }
    Ok(target.to_path_buf())
}

pub(crate) fn install_systemd_dropin() -> Result<(), VaultError> {
    std::fs::create_dir_all(SYSTEMD_DROPIN_DIR)?;
    let content = format!(
        "# Managed by Klyro Vault — injects encrypted master key into RAM-only tmpfs.\n\
         [Service]\n\
         LoadCredentialEncrypted={SYSTEMD_CRED_NAME}:{SYSTEMD_CRED_PATH}\n"
    );
    std::fs::write(SYSTEMD_DROPIN_PATH, content)?;
    let _ = Command::new("systemctl")
        .arg("daemon-reload")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

pub(crate) fn remove_systemd_dropin(allow_system_paths: bool) {
    if !allow_system_paths {
        return;
    }
    let dropin = Path::new(SYSTEMD_DROPIN_PATH);
    if dropin.exists() {
        let _ = std::fs::remove_file(dropin);
        let _ = Command::new("systemctl")
            .arg("daemon-reload")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}
