//! LLDAP service management and GraphQL API client for safe, transactional user & group management.

use super::lldap_client::{
    add_user_to_group_with_token, create_group_with_token, graphql,
    list_users_and_groups_with_token, login_jwt, remove_user_from_group_with_token,
    run_set_password,
};
use crate::system::host::resolve_binary;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

pub const LLDAP_CONFIG_PATH: &str = "/etc/lldap/lldap_config.toml";
pub const LLDAP_HTTP_URL: &str = "http://127.0.0.1:17170";
pub const LLDAP_LDAP_URL: &str = "ldap://127.0.0.1:3890";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LldapStoredState {
    pub base_dn: String,
    pub admin_username: String,
    pub admin_password: String,
    pub bind_username: String,
    pub bind_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LldapGroup {
    pub id: i64,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LldapUser {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub groups: Vec<String>,
    pub creation_date: String,
}

pub fn domain_to_base_dn(domain: &str) -> String {
    let clean = domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let parts: Vec<String> = clean
        .split('.')
        .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .map(|p| format!("dc={p}"))
        .collect();
    if parts.is_empty() {
        "dc=nexus,dc=local".into()
    } else {
        parts.join(",")
    }
}

pub fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("lldap.json")
}

pub fn load_lldap_state(data_dir: &Path) -> Option<LldapStoredState> {
    fs::read_to_string(state_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn save_lldap_state(data_dir: &Path, st: &LldapStoredState) -> Result<(), String> {
    let p = state_path(data_dir);
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("write lldap.json: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &p).map_err(|e| format!("rename lldap.json: {e}"))?;
    Ok(())
}

pub fn is_lldap_installed() -> bool {
    resolve_binary("lldap").is_some()
}

pub async fn is_lldap_active() -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", "lldap"])
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn ensure_lldap_systemd_unit(lldap_bin: &Path) -> Result<(), String> {
    let unit = format!(
        "[Unit]\n\
Description=LLDAP Lightweight LDAP Directory (Nexus Bundled)\n\
After=network-online.target\n\
Wants=network-online.target\n\
ConditionPathExists={LLDAP_CONFIG_PATH}\n\n\
[Service]\n\
Type=simple\n\
ExecStart={} run --config-file {LLDAP_CONFIG_PATH}\n\
Restart=on-failure\n\
RestartSec=3s\n\
StateDirectory=lldap\n\n\
[Install]\n\
WantedBy=multi-user.target\n",
        lldap_bin.display()
    );
    fs::write("/etc/systemd/system/lldap.service", unit)
        .map_err(|e| format!("write lldap.service: {e}"))
}

/// Initializes `/etc/lldap/lldap_config.toml` + `lldap.service`, starts LLDAP, seeds
/// `nexus-admins`, `nexus-operators`, `nexus-viewers`, and creates the `authelia_bind` service user.
pub async fn bootstrap_lldap(
    data_dir: &Path,
    domain: &str,
    admin_password: &str,
) -> Result<LldapStoredState, String> {
    let lldap_bin = resolve_binary("lldap").ok_or_else(|| {
        "lldap is not installed — click 'Install LLDAP' first".to_string()
    })?;
    if admin_password.len() < 8 {
        return Err("admin password must be at least 8 characters".into());
    }

    let base_dn = domain_to_base_dn(domain);
    let existing = load_lldap_state(data_dir);
    let bind_password = existing
        .as_ref()
        .map(|s| s.bind_password.clone())
        .unwrap_or_else(|| nexus_auth::session::random_hex_secret(20));

    fs::create_dir_all("/etc/lldap").map_err(|e| format!("mkdir /etc/lldap: {e}"))?;
    fs::create_dir_all("/var/lib/lldap").map_err(|e| format!("mkdir /var/lib/lldap: {e}"))?;

    if !Path::new(LLDAP_CONFIG_PATH).exists() {
        let jwt_secret = nexus_auth::session::random_hex_secret(32);
        let key_seed = nexus_auth::session::random_hex_secret(32);
        let toml_cfg = format!(
            "verbose = false\n\
ldap_host = \"127.0.0.1\"\n\
ldap_port = 3890\n\
http_host = \"127.0.0.1\"\n\
http_port = 17170\n\
http_url = \"http://127.0.0.1:17170\"\n\
jwt_secret = \"{jwt_secret}\"\n\
ldap_base_dn = \"{base_dn}\"\n\
ldap_user_dn = \"admin\"\n\
ldap_user_email = \"admin@{}\"\n\
ldap_user_pass = \"{}\"\n\
database_url = \"sqlite:///var/lib/lldap/users.db?mode=rwc\"\n\
key_seed = \"{key_seed}\"\n",
            domain.trim().trim_end_matches('.'),
            admin_password.replace('\\', "\\\\").replace('"', "\\\"")
        );
        fs::write(LLDAP_CONFIG_PATH, toml_cfg).map_err(|e| format!("write lldap_config.toml: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(LLDAP_CONFIG_PATH, fs::Permissions::from_mode(0o600));
        }
    }

    ensure_lldap_systemd_unit(&lldap_bin)?;

    let reload = Command::new("systemctl")
        .arg("daemon-reload")
        .output()
        .await
        .map_err(|e| format!("systemctl daemon-reload failed: {e}"))?;
    if !reload.status.success() {
        return Err(format!(
            "systemctl daemon-reload failed: {}",
            String::from_utf8_lossy(&reload.stderr).trim()
        ));
    }
    let _ = Command::new("systemctl")
        .args(["reset-failed", "lldap.service"])
        .output()
        .await;
    let st_cmd = Command::new("systemctl")
        .args(["enable", "--now", "lldap.service"])
        .output()
        .await
        .map_err(|e| format!("systemctl enable lldap.service: {e}"))?;
    if !st_cmd.status.success() {
        return Err(format!(
            "lldap service failed to start: {}",
            String::from_utf8_lossy(&st_cmd.stderr).trim()
        ));
    }
    let _ = Command::new("systemctl")
        .args(["restart", "lldap.service"])
        .output()
        .await;

    let state = LldapStoredState {
        base_dn,
        admin_username: "admin".into(),
        admin_password: admin_password.to_string(),
        bind_username: "authelia_bind".into(),
        bind_password: bind_password.clone(),
    };

    // Wait up to 8s for LLDAP HTTP API to accept login
    let mut token = None;
    for _ in 0..16 {
        if let Ok(t) = login_jwt(&state).await {
            token = Some(t);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let token = token.ok_or_else(|| {
        "LLDAP started but login failed — verify admin password matches the existing LLDAP database"
            .to_string()
    })?;

    // Seed Nexus RBAC groups + bind service user via GraphQL
    let (users, mut groups) = list_users_and_groups_with_token(&token).await?;
    for req_group in ["nexus-admins", "nexus-operators", "nexus-viewers"] {
        if !groups.iter().any(|g| g.display_name == req_group) {
            let created = create_group_with_token(&token, req_group).await?;
            groups.push(created);
        }
    }

    // Ensure `admin` is in `nexus-admins`
    if let Some(adm_grp) = groups.iter().find(|g| g.display_name == "nexus-admins") {
        let already = users
            .iter()
            .find(|u| u.id == "admin")
            .is_some_and(|u| u.groups.iter().any(|g| g == "nexus-admins"));
        if !already {
            let _ = add_user_to_group_with_token(&token, "admin", adm_grp.id).await;
        }
    }

    // Ensure dedicated `authelia_bind` service user exists with password manager permissions
    if !users.iter().any(|u| u.id == state.bind_username) {
        let _ = graphql(
            &token,
            "mutation($user: CreateUserInput!) { createUser(user: $user) { id } }",
            serde_json::json!({
                "user": {
                    "id": state.bind_username,
                    "email": format!("authelia-bind@{}", domain.trim()),
                    "displayName": "Authelia LDAP Bind Service",
                }
            }),
        )
        .await?;
    }
    run_set_password(&token, &state.bind_username, &bind_password).await?;
    if let Some(pm_grp) = groups
        .iter()
        .find(|g| g.display_name == "lldap_password_manager")
        .or_else(|| groups.iter().find(|g| g.display_name == "lldap_strict_readonly"))
    {
        let _ = add_user_to_group_with_token(&token, &state.bind_username, pm_grp.id).await;
    }

    save_lldap_state(data_dir, &state)?;
    Ok(state)
}

pub async fn list_directory(data_dir: &Path) -> Result<(Vec<LldapUser>, Vec<LldapGroup>), String> {
    let st = load_lldap_state(data_dir)
        .ok_or_else(|| "LLDAP directory is not initialized yet".to_string())?;
    let token = login_jwt(&st).await?;
    let (users, groups) = list_users_and_groups_with_token(&token).await?;
    // Hide the internal bind service account from normal user lists
    let visible_users = users
        .into_iter()
        .filter(|u| u.id != st.bind_username)
        .collect();
    Ok((visible_users, groups))
}

pub async fn create_user(
    data_dir: &Path,
    username: &str,
    display_name: &str,
    email: &str,
    password: &str,
    group_names: Vec<String>,
) -> Result<(), String> {
    let uid = username.trim().to_ascii_lowercase();
    if uid.is_empty()
        || uid.len() > 48
        || !uid
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("username must be 1..=48 lowercase letters, digits, '.', '-', or '_'".into());
    }
    if password.len() < 8 {
        return Err("password must be at least 8 characters".into());
    }
    let em = email.trim();
    if !em.contains('@') {
        return Err("a valid email address is required by LLDAP".into());
    }
    let st = load_lldap_state(data_dir)
        .ok_or_else(|| "enable LLDAP directory first".to_string())?;
    let token = login_jwt(&st).await?;

    let _ = graphql(
        &token,
        "mutation($user: CreateUserInput!) { createUser(user: $user) { id } }",
        serde_json::json!({
            "user": {
                "id": uid,
                "email": em,
                "displayName": if display_name.trim().is_empty() { uid.as_str() } else { display_name.trim() },
            }
        }),
    )
    .await?;

    run_set_password(&token, &uid, password).await?;

    let (_, mut groups) = list_users_and_groups_with_token(&token).await?;
    for gname in group_names {
        let clean = gname.trim();
        if clean.is_empty() {
            continue;
        }
        let gid = if let Some(existing) = groups.iter().find(|g| g.display_name == clean) {
            existing.id
        } else {
            let created = create_group_with_token(&token, clean).await?;
            let id = created.id;
            groups.push(created);
            id
        };
        let _ = add_user_to_group_with_token(&token, &uid, gid).await;
    }
    Ok(())
}

pub async fn update_user(
    data_dir: &Path,
    username: &str,
    display_name: Option<String>,
    email: Option<String>,
    group_names: Option<Vec<String>>,
    new_password: Option<String>,
) -> Result<(), String> {
    let uid = username.trim().to_ascii_lowercase();
    let st = load_lldap_state(data_dir)
        .ok_or_else(|| "enable LLDAP directory first".to_string())?;
    let token = login_jwt(&st).await?;
    let (users, mut groups) = list_users_and_groups_with_token(&token).await?;
    let current = users
        .iter()
        .find(|u| u.id == uid)
        .ok_or_else(|| format!("user '{uid}' not found in LLDAP"))?;

    if let Some(ref desired_groups) = group_names {
        let current_admins = users
            .iter()
            .filter(|u| u.groups.iter().any(|g| g == "nexus-admins"))
            .count();
        let was_admin = current.groups.iter().any(|g| g == "nexus-admins");
        let stays_admin = desired_groups.iter().any(|g| g.trim() == "nexus-admins");
        if was_admin && !stays_admin && current_admins <= 1 {
            return Err("cannot remove nexus-admins from the last administrator".into());
        }
    }

    let mut input = serde_json::Map::new();
    input.insert("id".into(), serde_json::Value::String(uid.clone()));
    if let Some(dn) = display_name
        && !dn.trim().is_empty()
    {
        input.insert("displayName".into(), serde_json::Value::String(dn.trim().into()));
    }
    if let Some(em) = email
        && !em.trim().is_empty()
    {
        input.insert("email".into(), serde_json::Value::String(em.trim().into()));
    }
    if input.len() > 1 {
        let _ = graphql(
            &token,
            "mutation($user: UpdateUserInput!) { updateUser(user: $user) { ok } }",
            serde_json::json!({ "user": input }),
        )
        .await?;
    }

    if let Some(pw) = new_password
        && !pw.is_empty()
    {
        if pw.len() < 8 {
            return Err("new password must be at least 8 characters".into());
        }
        run_set_password(&token, &uid, &pw).await?;
        if uid == st.admin_username {
            let mut next = st.clone();
            next.admin_password = pw;
            save_lldap_state(data_dir, &next)?;
        }
    }

    if let Some(desired) = group_names {
        let desired_clean: Vec<String> = desired
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for gname in &desired_clean {
            if !current.groups.iter().any(|g| g == gname) {
                let gid = if let Some(ex) = groups.iter().find(|g| &g.display_name == gname) {
                    ex.id
                } else {
                    let created = create_group_with_token(&token, gname).await?;
                    let id = created.id;
                    groups.push(created);
                    id
                };
                let _ = add_user_to_group_with_token(&token, &uid, gid).await;
            }
        }
        for existing_g in &current.groups {
            if existing_g.starts_with("lldap_") {
                continue;
            }
            if !desired_clean.iter().any(|g| g == existing_g)
                && let Some(gobj) = groups.iter().find(|g| &g.display_name == existing_g)
            {
                let _ = remove_user_from_group_with_token(&token, &uid, gobj.id).await;
            }
        }
    }
    Ok(())
}

pub async fn delete_user(data_dir: &Path, username: &str) -> Result<(), String> {
    let uid = username.trim().to_ascii_lowercase();
    let st = load_lldap_state(data_dir)
        .ok_or_else(|| "enable LLDAP directory first".to_string())?;
    if uid == st.admin_username || uid == st.bind_username {
        return Err(format!("cannot delete protected account '{uid}'"));
    }
    let token = login_jwt(&st).await?;
    let (users, _) = list_users_and_groups_with_token(&token).await?;
    let current_admins = users
        .iter()
        .filter(|u| u.groups.iter().any(|g| g == "nexus-admins"))
        .count();
    let is_admin = users
        .iter()
        .find(|u| u.id == uid)
        .is_some_and(|u| u.groups.iter().any(|g| g == "nexus-admins"));
    if is_admin && current_admins <= 1 {
        return Err("cannot delete the last nexus-admins administrator".into());
    }
    let _ = graphql(
        &token,
        "mutation($userId: String!) { deleteUser(userId: $userId) { ok } }",
        serde_json::json!({ "userId": uid }),
    )
    .await?;
    Ok(())
}

pub async fn create_group(data_dir: &Path, name: &str) -> Result<LldapGroup, String> {
    let clean = name.trim();
    if clean.is_empty()
        || clean.len() > 48
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("group name must be 1..=48 letters, digits, '-' or '_'".into());
    }
    let st = load_lldap_state(data_dir)
        .ok_or_else(|| "enable LLDAP directory first".to_string())?;
    let token = login_jwt(&st).await?;
    create_group_with_token(&token, clean).await
}

pub async fn delete_group(data_dir: &Path, group_id: i64) -> Result<(), String> {
    let st = load_lldap_state(data_dir)
        .ok_or_else(|| "enable LLDAP directory first".to_string())?;
    let token = login_jwt(&st).await?;
    let (_, groups) = list_users_and_groups_with_token(&token).await?;
    if let Some(g) = groups.iter().find(|g| g.id == group_id)
        && (g.display_name.starts_with("lldap_")
            || matches!(
                g.display_name.as_str(),
                "nexus-admins" | "nexus-operators" | "nexus-viewers"
            ))
    {
        return Err(format!("cannot delete built-in group '{}'", g.display_name));
    }
    let _ = graphql(
        &token,
        "mutation($groupId: Int!) { deleteGroup(groupId: $groupId) { ok } }",
        serde_json::json!({ "groupId": group_id }),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::domain_to_base_dn;

    #[test]
    fn converts_domain_to_ldap_base_dn() {
        assert_eq!(domain_to_base_dn("nexus.example.com"), "dc=nexus,dc=example,dc=com");
        assert_eq!(domain_to_base_dn("klyro.local"), "dc=klyro,dc=local");
        assert_eq!(domain_to_base_dn(""), "dc=nexus,dc=local");
    }
}
