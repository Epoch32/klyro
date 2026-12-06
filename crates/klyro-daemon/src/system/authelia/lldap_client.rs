//! Low-level LLDAP HTTP/GraphQL + `lldap_set_password` transport helpers.

use super::lldap::{LLDAP_HTTP_URL, LldapGroup, LldapStoredState, LldapUser};
use crate::system::host::resolve_binary;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Runs an HTTP JSON POST via `curl` passing the payload via stdin so credentials never appear in `ps`.
async fn curl_json_post(
    url: &str,
    bearer_token: Option<&str>,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut args = vec![
        "-fsS".to_string(),
        "--connect-timeout".into(),
        "5".into(),
        "--max-time".into(),
        "12".into(),
        "-X".into(),
        "POST".into(),
        "-H".into(),
        "Content-Type: application/json".into(),
    ];
    if let Some(tok) = bearer_token {
        args.push("-H".into());
        args.push(format!("Authorization: Bearer {tok}"));
    }
    args.extend(["--data-binary".into(), "@-".into(), url.to_string()]);

    let mut child = Command::new("curl")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "LLDAP API request failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid LLDAP JSON response: {e}"))
}

pub async fn login_jwt(st: &LldapStoredState) -> Result<String, String> {
    let body = serde_json::json!({
        "username": st.admin_username,
        "password": st.admin_password,
    });
    let resp = curl_json_post(&format!("{LLDAP_HTTP_URL}/auth/simple/login"), None, &body).await?;
    resp.get("token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "LLDAP login did not return a JWT token".into())
}

pub async fn graphql(
    token: &str,
    query: &str,
    variables: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let body = serde_json::json!({ "query": query, "variables": variables });
    let resp = curl_json_post(&format!("{LLDAP_HTTP_URL}/api/graphql"), Some(token), &body).await?;
    if let Some(errors) = resp.get("errors").and_then(|e| e.as_array())
        && !errors.is_empty()
    {
        let msg = errors[0]
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("GraphQL error");
        return Err(format!("LLDAP GraphQL error: {msg}"));
    }
    resp.get("data")
        .cloned()
        .ok_or_else(|| "LLDAP GraphQL response missing data".into())
}

pub async fn run_set_password(token: &str, username: &str, password: &str) -> Result<(), String> {
    let bin = resolve_binary("lldap_set_password")
        .ok_or_else(|| "lldap_set_password binary not found — reinstall LLDAP".to_string())?;
    let out = Command::new(bin)
        .args([
            "--base-url",
            LLDAP_HTTP_URL,
            "--token",
            token,
            "--username",
            username,
            "--password",
            password,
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

pub async fn list_users_and_groups_with_token(
    token: &str,
) -> Result<(Vec<LldapUser>, Vec<LldapGroup>), String> {
    let data = graphql(
        token,
        "query { users { id email displayName creationDate groups { id displayName } } groups { id displayName } }",
        serde_json::json!({}),
    )
    .await?;

    let users = data
        .get("users")
        .and_then(|u| u.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|u| {
                    let id = u.get("id")?.as_str()?.to_string();
                    let groups = u
                        .get("groups")
                        .and_then(|g| g.as_array())
                        .map(|ga| {
                            ga.iter()
                                .filter_map(|x| {
                                    x.get("displayName").and_then(|n| n.as_str()).map(str::to_string)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(LldapUser {
                        id,
                        email: u.get("email").and_then(|v| v.as_str()).unwrap_or("").into(),
                        display_name: u
                            .get("displayName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .into(),
                        groups,
                        creation_date: u
                            .get("creationDate")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let groups = data
        .get("groups")
        .and_then(|g| g.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|g| {
                    Some(LldapGroup {
                        id: g.get("id")?.as_i64()?,
                        display_name: g.get("displayName")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok((users, groups))
}

pub async fn create_group_with_token(token: &str, name: &str) -> Result<LldapGroup, String> {
    let data = graphql(
        token,
        "mutation($name: String!) { createGroup(name: $name) { id displayName } }",
        serde_json::json!({ "name": name }),
    )
    .await?;
    let g = data
        .get("createGroup")
        .ok_or_else(|| "createGroup returned empty".to_string())?;
    Ok(LldapGroup {
        id: g.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
        display_name: g
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or(name)
            .to_string(),
    })
}

pub async fn add_user_to_group_with_token(
    token: &str,
    user_id: &str,
    group_id: i64,
) -> Result<(), String> {
    let _ = graphql(
        token,
        "mutation($userId: String!, $groupId: Int!) { addUserToGroup(userId: $userId, groupId: $groupId) { ok } }",
        serde_json::json!({ "userId": user_id, "groupId": group_id }),
    )
    .await?;
    Ok(())
}

pub async fn remove_user_from_group_with_token(
    token: &str,
    user_id: &str,
    group_id: i64,
) -> Result<(), String> {
    let _ = graphql(
        token,
        "mutation($userId: String!, $groupId: Int!) { removeUserFromGroup(userId: $userId, groupId: $groupId) { ok } }",
        serde_json::json!({ "userId": user_id, "groupId": group_id }),
    )
    .await?;
    Ok(())
}
