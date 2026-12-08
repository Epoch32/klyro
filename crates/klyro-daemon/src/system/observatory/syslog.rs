use crate::system::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyslogConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_bind")]
    pub bind_addr: String,
    #[serde(default = "default_port")]
    pub udp_port: u16,
    #[serde(default = "default_max")]
    pub max_entries: usize,
}

fn default_bind() -> String {
    "0.0.0.0".to_string()
}
fn default_port() -> u16 {
    5514
}
fn default_max() -> usize {
    2000
}

impl Default for SyslogConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: default_bind(),
            udp_port: default_port(),
            max_entries: default_max(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SyslogEntry {
    pub ts_ms: u64,
    pub source_ip: String,
    pub facility: u8,
    pub severity: u8,
    pub severity_label: String,
    pub hostname: String,
    pub app: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyslogStatus {
    pub config: SyslogConfig,
    pub listening: bool,
    pub listen_error: Option<String>,
    pub buffered_count: usize,
    pub hosts: Vec<String>,
}

struct SyslogState {
    config: SyslogConfig,
    listening: bool,
    listen_error: Option<String>,
    entries: VecDeque<SyslogEntry>,
    stop_tx: Option<watch::Sender<bool>>,
}

#[derive(Clone)]
pub struct SyslogReceiverManager {
    data_dir: PathBuf,
    state: Arc<Mutex<SyslogState>>,
}

impl SyslogReceiverManager {
    pub fn new(data_dir: &Path) -> Self {
        let cfg = std::fs::read_to_string(data_dir.join("syslog_config.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<SyslogConfig>(&s).ok())
            .unwrap_or_default();
        Self {
            data_dir: data_dir.to_path_buf(),
            state: Arc::new(Mutex::new(SyslogState {
                config: cfg,
                listening: false,
                listen_error: None,
                entries: VecDeque::new(),
                stop_tx: None,
            })),
        }
    }

    pub fn start_if_enabled(&self) {
        let cfg = self.state.lock().unwrap_or_else(|e| e.into_inner()).config.clone();
        if cfg.enabled {
            self.restart_listener(cfg);
        }
    }

    pub fn update_config(&self, mut cfg: SyslogConfig) -> Result<SyslogStatus, String> {
        if cfg.udp_port == 0 {
            return Err("udp_port must be 1-65535".into());
        }
        cfg.max_entries = cfg.max_entries.clamp(100, 10_000);
        if cfg.bind_addr.trim().is_empty() {
            cfg.bind_addr = default_bind();
        }
        let _: std::net::IpAddr = cfg
            .bind_addr
            .parse()
            .map_err(|_| format!("invalid bind IP '{}'", cfg.bind_addr))?;

        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
        std::fs::write(self.data_dir.join("syslog_config.json"), json).map_err(|e| e.to_string())?;

        self.restart_listener(cfg);
        Ok(self.status())
    }

    fn restart_listener(&self, cfg: SyslogConfig) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = st.stop_tx.take() {
            let _ = tx.send(true);
        }
        st.config = cfg.clone();
        st.listening = false;
        st.listen_error = None;
        if !cfg.enabled {
            return;
        }

        let (stop_tx, mut stop_rx) = watch::channel(false);
        st.stop_tx = Some(stop_tx);
        drop(st);

        let mgr = self.clone();
        let addr_str = format!("{}:{}", cfg.bind_addr, cfg.udp_port);
        tokio::spawn(async move {
            let sock = match UdpSocket::bind(&addr_str).await {
                Ok(s) => {
                    info!("LAN Syslog UDP receiver listening on {addr_str}");
                    let mut st = mgr.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.listening = true;
                    st.listen_error = None;
                    s
                }
                Err(e) => {
                    warn!("LAN Syslog failed to bind {addr_str}: {e}");
                    let mut st = mgr.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.listening = false;
                    st.listen_error = Some(format!("Failed to bind UDP {addr_str}: {e}"));
                    return;
                }
            };

            let mut buf = [0u8; 4096];
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                    }
                    res = sock.recv_from(&mut buf) => {
                        match res {
                            Ok((n, peer)) => {
                                let raw = String::from_utf8_lossy(&buf[..n]);
                                let entry = parse_syslog_packet(&raw, peer);
                                mgr.push_entry(entry);
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            let mut st = mgr.state.lock().unwrap_or_else(|e| e.into_inner());
            st.listening = false;
        });
    }

    pub fn push_entry(&self, entry: SyslogEntry) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cap = st.config.max_entries.max(100);
        while st.entries.len() >= cap {
            st.entries.pop_front();
        }
        st.entries.push_back(entry);
    }

    pub fn clear(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.entries.clear();
    }

    pub fn status(&self) -> SyslogStatus {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut hosts: Vec<String> = st
            .entries
            .iter()
            .map(|e| {
                if !e.hostname.is_empty() {
                    e.hostname.clone()
                } else {
                    e.source_ip.clone()
                }
            })
            .collect();
        hosts.sort();
        hosts.dedup();
        SyslogStatus {
            config: st.config.clone(),
            listening: st.listening,
            listen_error: st.listen_error.clone(),
            buffered_count: st.entries.len(),
            hosts,
        }
    }

    pub fn query(
        &self,
        search: Option<&str>,
        max_severity: Option<u8>,
        host: Option<&str>,
        limit: usize,
    ) -> Vec<SyslogEntry> {
        let needle = search
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let host_f = host.map(str::trim).filter(|s| !s.is_empty());
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.entries
            .iter()
            .rev()
            .filter(|e| {
                if let Some(sev) = max_severity
                    && e.severity > sev
                {
                    return false;
                }
                if let Some(h) = host_f
                    && e.hostname != h
                    && e.source_ip != h
                {
                    return false;
                }
                if let Some(ref q) = needle {
                    return e.message.to_ascii_lowercase().contains(q)
                        || e.app.to_ascii_lowercase().contains(q)
                        || e.hostname.to_ascii_lowercase().contains(q);
                }
                true
            })
            .take(limit.clamp(1, 500))
            .cloned()
            .collect()
    }
}

pub fn severity_name(sev: u8) -> &'static str {
    match sev {
        0 => "emerg",
        1 => "alert",
        2 => "crit",
        3 => "err",
        4 => "warn",
        5 => "notice",
        6 => "info",
        _ => "debug",
    }
}

/// Parses RFC 3164 and RFC 5424 UDP syslog payloads cleanly.
pub fn parse_syslog_packet(raw: &str, peer: SocketAddr) -> SyslogEntry {
    let trimmed = raw.trim_end_matches(['\r', '\n', '\0']);
    let mut facility = 1u8;
    let mut severity = 6u8;
    let mut body = trimmed;

    if let Some(rest) = trimmed.strip_prefix('<')
        && let Some((pri_str, after)) = rest.split_once('>')
        && let Ok(pri) = pri_str.parse::<u16>()
    {
        facility = (pri / 8) as u8;
        severity = (pri % 8) as u8;
        body = after.trim_start();
    }

    let source_ip = peer.ip().to_string();
    let mut hostname = source_ip.clone();
    let mut app = String::new();
    let mut message = body.to_string();

    // RFC 5424: "<PRI>1 TIMESTAMP HOSTNAME APP-NAME PROCID MSGID SD MSG"
    if let Some(after_ver) = body.strip_prefix("1 ") {
        let parts: Vec<&str> = after_ver.splitn(6, ' ').collect();
        if parts.len() >= 6 {
            if parts[1] != "-" {
                hostname = parts[1].to_string();
            }
            if parts[2] != "-" {
                app = parts[2].to_string();
            }
            message = parts[5].trim_start_matches("- ").to_string();
        }
    } else if let Some((tag, msg)) = body.split_once(": ") {
        // RFC 3164: "Dec  7 19:00:00 switch01 kernel: link up"
        let tokens: Vec<&str> = tag.split_whitespace().collect();
        if tokens.len() >= 5 {
            hostname = tokens[3].to_string();
            app = tokens[4].split('[').next().unwrap_or(tokens[4]).to_string();
            message = msg.to_string();
        } else if let Some(last) = tokens.last() {
            app = last.split('[').next().unwrap_or(last).to_string();
            message = msg.to_string();
        }
    }

    SyslogEntry {
        ts_ms: now_unix_ms(),
        source_ip,
        facility,
        severity,
        severity_label: severity_name(severity).to_string(),
        hostname,
        app,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3164_and_rfc5424_syslog_packets() {
        let peer: SocketAddr = "192.168.1.2:514".parse().unwrap();
        let e1 = parse_syslog_packet("<131>Dec  7 19:00:00 sw-core01 linkmon[42]: port 8 down", peer);
        assert_eq!(e1.severity, 3);
        assert_eq!(e1.severity_label, "err");
        assert_eq!(e1.hostname, "sw-core01");
        assert_eq!(e1.app, "linkmon");
        assert_eq!(e1.message, "port 8 down");

        let e2 = parse_syslog_packet("<34>1 2026-12-07T19:00:00Z ap-living hostapd 112 - - client roam", peer);
        assert_eq!(e2.severity, 2);
        assert_eq!(e2.hostname, "ap-living");
        assert_eq!(e2.app, "hostapd");
        assert!(e2.message.contains("client roam"));
    }
}
