mod host;
pub mod qr;

use self::host::{
    allocate_peer_ip, apply_wg_nft_tables, compute_split_allowed_ips, derive_wg_pubkey,
    generate_wg_keypair, generate_wg_psk, missing_cidrs_for_peer, read_wg_dump,
    remove_wg_nft_tables, render_client_config, render_server_wg_conf,
};
use crate::system::host::{binary_exists, resolve_binary};
use crate::system::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireGuardPeer {
    pub id: String,
    pub name: String,
    pub public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preshared_key: Option<String>,
    pub assigned_ip: String,
    pub tunnel_mode: String, // "split" | "full"
    #[serde(default)]
    pub allowed_ips: Vec<String>,
    pub enabled: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireGuardConfig {
    pub enabled: bool,
    pub interface: String,
    pub listen_port: u16,
    pub server_ip: String,
    pub subnet_cidr: String,
    pub endpoint: String,
    pub dns_server: String,
    #[serde(default)]
    pub server_public_key: String,
    #[serde(default)]
    pub peers: Vec<WireGuardPeer>,
}

impl Default for WireGuardConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interface: "wg0".into(),
            listen_port: 51820,
            server_ip: "10.89.0.1".into(),
            subnet_cidr: "10.89.0.0/24".into(),
            endpoint: String::new(),
            dns_server: "10.88.0.1".into(),
            server_public_key: String::new(),
            peers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LivePeerStats {
    pub latest_handshake_sec: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub remote_endpoint: String,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WireGuardPeerView {
    pub id: String,
    pub name: String,
    pub public_key: String,
    pub assigned_ip: String,
    pub tunnel_mode: String,
    pub allowed_ips: Vec<String>,
    pub missing_cidrs: Vec<String>,
    pub enabled: bool,
    pub created_at_ms: u64,
    pub latest_handshake_sec: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub remote_endpoint: String,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WireGuardSnapshot {
    pub wg_installed: bool,
    pub qrencode_installed: bool,
    pub interface_up: bool,
    pub last_error: Option<String>,
    pub config: WireGuardConfigView,
    pub split_allowed_ips: Vec<String>,
    pub peers: Vec<WireGuardPeerView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WireGuardConfigView {
    pub enabled: bool,
    pub interface: String,
    pub listen_port: u16,
    pub server_ip: String,
    pub subnet_cidr: String,
    pub endpoint: String,
    pub dns_server: String,
    pub server_public_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedPeerBundle {
    pub peer: WireGuardPeerView,
    pub client_config: String,
    pub qr_rows: Vec<String>,
}

#[derive(Clone)]
pub struct WireGuardManager {
    state_path: PathBuf,
    key_path: PathBuf,
    config: Arc<RwLock<WireGuardConfig>>,
    last_error: Arc<RwLock<Option<String>>>,
}

impl WireGuardManager {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("wireguard");
        let state_path = dir.join("config.json");
        let key_path = dir.join("server.key");
        let loaded = fs::read_to_string(&state_path)
            .ok()
            .and_then(|s| serde_json::from_str::<WireGuardConfig>(&s).ok())
            .unwrap_or_default();
        Self {
            state_path,
            key_path,
            config: Arc::new(RwLock::new(loaded)),
            last_error: Arc::new(RwLock::new(None)),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.read().expect("wg read").enabled
    }

    fn persist(&self, cfg: &WireGuardConfig) -> Result<(), String> {
        if let Some(parent) = self.state_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create wireguard dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
        let tmp = self.state_path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write wireguard config: {e}"))?;
        fs::rename(&tmp, &self.state_path).map_err(|e| format!("rename wireguard config: {e}"))?;
        Ok(())
    }

    pub async fn snapshot(
        &self,
        default_domain: Option<&str>,
        sdn_cidrs: &[String],
    ) -> WireGuardSnapshot {
        let mut cfg = self.config.read().expect("wg read").clone();
        if cfg.endpoint.is_empty()
            && let Some(dom) = default_domain
            && !dom.trim().is_empty()
        {
            cfg.endpoint = dom.trim().to_string();
        }
        let split_allowed_ips = compute_split_allowed_ips(&cfg.subnet_cidr, sdn_cidrs);
        let wg_installed = binary_exists("wg");
        let qrencode_installed = binary_exists("qrencode");
        let interface_up = Path::new(&format!("/sys/class/net/{}", cfg.interface)).exists();
        let live = if wg_installed && interface_up {
            read_wg_dump(&cfg.interface).await
        } else {
            BTreeMap::new()
        };
        let peers = cfg
            .peers
            .iter()
            .map(|p| {
                let st = live.get(&p.public_key).cloned().unwrap_or_default();
                let missing_cidrs = missing_cidrs_for_peer(p, &split_allowed_ips);
                WireGuardPeerView {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    public_key: p.public_key.clone(),
                    assigned_ip: p.assigned_ip.clone(),
                    tunnel_mode: p.tunnel_mode.clone(),
                    allowed_ips: if p.allowed_ips.is_empty() {
                        if p.tunnel_mode == "full" {
                            vec!["0.0.0.0/0".into(), "::/0".into()]
                        } else {
                            vec!["10.88.0.0/24".into(), "10.89.0.0/24".into()]
                        }
                    } else {
                        p.allowed_ips.clone()
                    },
                    missing_cidrs,
                    enabled: p.enabled,
                    created_at_ms: p.created_at_ms,
                    latest_handshake_sec: st.latest_handshake_sec,
                    rx_bytes: st.rx_bytes,
                    tx_bytes: st.tx_bytes,
                    remote_endpoint: st.remote_endpoint,
                    online: st.online,
                }
            })
            .collect();
        let last_error = self.last_error.read().expect("wg err").clone();
        WireGuardSnapshot {
            wg_installed,
            qrencode_installed,
            interface_up,
            last_error,
            config: WireGuardConfigView {
                enabled: cfg.enabled,
                interface: cfg.interface,
                listen_port: cfg.listen_port,
                server_ip: cfg.server_ip,
                subnet_cidr: cfg.subnet_cidr,
                endpoint: cfg.endpoint,
                dns_server: cfg.dns_server,
                server_public_key: cfg.server_public_key,
            },
            split_allowed_ips,
            peers,
        }
    }

    pub async fn update_config(
        &self,
        enabled: bool,
        endpoint: String,
        listen_port: u16,
        dns_server: String,
    ) -> Result<WireGuardConfig, String> {
        if listen_port == 0 {
            return Err("listen_port must be 1..=65535".into());
        }
        let dns = if dns_server.trim().is_empty() {
            "10.88.0.1".to_string()
        } else {
            let ip: Ipv4Addr = dns_server
                .trim()
                .parse()
                .map_err(|_| format!("invalid DNS IPv4 '{}'", dns_server))?;
            ip.to_string()
        };

        let mut cfg = self.config.read().expect("wg read").clone();
        cfg.enabled = enabled;
        cfg.endpoint = endpoint.trim().to_string();
        cfg.listen_port = listen_port;
        cfg.dns_server = dns;

        if enabled && cfg.server_public_key.is_empty() {
            let (_, pub_key) = self.ensure_server_keypair().await?;
            cfg.server_public_key = pub_key;
        }

        self.persist(&cfg)?;
        *self.config.write().expect("wg write") = cfg.clone();

        if let Err(e) = self.apply_live().await {
            *self.last_error.write().expect("wg err") = Some(e.clone());
            return Err(e);
        }
        *self.last_error.write().expect("wg err") = None;
        Ok(cfg)
    }

    pub async fn create_peer(
        &self,
        name: String,
        tunnel_mode: String,
        fallback_endpoint: Option<&str>,
        sdn_cidrs: &[String],
    ) -> Result<CreatedPeerBundle, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() || clean_name.len() > 48 {
            return Err("device name must be 1..=48 characters".into());
        }
        let mode = match tunnel_mode.trim().to_ascii_lowercase().as_str() {
            "full" => "full".to_string(),
            _ => "split".to_string(),
        };

        let mut cfg = self.config.read().expect("wg read").clone();
        if cfg.server_public_key.is_empty() {
            let (_, pub_key) = self.ensure_server_keypair().await?;
            cfg.server_public_key = pub_key;
        }
        if cfg.endpoint.is_empty()
            && let Some(dom) = fallback_endpoint
            && !dom.trim().is_empty()
        {
            cfg.endpoint = dom.trim().to_string();
        }
        if cfg.endpoint.is_empty() {
            return Err("set a public WireGuard endpoint hostname or IP before creating peers".into());
        }

        let (peer_priv, peer_pub) = generate_wg_keypair().await?;
        let psk = generate_wg_psk().await.ok();
        let assigned_ip = allocate_peer_ip(&cfg.peers)?;
        let allowed_ips = if mode == "full" {
            vec!["0.0.0.0/0".into(), "::/0".into()]
        } else {
            compute_split_allowed_ips(&cfg.subnet_cidr, sdn_cidrs)
        };

        let peer = WireGuardPeer {
            id: format!("wg-{}", now_unix_ms()),
            name: clean_name.to_string(),
            public_key: peer_pub.clone(),
            preshared_key: psk.clone(),
            assigned_ip: assigned_ip.clone(),
            tunnel_mode: mode.clone(),
            allowed_ips: allowed_ips.clone(),
            enabled: true,
            created_at_ms: now_unix_ms(),
        };
        cfg.peers.push(peer.clone());
        cfg.enabled = true;
        self.persist(&cfg)?;
        *self.config.write().expect("wg write") = cfg.clone();

        if let Err(e) = self.apply_live().await {
            *self.last_error.write().expect("wg err") = Some(e.clone());
            warn!(error = %e, "wireguard apply failed after peer create");
        } else {
            *self.last_error.write().expect("wg err") = None;
        }

        let client_config = render_client_config(&cfg, &peer, &peer_priv, &allowed_ips);
        let qr_rows = qr::encode_qr_matrix(&client_config)?;

        Ok(CreatedPeerBundle {
            peer: WireGuardPeerView {
                id: peer.id,
                name: peer.name,
                public_key: peer.public_key,
                assigned_ip: peer.assigned_ip,
                tunnel_mode: peer.tunnel_mode,
                allowed_ips: peer.allowed_ips,
                missing_cidrs: Vec::new(),
                enabled: peer.enabled,
                created_at_ms: peer.created_at_ms,
                latest_handshake_sec: 0,
                rx_bytes: 0,
                tx_bytes: 0,
                remote_endpoint: String::new(),
                online: false,
            },
            client_config,
            qr_rows,
        })
    }

    pub async fn toggle_peer(&self, peer_id: &str) -> Result<bool, String> {
        let mut cfg = self.config.read().expect("wg read").clone();
        let Some(p) = cfg.peers.iter_mut().find(|p| p.id == peer_id) else {
            return Err(format!("WireGuard peer '{peer_id}' not found"));
        };
        p.enabled = !p.enabled;
        let new_state = p.enabled;
        self.persist(&cfg)?;
        *self.config.write().expect("wg write") = cfg;
        self.apply_live().await?;
        Ok(new_state)
    }

    pub async fn delete_peer(&self, peer_id: &str) -> Result<(), String> {
        let mut cfg = self.config.read().expect("wg read").clone();
        let before = cfg.peers.len();
        cfg.peers.retain(|p| p.id != peer_id);
        if cfg.peers.len() == before {
            return Err(format!("WireGuard peer '{peer_id}' not found"));
        }
        self.persist(&cfg)?;
        *self.config.write().expect("wg write") = cfg;
        let _ = self.apply_live().await;
        Ok(())
    }

    async fn ensure_server_keypair(&self) -> Result<(String, String), String> {
        if let Ok(existing) = fs::read_to_string(&self.key_path) {
            let priv_k = existing.trim().to_string();
            if !priv_k.is_empty() {
                let pub_k = derive_wg_pubkey(&priv_k).await?;
                return Ok((priv_k, pub_k));
            }
        }
        let (priv_k, pub_k) = generate_wg_keypair().await?;
        if let Some(parent) = self.key_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&self.key_path, format!("{priv_k}\n")).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.key_path, fs::Permissions::from_mode(0o600));
        }
        Ok((priv_k, pub_k))
    }

    /// Reconciles the host Linux `wg0` interface, kernel IP forwarding, and isolated nftables NAT.
    pub async fn apply_live(&self) -> Result<(), String> {
        let cfg = self.config.read().expect("wg read").clone();
        let ip_bin = resolve_binary("ip").ok_or_else(|| "iproute2 (ip) not found".to_string())?;

        if !cfg.enabled {
            let _ = Command::new(&ip_bin)
                .args(["link", "del", "dev", &cfg.interface])
                .status()
                .await;
            let _ = remove_wg_nft_tables().await;
            return Ok(());
        }

        let wg_bin = resolve_binary("wg").ok_or_else(|| {
            "wireguard-tools (wg) is not installed — click 'Install WireGuard' first".to_string()
        })?;
        let (priv_key, pub_key) = self.ensure_server_keypair().await?;
        if cfg.server_public_key != pub_key {
            let mut updated = cfg.clone();
            updated.server_public_key = pub_key;
            let _ = self.persist(&updated);
            *self.config.write().expect("wg write") = updated;
        }

        if !Path::new(&format!("/sys/class/net/{}", cfg.interface)).exists() {
            let st = Command::new(&ip_bin)
                .args(["link", "add", "dev", &cfg.interface, "type", "wireguard"])
                .status()
                .await
                .map_err(|e| format!("failed to add {}: {e}", cfg.interface))?;
            if !st.success() {
                return Err(format!("ip link add {} failed ({st})", cfg.interface));
            }
        }

        let _ = Command::new(&ip_bin)
            .args([
                "addr",
                "replace",
                &format!("{}/24", cfg.server_ip),
                "dev",
                &cfg.interface,
            ])
            .status()
            .await;

        let conf_text = render_server_wg_conf(&cfg, &priv_key);
        let conf_path = self.state_path.with_extension("wg.conf");
        fs::write(&conf_path, &conf_text).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&conf_path, fs::Permissions::from_mode(0o600));
        }
        let st = Command::new(&wg_bin)
            .args(["setconf", &cfg.interface])
            .arg(&conf_path)
            .status()
            .await
            .map_err(|e| format!("wg setconf failed: {e}"))?;
        let _ = fs::remove_file(&conf_path);
        if !st.success() {
            return Err(format!("wg setconf exited with {st}"));
        }

        let _ = Command::new(&ip_bin)
            .args(["link", "set", "up", "dev", &cfg.interface])
            .status()
            .await;
        let _ = fs::write("/proc/sys/net/ipv4/ip_forward", "1\n");
        let _ = apply_wg_nft_tables(&cfg).await;

        info!(
            interface = %cfg.interface,
            port = cfg.listen_port,
            peers = cfg.peers.len(),
            "applied WireGuard VPN configuration"
        );
        Ok(())
    }
}
