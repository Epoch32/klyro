use crate::system::now_unix_ms;
use klyro_vault::{SealedSecret, Vault};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::process::Command;

static DDNS_STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn ddns_store_lock() -> std::sync::MutexGuard<'static, ()> {
    DDNS_STORE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .expect("ddns store lock")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DdnsRecord {
    pub id: String,
    pub provider: String, // "cloudflare" | "duckdns" | "porkbun" | "namecheap" | "webhook"
    pub hostname: String,
    #[serde(default)]
    pub zone_id: String,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default = "default_interval")]
    pub interval_mins: u64,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub webhook_url: String,
    #[serde(default)]
    pub token_sealed: Option<SealedSecret>,
    #[serde(default)]
    pub secret_sealed: Option<SealedSecret>,
    #[serde(default)]
    pub last_ip: String,
    #[serde(default)]
    pub last_sync_ms: u64,
    #[serde(default)]
    pub last_ok: Option<bool>,
    #[serde(default)]
    pub last_message: String,
}

fn default_interval() -> u64 {
    5
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertDdnsRequest {
    pub id: String,
    pub provider: String,
    pub hostname: String,
    #[serde(default)]
    pub zone_id: String,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default = "default_interval")]
    pub interval_mins: u64,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub webhook_url: String,
    #[serde(default)]
    pub api_token: String,
    #[serde(default)]
    pub api_secret: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DdnsRecordView {
    pub id: String,
    pub provider: String,
    pub hostname: String,
    pub zone_id: String,
    pub proxied: bool,
    pub interval_mins: u64,
    pub enabled: bool,
    pub webhook_url: String,
    pub has_token: bool,
    pub last_ip: String,
    pub last_sync_ms: u64,
    pub last_ok: Option<bool>,
    pub last_message: String,
}

impl From<&DdnsRecord> for DdnsRecordView {
    fn from(r: &DdnsRecord) -> Self {
        Self {
            id: r.id.clone(),
            provider: r.provider.clone(),
            hostname: r.hostname.clone(),
            zone_id: r.zone_id.clone(),
            proxied: r.proxied,
            interval_mins: r.interval_mins,
            enabled: r.enabled,
            webhook_url: r.webhook_url.clone(),
            has_token: r.token_sealed.is_some(),
            last_ip: r.last_ip.clone(),
            last_sync_ms: r.last_sync_ms,
            last_ok: r.last_ok,
            last_message: r.last_message.clone(),
        }
    }
}

pub fn validate_ddns_id(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 40
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("DDNS id must be 1-40 lowercase chars [a-z0-9_-]".into());
    }
    Ok(s)
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ddns_records.json")
}

pub fn load_ddns_records(data_dir: &Path) -> Vec<DdnsRecord> {
    klyro_core::util::load_json_or_default(&store_path(data_dir))
}

fn save_ddns_records(data_dir: &Path, list: &[DdnsRecord]) -> Result<(), String> {
    klyro_core::util::save_json_atomic(&store_path(data_dir), &list, None)
}

pub fn list_ddns_views(data_dir: &Path) -> Vec<DdnsRecordView> {
    load_ddns_records(data_dir).iter().map(DdnsRecordView::from).collect()
}

pub fn upsert_ddns_record(
    data_dir: &Path,
    vault: &Vault,
    req: UpsertDdnsRequest,
) -> Result<DdnsRecordView, String> {
    let id = validate_ddns_id(&req.id)?;
    let provider = req.provider.trim().to_ascii_lowercase();
    if !matches!(
        provider.as_str(),
        "cloudflare" | "duckdns" | "porkbun" | "namecheap" | "webhook"
    ) {
        return Err(format!("unsupported provider '{provider}'"));
    }
    let hostname = req.hostname.trim().to_ascii_lowercase();
    if hostname.is_empty() && provider != "webhook" {
        return Err("hostname is required".into());
    }

    let _g = ddns_store_lock();
    let mut list = load_ddns_records(data_dir);
    let prev = list.iter().find(|r| r.id == id).cloned();

    let token_sealed = if !req.api_token.trim().is_empty() {
        Some(
            vault
                .seal(&format!("remote/ddns/{id}/token"), req.api_token.trim().as_bytes())
                .map_err(|e| format!("Vault seal failed: {e}"))?,
        )
    } else {
        prev.as_ref().and_then(|p| p.token_sealed.clone())
    };

    let secret_sealed = if !req.api_secret.trim().is_empty() {
        Some(
            vault
                .seal(&format!("remote/ddns/{id}/secret"), req.api_secret.trim().as_bytes())
                .map_err(|e| format!("Vault seal failed: {e}"))?,
        )
    } else {
        prev.as_ref().and_then(|p| p.secret_sealed.clone())
    };

    let rec = DdnsRecord {
        id: id.clone(),
        provider,
        hostname,
        zone_id: req.zone_id.trim().to_string(),
        proxied: req.proxied,
        interval_mins: req.interval_mins.clamp(1, 1440),
        enabled: req.enabled,
        webhook_url: req.webhook_url.trim().to_string(),
        token_sealed,
        secret_sealed,
        last_ip: prev.as_ref().map(|p| p.last_ip.clone()).unwrap_or_default(),
        last_sync_ms: prev.as_ref().map(|p| p.last_sync_ms).unwrap_or(0),
        last_ok: prev.as_ref().and_then(|p| p.last_ok),
        last_message: prev
            .as_ref()
            .map(|p| p.last_message.clone())
            .unwrap_or_default(),
    };

    let view = DdnsRecordView::from(&rec);
    if let Some(pos) = list.iter().position(|r| r.id == id) {
        list[pos] = rec;
    } else {
        list.push(rec);
    }
    save_ddns_records(data_dir, &list)?;
    Ok(view)
}

pub fn delete_ddns_record(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid = validate_ddns_id(id)?;
    let _g = ddns_store_lock();
    let mut list = load_ddns_records(data_dir);
    let before = list.len();
    list.retain(|r| r.id != valid);
    if list.len() == before {
        return Err(format!("DDNS entry '{valid}' not found"));
    }
    save_ddns_records(data_dir, &list)?;
    Ok(format!("Deleted Dynamic DNS entry '{valid}'"))
}

pub async fn detect_public_ipv4() -> Option<String> {
    for url in ["https://api.ipify.org", "https://ipv4.icanhazip.com"] {
        let Ok(Ok(out)) = tokio::time::timeout(
            Duration::from_secs(4),
            Command::new("curl").args(["-fsSL4", "--max-time", "3", url]).output(),
        )
        .await
        else {
            continue;
        };
        if out.status.success() {
            let ip = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if ip.parse::<std::net::Ipv4Addr>().is_ok() {
                return Some(ip);
            }
        }
    }
    None
}

pub fn build_duckdns_url(hostname: &str, token: &str, ip: &str) -> String {
    let domain = hostname
        .trim_end_matches(".duckdns.org")
        .trim();
    format!("https://www.duckdns.org/update?domains={domain}&token={token}&ip={ip}")
}

pub fn build_webhook_url(template: &str, ip: &str, hostname: &str) -> String {
    template.replace("{ip}", ip).replace("{hostname}", hostname)
}

async fn curl_text(args: &[&str]) -> Result<String, String> {
    let out = Command::new("curl")
        .args(args)
        .output()
        .await
        .map_err(|e| format!("curl failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

async fn execute_provider_update(
    rec: &DdnsRecord,
    token: &str,
    secret: &str,
    ip: &str,
) -> Result<String, String> {
    match rec.provider.as_str() {
        "duckdns" => {
            let url = build_duckdns_url(&rec.hostname, token, ip);
            let resp = curl_text(&["-fsSL", "--max-time", "8", &url]).await?;
            if resp.starts_with("OK") {
                Ok(format!("Updated {} -> {ip}", rec.hostname))
            } else {
                Err(format!("DuckDNS rejected update: {resp}"))
            }
        }
        "cloudflare" => {
            if rec.zone_id.is_empty() {
                return Err("Cloudflare Zone ID is required".into());
            }
            let auth = format!("Authorization: Bearer {token}");
            let list_url = format!(
                "https://api.cloudflare.com/client/v4/zones/{}/dns_records?type=A&name={}",
                rec.zone_id, rec.hostname
            );
            let raw = curl_text(&["-fsSL", "--max-time", "10", "-H", &auth, &list_url]).await?;
            let json: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            let rec_id = json
                .pointer("/result/0/id")
                .and_then(|v| v.as_str())
                .map(String::from);
            let body = serde_json::json!({
                "type": "A",
                "name": rec.hostname,
                "content": ip,
                "ttl": 120,
                "proxied": rec.proxied
            })
            .to_string();
            let (method, url) = if let Some(rid) = rec_id {
                (
                    "PUT",
                    format!(
                        "https://api.cloudflare.com/client/v4/zones/{}/dns_records/{rid}",
                        rec.zone_id
                    ),
                )
            } else {
                (
                    "POST",
                    format!(
                        "https://api.cloudflare.com/client/v4/zones/{}/dns_records",
                        rec.zone_id
                    ),
                )
            };
            let resp = curl_text(&[
                "-fsSL",
                "--max-time",
                "10",
                "-X",
                method,
                "-H",
                &auth,
                "-H",
                "Content-Type: application/json",
                "--data",
                &body,
                &url,
            ])
            .await?;
            let parsed: serde_json::Value = serde_json::from_str(&resp).unwrap_or_default();
            if parsed.get("success").and_then(|v| v.as_bool()) == Some(true) {
                Ok(format!("Cloudflare updated {} -> {ip}", rec.hostname))
            } else {
                Err(format!("Cloudflare error: {resp}"))
            }
        }
        "porkbun" => {
            let parts: Vec<&str> = rec.hostname.split('.').collect();
            if parts.len() < 2 {
                return Err("Porkbun requires a full domain like home.example.com".into());
            }
            let root = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
            let sub = parts[..parts.len() - 2].join(".");
            let url = if sub.is_empty() {
                format!("https://api.porkbun.com/api/json/v3/dns/editByNameType/{root}/A")
            } else {
                format!("https://api.porkbun.com/api/json/v3/dns/editByNameType/{root}/A/{sub}")
            };
            let body = serde_json::json!({
                "apikey": token,
                "secretapikey": secret,
                "content": ip,
                "ttl": "300"
            })
            .to_string();
            let resp = curl_text(&[
                "-fsSL",
                "--max-time",
                "10",
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "--data",
                &body,
                &url,
            ])
            .await?;
            if resp.contains("SUCCESS") {
                Ok(format!("Porkbun updated {} -> {ip}", rec.hostname))
            } else {
                Err(format!("Porkbun error: {resp}"))
            }
        }
        "namecheap" => {
            let parts: Vec<&str> = rec.hostname.split('.').collect();
            if parts.len() < 2 {
                return Err("Namecheap requires a full domain like home.example.com".into());
            }
            let root = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
            let host = if parts.len() == 2 {
                "@".to_string()
            } else {
                parts[..parts.len() - 2].join(".")
            };
            let url = format!(
                "https://dynamicdns.park-your-domain.com/update?host={host}&domain={root}&password={token}&ip={ip}"
            );
            let resp = curl_text(&["-fsSL", "--max-time", "10", &url]).await?;
            if resp.contains("<ErrCount>0</ErrCount>") {
                Ok(format!("Namecheap updated {} -> {ip}", rec.hostname))
            } else {
                Err("Namecheap update failed".into())
            }
        }
        "webhook" => {
            let url = build_webhook_url(&rec.webhook_url, ip, &rec.hostname);
            let _ = curl_text(&["-fsSL", "--max-time", "10", &url]).await?;
            Ok(format!("Webhook updated -> {ip}"))
        }
        other => Err(format!("unknown provider '{other}'")),
    }
}

pub async fn sync_ddns_entry(
    data_dir: &Path,
    vault: &Vault,
    id: &str,
    force: bool,
) -> Result<DdnsRecordView, String> {
    let valid = validate_ddns_id(id)?;
    let (entry, token, secret) = {
        let _g = ddns_store_lock();
        let list = load_ddns_records(data_dir);
        let entry = list
            .into_iter()
            .find(|r| r.id == valid)
            .ok_or_else(|| format!("DDNS entry '{valid}' not found"))?;
        let token = entry
            .token_sealed
            .as_ref()
            .and_then(|s| vault.unseal(&format!("remote/ddns/{valid}/token"), s).ok())
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default();
        let secret = entry
            .secret_sealed
            .as_ref()
            .and_then(|s| vault.unseal(&format!("remote/ddns/{valid}/secret"), s).ok())
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default();
        (entry, token, secret)
    };

    let ip = detect_public_ipv4()
        .await
        .ok_or_else(|| "could not detect public IPv4 address".to_string())?;
    let res = if !force && entry.last_ip == ip && entry.last_ok == Some(true) {
        None
    } else {
        Some(execute_provider_update(&entry, &token, &secret, &ip).await)
    };

    let _g = ddns_store_lock();
    let mut list = load_ddns_records(data_dir);
    let idx = list
        .iter()
        .position(|r| r.id == valid)
        .ok_or_else(|| format!("DDNS entry '{valid}' was deleted during sync"))?;
    list[idx].last_sync_ms = now_unix_ms();
    match res {
        None => {
            let view = DdnsRecordView::from(&list[idx]);
            let _ = save_ddns_records(data_dir, &list);
            return Ok(view);
        }
        Some(Ok(msg)) => {
            list[idx].last_ip = ip;
            list[idx].last_ok = Some(true);
            list[idx].last_message = msg;
        }
        Some(Err(err)) => {
            list[idx].last_ok = Some(false);
            list[idx].last_message = err.clone();
            let _ = save_ddns_records(data_dir, &list);
            return Err(err);
        }
    }
    let view = DdnsRecordView::from(&list[idx]);
    save_ddns_records(data_dir, &list)?;
    Ok(view)
}

pub fn spawn_ddns_scheduler(data_dir: PathBuf, vault: Arc<Vault>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let now = now_unix_ms();
            let entries = load_ddns_records(&data_dir);
            for rec in entries {
                if !rec.enabled {
                    continue;
                }
                let due_ms = rec.interval_mins.max(1).saturating_mul(60_000);
                if now.saturating_sub(rec.last_sync_ms) >= due_ms {
                    let _ = sync_ddns_entry(&data_dir, &vault, &rec.id, false).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_ddns_urls_cleanly() {
        assert_eq!(
            build_duckdns_url("myhome.duckdns.org", "tok123", "1.2.3.4"),
            "https://www.duckdns.org/update?domains=myhome&token=tok123&ip=1.2.3.4"
        );
        assert_eq!(
            build_webhook_url("https://dns.example/update?ip={ip}&h={hostname}", "5.6.7.8", "lab.test"),
            "https://dns.example/update?ip=5.6.7.8&h=lab.test"
        );
    }
}
