use super::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlocklistSource {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub domain_count: usize,
    #[serde(default)]
    pub last_synced_ms: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsFilterConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "klyro_core::default_true")]
    pub log_queries: bool,
    #[serde(default = "default_blocklists")]
    pub lists: Vec<BlocklistSource>,
    #[serde(default)]
    pub allowlist: Vec<String>,
    #[serde(default)]
    pub denylist: Vec<String>,
    #[serde(default)]
    pub total_blocked_domains: usize,
    #[serde(default)]
    pub last_compiled_ms: Option<u64>,
}

impl Default for DnsFilterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            log_queries: true,
            lists: default_blocklists(),
            allowlist: Vec::new(),
            denylist: Vec::new(),
            total_blocked_domains: 0,
            last_compiled_ms: None,
        }
    }
}


pub fn default_blocklists() -> Vec<BlocklistSource> {
    vec![
        BlocklistSource {
            id: "stevenblack".into(),
            name: "StevenBlack Unified (Ads + Malware)".into(),
            url: "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts".into(),
            enabled: true,
            domain_count: 0,
            last_synced_ms: None,
            last_error: None,
        },
        BlocklistSource {
            id: "oisd_small".into(),
            name: "OISD Small (Low False-Positive)".into(),
            url: "https://small.oisd.nl/domainswild2".into(),
            enabled: false,
            domain_count: 0,
            last_synced_ms: None,
            last_error: None,
        },
        BlocklistSource {
            id: "hagezi_pro".into(),
            name: "HaGeZi Multi PRO".into(),
            url: "https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/domains/pro.txt".into(),
            enabled: false,
            domain_count: 0,
            last_synced_ms: None,
            last_error: None,
        },
        BlocklistSource {
            id: "adguard_dns".into(),
            name: "AdGuard DNS Filter".into(),
            url: "https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt".into(),
            enabled: false,
            domain_count: 0,
            last_synced_ms: None,
            last_error: None,
        },
    ]
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsQueryEntry {
    pub ts: String,
    pub qtype: String,
    pub domain: String,
    pub client_ip: String,
    pub action: String, // "blocked" | "allowed" | "cached"
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsTopItem {
    pub key: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsQueryLogSnapshot {
    pub total_queries: usize,
    pub blocked_queries: usize,
    pub block_rate_pct: f32,
    pub top_blocked: Vec<DnsTopItem>,
    pub top_clients: Vec<DnsTopItem>,
    pub entries: Vec<DnsQueryEntry>,
}

#[derive(Clone)]
pub struct DnsFilterManager {
    config_path: PathBuf,
    cache_dir: PathBuf,
    dns_run_dir: PathBuf,
    config: Arc<RwLock<DnsFilterConfig>>,
}

impl DnsFilterManager {
    pub fn new(data_dir: &Path) -> Self {
        let config_path = data_dir.join("dns-filter.json");
        let cache_dir = data_dir.join("dns-blocklists");
        let dns_run_dir = data_dir.join("run").join("dns");
        let loaded = fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str::<DnsFilterConfig>(&s).ok())
            .unwrap_or_default();
        let mgr = Self {
            config_path,
            cache_dir,
            dns_run_dir,
            config: Arc::new(RwLock::new(loaded)),
        };
        let _ = mgr.write_runtime_markers();
        mgr
    }

    pub fn config(&self) -> DnsFilterConfig {
        self.config.read().expect("dns filter read").clone()
    }

    pub fn save_config(&self, cfg: &DnsFilterConfig) -> Result<(), String> {
        klyro_core::util::save_json_atomic(&self.config_path, cfg, None)?;
        *self.config.write().expect("dns filter write") = cfg.clone();
        Ok(())
    }

    pub fn mutate_config<F>(&self, f: F) -> Result<DnsFilterConfig, String>
    where
        F: FnOnce(&mut DnsFilterConfig) -> Result<(), String>,
    {
        let mut next = self.config();
        f(&mut next)?;
        self.save_config(&next)?;
        self.compile_blocklist()?;
        Ok(self.config())
    }

    fn write_runtime_markers(&self) -> Result<(), String> {
        fs::create_dir_all(&self.dns_run_dir).map_err(|e| e.to_string())?;
        let marker = self.dns_run_dir.join("querylog.enabled");
        if self.config().log_queries {
            let _ = fs::write(&marker, "1\n");
        } else {
            let _ = fs::remove_file(&marker);
        }
        Ok(())
    }

    /// Downloads all enabled blocklist subscriptions to cache and recompiles `blocklist.conf`.
    pub async fn sync_lists(&self) -> Result<DnsFilterConfig, String> {
        fs::create_dir_all(&self.cache_dir).map_err(|e| e.to_string())?;
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(8))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| format!("http client error: {e}"))?;
        let mut cfg = self.config();
        for list in &mut cfg.lists {
            if !list.enabled {
                continue;
            }
            match client.get(&list.url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.text().await {
                    Ok(body) => {
                        let domains = parse_blocklist_domains(&body);
                        list.domain_count = domains.len();
                        list.last_synced_ms = Some(now_unix_ms());
                        list.last_error = None;
                        let cache_file = self.cache_dir.join(format!("{}.txt", list.id));
                        let _ = fs::write(&cache_file, domains.join("\n"));
                    }
                    Err(e) => {
                        list.last_error = Some(format!("download read failed: {e}"));
                    }
                },
                Ok(resp) => {
                    list.last_error = Some(format!("download failed: HTTP {}", resp.status()));
                }
                Err(e) => {
                    list.last_error = Some(format!("http error: {e}"));
                }
            }
        }
        self.save_config(&cfg)?;
        self.compile_blocklist()?;
        Ok(self.config())
    }

    /// Compiles cached lists + denylist minus allowlist into `<dns_run_dir>/blocklist.conf`.
    pub fn compile_blocklist(&self) -> Result<usize, String> {
        self.write_runtime_markers()?;
        let mut cfg = self.config();
        let conf_path = self.dns_run_dir.join("blocklist.conf");
        if !cfg.enabled {
            let _ = fs::remove_file(&conf_path);
            cfg.total_blocked_domains = 0;
            self.save_config(&cfg)?;
            return Ok(0);
        }

        let allow: BTreeSet<String> = cfg
            .allowlist
            .iter()
            .filter_map(|d| clean_domain(d))
            .collect();
        let mut blocked = BTreeSet::new();
        for list in cfg.lists.iter().filter(|l| l.enabled) {
            let cache_file = self.cache_dir.join(format!("{}.txt", list.id));
            if let Ok(raw) = fs::read_to_string(&cache_file) {
                for line in raw.lines() {
                    if let Some(d) = clean_domain(line)
                        && !allow.contains(&d)
                    {
                        blocked.insert(d);
                    }
                }
            }
        }
        for d in &cfg.denylist {
            if let Some(clean) = clean_domain(d)
                && !allow.contains(&clean)
            {
                blocked.insert(clean);
            }
        }

        let mut out = String::from("# Managed by Klyro DNS Ad-Blocker — do not edit manually\n");
        for dom in &blocked {
            out.push_str(&format!("address=/{dom}/0.0.0.0\n"));
        }
        let tmp = conf_path.with_extension("conf.tmp");
        fs::write(&tmp, out).map_err(|e| format!("write blocklist.conf: {e}"))?;
        fs::rename(&tmp, &conf_path).map_err(|e| format!("rename blocklist.conf: {e}"))?;

        cfg.total_blocked_domains = blocked.len();
        cfg.last_compiled_ms = Some(now_unix_ms());
        self.save_config(&cfg)?;
        Ok(blocked.len())
    }

    pub fn read_query_log(&self, query: &str, blocked_only: bool, limit: usize) -> DnsQueryLogSnapshot {
        let log_path = self.dns_run_dir.join("queries.log");
        let raw = klyro_core::util::read_tail_string(&log_path, 256 * 1024).unwrap_or_default();
        parse_dnsmasq_query_log(&raw, query, blocked_only, limit.clamp(10, 500))
    }
}

pub fn clean_domain(raw: &str) -> Option<String> {
    let d = raw.trim().trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
    if d.is_empty()
        || d.len() > 253
        || !d.contains('.')
        || matches!(d.as_str(), "localhost" | "localhost.localdomain" | "broadcasthost" | "0.0.0.0")
    {
        return None;
    }
    let valid = d.split('.').all(|lbl| {
        !lbl.is_empty()
            && lbl.len() <= 63
            && !lbl.starts_with('-')
            && !lbl.ends_with('-')
            && lbl.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    valid.then_some(d)
}

/// Parses hosts-file (`0.0.0.0 dom`), AdGuard (`||dom^`), dnsmasq (`address=/dom/`), or plain domains.
pub fn parse_blocklist_domains(raw: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    for line in raw.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with("@@") {
            continue;
        }
        let candidate = if let Some(rest) = trimmed.strip_prefix("||") {
            rest.split('^').next().unwrap_or("")
        } else if let Some(rest) = trimmed.strip_prefix("address=/") {
            rest.split('/').next().unwrap_or("")
        } else {
            let mut parts = trimmed.split_whitespace();
            let first = parts.next().unwrap_or("");
            if matches!(first, "0.0.0.0" | "127.0.0.1" | "::" | "::1") {
                parts.next().unwrap_or("")
            } else {
                first
            }
        };
        if let Some(dom) = clean_domain(candidate) {
            set.insert(dom);
        }
    }
    set.into_iter().collect()
}

pub fn parse_dnsmasq_query_log(
    raw: &str,
    search: &str,
    blocked_only: bool,
    limit: usize,
) -> DnsQueryLogSnapshot {
    let mut all_entries: Vec<DnsQueryEntry> = Vec::new();
    let mut blocked_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut client_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_queries = 0usize;
    let mut blocked_queries = 0usize;

    for line in raw.lines() {
        let Some(idx) = line.find("dnsmasq[") else {
            continue;
        };
        let ts = line[..idx].trim().to_string();
        let Some(colon) = line[idx..].find(": ") else {
            continue;
        };
        let msg = line[idx + colon + 2..].trim();
        if let Some(rest) = msg.strip_prefix("query[")
            && let Some((qtype, after)) = rest.split_once("] ")
            && let Some((domain, client_ip)) = after.split_once(" from ")
        {
            total_queries += 1;
            *client_counts.entry(client_ip.trim().to_string()).or_insert(0) += 1;
            all_entries.push(DnsQueryEntry {
                ts,
                qtype: qtype.to_string(),
                domain: domain.trim().to_string(),
                client_ip: client_ip.trim().to_string(),
                action: "allowed".into(),
            });
        } else if let Some(dom) = msg
            .strip_prefix("config ")
            .and_then(|rest| rest.strip_suffix(" is 0.0.0.0").or_else(|| rest.strip_suffix(" is NODATA-IPv6")))
        {
            let dom = dom.trim();
            if let Some(entry) = all_entries
                .iter_mut()
                .rev()
                .find(|e| e.domain == dom && e.action == "allowed")
            {
                entry.action = "blocked".into();
                blocked_queries += 1;
                *blocked_counts.entry(entry.domain.clone()).or_insert(0) += 1;
            }
        } else if msg.starts_with("cached ")
            && let Some(last) = all_entries.last_mut()
            && last.action == "allowed"
        {
            last.action = "cached".into();
        }
    }

    let q_lc = search.trim().to_ascii_lowercase();
    let entries: Vec<DnsQueryEntry> = all_entries
        .into_iter()
        .rev()
        .filter(|e| {
            if blocked_only && e.action != "blocked" {
                return false;
            }
            if q_lc.is_empty() {
                return true;
            }
            e.domain.to_ascii_lowercase().contains(&q_lc) || e.client_ip.contains(&q_lc)
        })
        .take(limit)
        .collect();

    let to_top = |map: BTreeMap<String, usize>| -> Vec<DnsTopItem> {
        let mut items: Vec<DnsTopItem> = map
            .into_iter()
            .map(|(key, count)| DnsTopItem { key, count })
            .collect();
        items.sort_by_key(|x| std::cmp::Reverse(x.count));
        items.truncate(8);
        items
    };

    let block_rate_pct = if total_queries > 0 {
        ((blocked_queries as f32 / total_queries as f32) * 1000.0).round() / 10.0
    } else {
        0.0
    };

    DnsQueryLogSnapshot {
        total_queries,
        blocked_queries,
        block_rate_pct,
        top_blocked: to_top(blocked_counts),
        top_clients: to_top(client_counts),
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hosts_adguard_and_dnsmasq_blocklists() {
        let raw = "\
# comment
0.0.0.0 ads.doubleclick.net
127.0.0.1 localhost
||telemetry.tracker.io^
@@||allow.me^
address=/metrics.evil.com/
plain.adserver.org
";
        let doms = parse_blocklist_domains(raw);
        assert_eq!(
            doms,
            vec![
                "ads.doubleclick.net",
                "metrics.evil.com",
                "plain.adserver.org",
                "telemetry.tracker.io",
            ]
        );
    }

    #[test]
    fn compiles_blocklist_subtracting_allowlist_and_parses_query_log() {
        let dir = std::env::temp_dir().join(format!("klyro-dns-filter-{}", now_unix_ms()));
        let _ = fs::remove_dir_all(&dir);
        let mgr = DnsFilterManager::new(&dir);
        mgr.mutate_config(|c| {
            c.enabled = true;
            c.denylist = vec!["ads.example.com".into(), "ok.example.com".into()];
            c.allowlist = vec!["ok.example.com".into()];
            Ok(())
        })
        .unwrap();
        let conf = fs::read_to_string(dir.join("run/dns/blocklist.conf")).unwrap();
        assert!(conf.contains("address=/ads.example.com/0.0.0.0"));
        assert!(!conf.contains("ok.example.com"));

        let log = "\
Dec  7 12:00:01 dnsmasq[100]: query[A] ads.example.com from 10.88.0.5
Dec  7 12:00:01 dnsmasq[100]: config ads.example.com is 0.0.0.0
Dec  7 12:00:01 dnsmasq[100]: query[AAAA] ads.example.com from 10.88.0.5
Dec  7 12:00:01 dnsmasq[100]: config ads.example.com is NODATA-IPv6
Dec  7 12:00:02 dnsmasq[100]: query[A] rust-lang.org from 10.88.0.5
Dec  7 12:00:02 dnsmasq[100]: cached rust-lang.org is 1.2.3.4
";
        let snap = parse_dnsmasq_query_log(log, "", false, 50);
        assert_eq!(snap.total_queries, 3);
        assert_eq!(snap.blocked_queries, 2);
        assert_eq!(snap.entries[0].action, "cached");
        assert_eq!(snap.entries[1].action, "blocked");
        assert_eq!(snap.entries[2].action, "blocked");
        let _ = fs::remove_dir_all(&dir);
    }
}
