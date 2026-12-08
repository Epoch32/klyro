use anyhow::{Context, Result, anyhow};
use klyro_auth::lldap::{LLDAP_HTTP_URL, LldapStoredState, login_jwt, run_set_password};
use std::fs;
use std::path::Path;

const LLDAP_STATE_PATH: &str = "/var/lib/klyro/lldap.json";

/// Resets an LLDAP user's password via `lldap_set_password` and keeps `/var/lib/klyro/lldap.json`
/// synchronized when updating the LLDAP admin user.
pub async fn reset_lldap_password(username: &str, new_password: &str) -> Result<()> {
    let raw = fs::read_to_string(LLDAP_STATE_PATH)
        .with_context(|| format!("failed to read {LLDAP_STATE_PATH} (run with sudo)"))?;
    let mut st: LldapStoredState =
        serde_json::from_str(&raw).context("failed to parse LLDAP stored state")?;
    let token = login_jwt(LLDAP_HTTP_URL, &st.admin_username, &st.admin_password)
        .await
        .map_err(|e| anyhow!(e))?;

    let bin = ["/usr/local/bin/lldap_set_password", "/usr/bin/lldap_set_password"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .unwrap_or("lldap_set_password");
    run_set_password(Path::new(bin), LLDAP_HTTP_URL, &token, username, new_password)
        .await
        .map_err(|e| anyhow!(e))?;

    if username.eq_ignore_ascii_case(&st.admin_username) {
        st.admin_password = new_password.to_string();
        klyro_core::util::save_json_atomic(Path::new(LLDAP_STATE_PATH), &st, Some(0o600))
            .map_err(|e| anyhow!(e))?;
    }
    Ok(())
}
