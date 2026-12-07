use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

const LLDAP_STATE_PATH: &str = "/var/lib/klyro/lldap.json";
const LLDAP_HTTP_URL: &str = "http://127.0.0.1:17170";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LldapStoredState {
    base_dn: String,
    admin_username: String,
    admin_password: String,
    bind_username: String,
    bind_password: String,
}

async fn lldap_login_jwt(username: &str, password: &str) -> Result<String> {
    let payload = serde_json::json!({ "username": username, "password": password }).to_string();
    let mut child = tokio::process::Command::new("curl")
        .args([
            "-fsS",
            "--connect-timeout",
            "5",
            "--max-time",
            "12",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            &format!("{LLDAP_HTTP_URL}/auth/simple/login"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to execute curl for LLDAP login")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(payload.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!(
            "LLDAP login failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let val: serde_json::Value =
        serde_json::from_slice(&out.stdout).context("invalid LLDAP login response")?;
    val.get("token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .context("LLDAP login did not return a JWT token")
}

/// Resets an LLDAP user's password via `lldap_set_password` and keeps `/var/lib/klyro/lldap.json`
/// synchronized when updating the LLDAP admin user.
pub async fn reset_lldap_password(username: &str, new_password: &str) -> Result<()> {
    let raw = fs::read_to_string(LLDAP_STATE_PATH)
        .with_context(|| format!("failed to read {LLDAP_STATE_PATH} (run with sudo)"))?;
    let mut st: LldapStoredState =
        serde_json::from_str(&raw).context("failed to parse LLDAP stored state")?;
    let token = lldap_login_jwt(&st.admin_username, &st.admin_password).await?;

    let bin = ["/usr/local/bin/lldap_set_password", "/usr/bin/lldap_set_password"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .unwrap_or("lldap_set_password");
    let out = tokio::process::Command::new(bin)
        .args([
            "--base-url",
            LLDAP_HTTP_URL,
            "--token",
            &token,
            "--username",
            username,
            "--password",
            new_password,
        ])
        .output()
        .await
        .context("failed to execute lldap_set_password")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!(
            "lldap_set_password failed: {}",
            if !stderr.is_empty() { stderr } else { stdout }
        );
    }

    if username.eq_ignore_ascii_case(&st.admin_username) {
        st.admin_password = new_password.to_string();
        let updated = serde_json::to_string_pretty(&st)?;
        let tmp = format!("{LLDAP_STATE_PATH}.tmp");
        fs::write(&tmp, updated)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, LLDAP_STATE_PATH)?;
    }
    Ok(())
}
