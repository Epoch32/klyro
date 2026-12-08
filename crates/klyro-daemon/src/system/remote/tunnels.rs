use klyro_vault::{SealedSecret, Vault};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CloudflaredConfig {
    enabled: bool,
    token_sealed: Option<SealedSecret>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudflaredStatus {
    pub installed: bool,
    pub enabled: bool,
    pub token_configured: bool,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TailscaleStatus {
    pub installed: bool,
    pub backend_state: String,
    pub connected: bool,
    pub hostname: String,
    pub tailscale_ips: Vec<String>,
    pub exit_node_advertised: bool,
    pub login_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloudflaredUpdateRequest {
    pub enabled: bool,
    #[serde(default)]
    pub token: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TailscaleUpRequest {
    #[serde(default)]
    pub auth_key: String,
    #[serde(default)]
    pub login_server: String,
    #[serde(default)]
    pub advertise_routes: String,
    #[serde(default)]
    pub advertise_exit_node: bool,
    #[serde(default)]
    pub accept_routes: bool,
}

const CF_UNIT: &str = "klyro-cloudflared.service";
const CF_TOKEN_AAD: &str = "remote/cloudflared/token";

fn cf_cfg_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cloudflared.json")
}

fn load_cf_cfg(data_dir: &Path) -> CloudflaredConfig {
    std::fs::read_to_string(cf_cfg_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn bin_present(paths: &[&str]) -> bool {
    paths.iter().any(|p| Path::new(p).exists())
}

pub async fn inspect_cloudflared_status(data_dir: &Path) -> CloudflaredStatus {
    let installed = bin_present(&["/usr/bin/cloudflared", "/usr/local/bin/cloudflared"]);
    let cfg = load_cf_cfg(data_dir);
    let running = if installed {
        Command::new("systemctl")
            .args(["is-active", "--quiet", CF_UNIT])
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false)
    } else {
        false
    };
    CloudflaredStatus {
        installed,
        enabled: cfg.enabled,
        token_configured: cfg.token_sealed.is_some(),
        running,
    }
}

pub async fn update_cloudflared(
    data_dir: &Path,
    vault: &Vault,
    req: CloudflaredUpdateRequest,
) -> Result<CloudflaredStatus, String> {
    let mut cfg = load_cf_cfg(data_dir);
    cfg.enabled = req.enabled;
    if !req.token.trim().is_empty() {
        cfg.token_sealed = Some(
            vault
                .seal(CF_TOKEN_AAD, req.token.trim().as_bytes())
                .map_err(|e| format!("Vault seal failed: {e}"))?,
        );
    }
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(cf_cfg_path(data_dir), json).map_err(|e| e.to_string())?;

    if !bin_present(&["/usr/bin/cloudflared", "/usr/local/bin/cloudflared"]) {
        return Ok(inspect_cloudflared_status(data_dir).await);
    }

    if !cfg.enabled {
        let _ = Command::new("systemctl").args(["disable", "--now", CF_UNIT]).output().await;
        return Ok(inspect_cloudflared_status(data_dir).await);
    }

    let Some(ref sealed) = cfg.token_sealed else {
        return Err("Cloudflare Tunnel token is required".into());
    };
    let token_bytes = vault
        .unseal(CF_TOKEN_AAD, sealed)
        .map_err(|e| format!("Vault unseal failed: {e}"))?;
    let token = String::from_utf8(token_bytes).map_err(|e| e.to_string())?;

    let token_dir = Path::new("/etc/klyro");
    let _ = std::fs::create_dir_all(token_dir);
    let token_file = token_dir.join("cloudflared.token");
    std::fs::write(&token_file, token.trim())
        .map_err(|e| format!("failed to write {}: {e}", token_file.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600));
    }

    let unit_body = format!(
        "[Unit]\nDescription=Klyro Managed Cloudflare Tunnel\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart=/usr/bin/cloudflared tunnel --no-autoupdate run --token-file {}\nRestart=always\nRestartSec=5\n\n[Install]\nWantedBy=multi-user.target\n",
        token_file.display()
    );
    std::fs::write(format!("/etc/systemd/system/{CF_UNIT}"), unit_body)
        .map_err(|e| format!("failed to write systemd unit: {e}"))?;
    let _ = Command::new("systemctl").arg("daemon-reload").output().await;
    let out = Command::new("systemctl")
        .args(["enable", "--now", CF_UNIT])
        .output()
        .await
        .map_err(|e| format!("systemctl failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(inspect_cloudflared_status(data_dir).await)
}

pub fn parse_tailscale_status_json(raw: &str) -> TailscaleStatus {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) else {
        return TailscaleStatus {
            installed: true,
            backend_state: "Unknown".into(),
            connected: false,
            hostname: String::new(),
            tailscale_ips: Vec::new(),
            exit_node_advertised: false,
            login_url: String::new(),
        };
    };
    let backend_state = json
        .get("BackendState")
        .and_then(|v| v.as_str())
        .unwrap_or("Stopped")
        .to_string();
    let ips: Vec<String> = json
        .get("TailscaleIPs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let hostname = json
        .pointer("/Self/DNSName")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('.').to_string())
        .unwrap_or_default();
    let exit_node = json
        .pointer("/Self/ExitNodeOption")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let login_url = json
        .get("AuthURL")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    TailscaleStatus {
        installed: true,
        connected: backend_state == "Running",
        backend_state,
        hostname,
        tailscale_ips: ips,
        exit_node_advertised: exit_node,
        login_url,
    }
}

pub async fn inspect_tailscale_status() -> TailscaleStatus {
    if !bin_present(&["/usr/bin/tailscale", "/usr/local/bin/tailscale"]) {
        return TailscaleStatus {
            installed: false,
            backend_state: "NotInstalled".into(),
            connected: false,
            hostname: String::new(),
            tailscale_ips: Vec::new(),
            exit_node_advertised: false,
            login_url: String::new(),
        };
    }
    let Ok(out) = Command::new("tailscale").args(["status", "--json"]).output().await else {
        return TailscaleStatus {
            installed: true,
            backend_state: "Unavailable".into(),
            connected: false,
            hostname: String::new(),
            tailscale_ips: Vec::new(),
            exit_node_advertised: false,
            login_url: String::new(),
        };
    };
    parse_tailscale_status_json(&String::from_utf8_lossy(&out.stdout))
}

pub async fn run_tailscale_up(req: TailscaleUpRequest) -> Result<TailscaleStatus, String> {
    let mut args = vec!["up".to_string()];
    if !req.auth_key.trim().is_empty() {
        args.push(format!("--authkey={}", req.auth_key.trim()));
    }
    if !req.login_server.trim().is_empty() {
        let srv = req.login_server.trim();
        if !srv.starts_with("https://") && !srv.starts_with("http://") {
            return Err("login_server must start with https:// or http://".into());
        }
        args.push(format!("--login-server={srv}"));
    }
    if !req.advertise_routes.trim().is_empty() {
        args.push(format!("--advertise-routes={}", req.advertise_routes.trim()));
    }
    if req.advertise_exit_node {
        args.push("--advertise-exit-node".into());
    }
    if req.accept_routes {
        args.push("--accept-routes".into());
    }
    let out = Command::new("tailscale")
        .args(&args)
        .output()
        .await
        .map_err(|e| format!("tailscale up failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "tailscale up failed".into()
        } else {
            err
        });
    }
    Ok(inspect_tailscale_status().await)
}

pub async fn run_tailscale_down() -> Result<TailscaleStatus, String> {
    let out = Command::new("tailscale")
        .arg("down")
        .output()
        .await
        .map_err(|e| format!("tailscale down failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(inspect_tailscale_status().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tailscale_status_json() {
        let raw = r#"{"BackendState":"Running","TailscaleIPs":["100.64.1.9"],"Self":{"DNSName":"klyro.tail123.ts.net.","ExitNodeOption":true}}"#;
        let st = parse_tailscale_status_json(raw);
        assert!(st.connected);
        assert_eq!(st.hostname, "klyro.tail123.ts.net");
        assert_eq!(st.tailscale_ips, vec!["100.64.1.9".to_string()]);
        assert!(st.exit_node_advertised);
    }
}
