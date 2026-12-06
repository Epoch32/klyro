use super::services::validate_service_unit;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct HostJournalQuery {
    #[serde(default = "default_boot")]
    pub boot: String, // "current" | "previous" | "all"
    #[serde(default)]
    pub priority: Option<u8>, // 0..=7
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default = "default_lines")]
    pub lines: usize,
}

fn default_boot() -> String {
    "current".into()
}

fn default_lines() -> usize {
    200
}

#[derive(Debug, Clone, Serialize)]
pub struct JournalEntry {
    pub ts_ms: u64,
    pub priority: u8,
    pub unit: String,
    pub pid: String,
    pub message: String,
}

pub fn parse_journal_json_line(line: &str) -> Option<JournalEntry> {
    let v: Value = serde_json::from_str(line).ok()?;
    let ts_us = v
        .get("__REALTIME_TIMESTAMP")
        .and_then(|t| t.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| t.as_u64()))
        .unwrap_or(0);
    let priority = v
        .get("PRIORITY")
        .and_then(|p| p.as_str().and_then(|s| s.parse::<u8>().ok()).or_else(|| p.as_u64().map(|n| n as u8)))
        .unwrap_or(6);
    let unit = v
        .get("_SYSTEMD_UNIT")
        .or_else(|| v.get("SYSLOG_IDENTIFIER"))
        .or_else(|| v.get("_COMM"))
        .and_then(Value::as_str)
        .unwrap_or("kernel")
        .to_string();
    let pid = v
        .get("_PID")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let message = match v.get("MESSAGE") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(bytes)) => {
            let raw: Vec<u8> = bytes
                .iter()
                .filter_map(|b| b.as_u64().map(|n| n as u8))
                .collect();
            String::from_utf8_lossy(&raw).into_owned()
        }
        _ => return None,
    };
    Some(JournalEntry {
        ts_ms: ts_us / 1000,
        priority,
        unit,
        pid,
        message,
    })
}

pub fn build_journalctl_args(q: &HostJournalQuery, follow: bool) -> Result<Vec<String>, String> {
    let mut args = vec!["--no-pager".into(), "-o".into(), "json".into()];
    if follow {
        args.push("-f".into());
        args.push("-n".into());
        args.push(q.lines.clamp(10, 200).to_string());
    } else {
        match q.boot.as_str() {
            "previous" => args.extend(["-b".into(), "-1".into()]),
            "all" => {}
            _ => args.extend(["-b".into(), "0".into()]),
        }
        args.push("-n".into());
        args.push(q.lines.clamp(20, 1000).to_string());
    }
    if let Some(p) = q.priority {
        if p <= 7 {
            args.push("-p".into());
            args.push(format!("0..{p}"));
        }
    }
    if let Some(u) = q.unit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let valid = validate_service_unit(u)?;
        args.push("-u".into());
        args.push(valid);
    }
    Ok(args)
}

pub async fn query_host_journal(q: &HostJournalQuery) -> Result<Vec<JournalEntry>, String> {
    let args = build_journalctl_args(q, false)?;
    let out = Command::new("journalctl")
        .args(&args)
        .output()
        .await
        .map_err(|e| format!("journalctl unavailable: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("journalctl exited with {}", out.status)
        } else {
            err
        });
    }

    let search_lc = q
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    let mut entries = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(entry) = parse_journal_json_line(line) {
            if let Some(ref needle) = search_lc {
                if !entry.message.to_ascii_lowercase().contains(needle)
                    && !entry.unit.to_ascii_lowercase().contains(needle)
                {
                    continue;
                }
            }
            entries.push(entry);
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_journald_json_entry() {
        let line = r#"{"__REALTIME_TIMESTAMP":"1733420000123456","PRIORITY":"3","_SYSTEMD_UNIT":"sshd.service","_PID":"942","MESSAGE":"Failed password for root"}"#;
        let e = parse_journal_json_line(line).expect("parsed");
        assert_eq!(e.ts_ms, 1_733_420_000_123);
        assert_eq!(e.priority, 3);
        assert_eq!(e.unit, "sshd.service");
        assert_eq!(e.pid, "942");
        assert_eq!(e.message, "Failed password for root");
    }
}
