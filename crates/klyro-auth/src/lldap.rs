//! Shared LLDAP HTTP login, password-reset, and persisted state definitions used by
//! both `klyrod` and `klyroctl`.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub const LLDAP_HTTP_URL: &str = "http://127.0.0.1:17170";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LldapStoredState {
    pub base_dn: String,
    pub admin_username: String,
    pub admin_password: String,
    pub bind_username: String,
    pub bind_password: String,
}

/// Authenticates to LLDAP's simple-login endpoint via `curl` (stdin payload so credentials
/// never appear in `ps`) and returns the bearer JWT token.
pub async fn login_jwt(
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<String, String> {
    let payload = serde_json::json!({
        "username": username,
        "password": password,
    })
    .to_string();
    let url = format!("{}/auth/simple/login", base_url.trim_end_matches('/'));
    let mut child = Command::new("curl")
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
            &url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to execute curl for LLDAP login: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "LLDAP login failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let resp: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("invalid LLDAP login response: {e}"))?;
    resp.get("token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "LLDAP login did not return a JWT token".into())
}

/// Runs `lldap_set_password` against `base_url` to update a user's password.
pub async fn run_set_password(
    bin: &Path,
    base_url: &str,
    token: &str,
    username: &str,
    new_password: &str,
) -> Result<(), String> {
    let out = Command::new(bin)
        .args([
            "--base-url",
            base_url,
            "--token",
            token,
            "--username",
            username,
            "--password",
            new_password,
        ])
        .output()
        .await
        .map_err(|e| format!("failed to run lldap_set_password: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Err(format!(
            "lldap_set_password failed: {}",
            if !stderr.is_empty() { stderr } else { stdout }
        ));
    }
    Ok(())
}
