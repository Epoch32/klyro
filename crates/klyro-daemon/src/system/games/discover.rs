//! Auto-discovery of OCI image environment variables, custom SteamCMD launchers,
//! and Satisfactory 1.0 local HTTPS Server API (ClaimServer / Admin Password).

use super::server_dir;
use crate::system::host::resolve_binary;
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredEnvVar {
    pub key: String,
    pub default_value: String,
    pub secret: bool,
}

fn is_boilerplate_env(key: &str) -> bool {
    matches!(
        key,
        "PATH"
            | "HOME"
            | "TERM"
            | "LANG"
            | "LANGUAGE"
            | "LC_ALL"
            | "DEBIAN_FRONTEND"
            | "HOSTNAME"
            | "SHLVL"
            | "PWD"
            | "USER"
            | "TZ"
            | "WINEDEBUG"
            | "WINEPREFIX"
            | "WINEARCH"
            | "DISPLAY"
            | "XDG_RUNTIME_DIR"
            | "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT"
            | "GOSU_VERSION"
    ) || key.starts_with("NVIDIA_")
        || key.starts_with("STEAMCMD_")
        || key.starts_with("DEBIAN_")
}

fn looks_secret(key: &str) -> bool {
    let u = key.to_ascii_uppercase();
    u.contains("PASS") || u.contains("SECRET") || u.contains("TOKEN") || u.contains("API_KEY")
}

pub fn parse_oci_env_list(entries: &[String]) -> Vec<DiscoveredEnvVar> {
    let mut out = Vec::new();
    for item in entries {
        let Some((k, v)) = item.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() || is_boilerplate_env(key) {
            continue;
        }
        out.push(DiscoveredEnvVar {
            key: key.to_string(),
            default_value: v.to_string(),
            secret: looks_secret(key),
        });
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

async fn ctr_content_get(ctr: &Path, digest: &str) -> Option<serde_json::Value> {
    let out = Command::new(ctr)
        .args(["-n", "klyro", "content", "get", digest])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

pub fn extract_linux_amd64_manifest_digest(index: &serde_json::Value) -> Option<String> {
    let arch = if std::env::consts::ARCH == "aarch64" {
        "arm64"
    } else {
        "amd64"
    };
    let manifests = index.get("manifests")?.as_array()?;
    let chosen = manifests
        .iter()
        .find(|m| {
            let p = m.get("platform");
            p.and_then(|x| x.get("os")).and_then(|v| v.as_str()) == Some("linux")
                && p.and_then(|x| x.get("architecture")).and_then(|v| v.as_str()) == Some(arch)
        })
        .or_else(|| manifests.first())?;
    chosen
        .get("digest")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

/// Inspects a pulled OCI image in containerd (`klyro` namespace) and returns all non-boilerplate
/// environment variables declared in `config.Env` along with their default values.
pub async fn inspect_oci_image_env(oci_image: &str) -> Vec<DiscoveredEnvVar> {
    let Some(ctr) = resolve_binary("ctr") else {
        return Vec::new();
    };
    let Ok(out) = Command::new(&ctr)
        .args(["-n", "klyro", "images", "ls"])
        .output()
        .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut root_digest = None;
    for line in stdout.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 3 && cols[0] == oci_image {
            root_digest = Some(cols[2].to_string());
            break;
        }
    }
    let Some(digest) = root_digest else {
        return Vec::new();
    };

    let Some(mut doc) = ctr_content_get(&ctr, &digest).await else {
        return Vec::new();
    };
    if let Some(sub_digest) = extract_linux_amd64_manifest_digest(&doc) {
        if let Some(sub) = ctr_content_get(&ctr, &sub_digest).await {
            doc = sub;
        }
    }
    let Some(cfg_digest) = doc
        .get("config")
        .and_then(|c| c.get("digest"))
        .and_then(|v| v.as_str())
    else {
        return Vec::new();
    };
    let Some(cfg_doc) = ctr_content_get(&ctr, cfg_digest).await else {
        return Vec::new();
    };
    let env_list: Vec<String> = cfg_doc
        .get("config")
        .and_then(|c| c.get("Env"))
        .and_then(|e| e.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    parse_oci_env_list(&env_list)
}

/// Scans a custom SteamCMD server's `data/` folder (depth <= 2) for likely startup scripts/binaries.
pub fn detect_custom_launchers(data_dir: &Path, id: &str) -> Vec<String> {
    let root = server_dir(data_dir, id).join("data");
    let mut found = Vec::new();
    scan_launchers(&root, &root, 0, &mut found);
    found.sort();
    found.truncate(20);
    found
}

fn scan_launchers(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if meta.is_dir() {
            if matches!(name.as_str(), "steamapps" | "package" | "steamcmd" | ".steam") {
                continue;
            }
            scan_launchers(root, &path, depth + 1, out);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let is_exec = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                (meta.permissions().mode() & 0o111) != 0
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        let looks_like_launcher = lower.ends_with(".sh")
            || lower == "srcds_run"
            || lower.contains("server")
            || lower.contains("dedicated")
            || lower.ends_with("-shipping");
        if (is_exec || lower.ends_with(".sh"))
            && looks_like_launcher
            && !lower.ends_with(".so")
            && !lower.ends_with(".dll")
            && !lower.ends_with(".pak")
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(format!("./{}", rel.to_string_lossy()));
        }
    }
}

/// Sends a JSON POST to Satisfactory 1.0's local HTTPS API (`https://127.0.0.1:<port>/api/v1`)
/// passing the body over stdin so passwords never appear in `ps`.
async fn satisfactory_api_post(
    port: u16,
    bearer_token: Option<&str>,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let url = format!("https://127.0.0.1:{port}/api/v1");
    let mut args = vec![
        "-kfsS".to_string(),
        "--connect-timeout".into(),
        "3".into(),
        "--max-time".into(),
        "8".into(),
        "-X".into(),
        "POST".into(),
        "-H".into(),
        "Content-Type: application/json".into(),
    ];
    if let Some(tok) = bearer_token {
        args.push("-H".into());
        args.push(format!("Authorization: Bearer {tok}"));
    }
    args.extend(["--data-binary".into(), "@-".into(), url]);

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
            "Satisfactory Server API error: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if out.stdout.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid Satisfactory API JSON: {e}"))
}

/// Checks whether a running Satisfactory 1.0 server is currently unclaimed (accepts `InitialAdmin` login).
pub async fn satisfactory_is_unclaimed(port: u16) -> Option<bool> {
    let body = serde_json::json!({
        "function": "PasswordlessLogin",
        "data": { "MinimumPrivilegeLevel": "InitialAdmin" }
    });
    match satisfactory_api_post(port, None, &body).await {
        Ok(resp) => Some(
            resp.get("data")
                .and_then(|d| d.get("authenticationToken"))
                .and_then(|v| v.as_str())
                .is_some(),
        ),
        Err(_) => None,
    }
}

/// Claims a fresh Satisfactory 1.0 server and sets its in-game Admin/Management Password
/// (and optional player Join Password) over `https://127.0.0.1:<port>/api/v1`.
pub async fn satisfactory_claim_server(
    port: u16,
    server_name: &str,
    admin_password: &str,
    client_password: Option<&str>,
) -> Result<String, String> {
    if admin_password.len() < 4 {
        return Err("Admin password must be at least 4 characters".into());
    }
    let login = serde_json::json!({
        "function": "PasswordlessLogin",
        "data": { "MinimumPrivilegeLevel": "InitialAdmin" }
    });
    let resp = satisfactory_api_post(port, None, &login).await.map_err(|_| {
        "Satisfactory server is either still booting or already claimed (use in-game Server Manager to change an existing password)".to_string()
    })?;
    let token = resp
        .get("data")
        .and_then(|d| d.get("authenticationToken"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Satisfactory did not grant an InitialAdmin token (server may already be claimed)".to_string())?;

    let claim = serde_json::json!({
        "function": "ClaimServer",
        "data": {
            "ServerName": server_name.trim(),
            "AdminPassword": admin_password,
        }
    });
    let _ = satisfactory_api_post(port, Some(token), &claim).await?;

    if let Some(cpw) = client_password
        && !cpw.is_empty()
    {
        // Re-login as Admin with the newly set password to set the optional player join password
        let admin_login = serde_json::json!({
            "function": "PasswordLogin",
            "data": {
                "MinimumPrivilegeLevel": "Administrator",
                "Password": admin_password,
            }
        });
        if let Ok(al) = satisfactory_api_post(port, None, &admin_login).await
            && let Some(atok) = al
                .get("data")
                .and_then(|d| d.get("authenticationToken"))
                .and_then(|v| v.as_str())
        {
            let set_client = serde_json::json!({
                "function": "SetClientPassword",
                "data": { "Password": cpw }
            });
            let _ = satisfactory_api_post(port, Some(atok), &set_client).await;
        }
    }

    Ok(format!(
        "Claimed Satisfactory server '{}' and set in-game Admin Password",
        server_name.trim()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::games::presets::parse_steamcmd_info_json;

    #[test]
    fn filters_oci_env_and_extracts_rich_steam_metadata() {
        let envs = vec![
            "PATH=/usr/bin".into(),
            "MAXPLAYERS=4".into(),
            "ADMIN_PASSWORD=secret".into(),
            "DEBIAN_FRONTEND=noninteractive".into(),
            "AUTOSAVENUM=5".into(),
        ];
        let parsed = parse_oci_env_list(&envs);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].key, "ADMIN_PASSWORD");
        assert!(parsed[0].secret);
        assert_eq!(parsed[1].key, "AUTOSAVENUM");
        assert!(!parsed[1].secret);

        let steam_json = br#"{"data":{"380870":{"common":{"name":"Project Zomboid Dedicated Server","type":"Tool","parent":"108600","oslist":"windows,linux"},"depots":{"branches":{"unstable":{},"public":{},"b41":{}}},"config":{"launch":{"0":{"executable":"start-server.sh","arguments":"-servername klyro","config":{"oslist":"linux"}}}}}}}"#;
        let info = parse_steamcmd_info_json(380870, steam_json).unwrap();
        assert!(!info.windows_only);
        assert_eq!(info.branches[0], "public");
        assert_eq!(info.branches.len(), 3);
        assert_eq!(info.suggested_launch, "./start-server.sh -servername klyro");
    }
}
