use crate::system::TaskHub;
use serde::Serialize;
use std::collections::HashMap;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct SystemdUnitInfo {
    pub unit: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub enabled_state: String,
    pub description: String,
}

/// Strictly validate a systemd `.service` unit name to prevent injection or traversal.
pub fn validate_service_unit(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return Err("invalid systemd unit name".into());
    }
    let unit = if trimmed.ends_with(".service") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.service")
    };
    let stem = unit.strip_suffix(".service").unwrap_or(&unit);
    if stem.is_empty()
        || stem.starts_with('-')
        || stem.contains("..")
        || !stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-' | ':'))
    {
        return Err(format!("invalid systemd service unit '{raw}'"));
    }
    Ok(unit)
}

/// Parse `systemctl list-units --type=service --all --no-pager --no-legend --plain`
/// merged with `systemctl list-unit-files --type=service --no-pager --no-legend`.
pub fn parse_systemd_outputs(units_out: &str, files_out: &str) -> Vec<SystemdUnitInfo> {
    let mut enabled_map: HashMap<String, String> = HashMap::new();
    for line in files_out.lines() {
        let mut parts = line.split_whitespace();
        let Some(unit) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        if unit.ends_with(".service") {
            enabled_map.insert(unit.to_string(), state.to_string());
        }
    }

    let mut seen: HashMap<String, SystemdUnitInfo> = HashMap::new();
    for line in units_out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(unit) = parts.next() else {
            continue;
        };
        if !unit.ends_with(".service") {
            continue;
        }
        let load_state = parts.next().unwrap_or("unknown").to_string();
        let active_state = parts.next().unwrap_or("unknown").to_string();
        let sub_state = parts.next().unwrap_or("unknown").to_string();
        let description = parts.collect::<Vec<_>>().join(" ");
        let enabled_state = enabled_map
            .get(unit)
            .cloned()
            .unwrap_or_else(|| "static".into());
        seen.insert(
            unit.to_string(),
            SystemdUnitInfo {
                unit: unit.to_string(),
                load_state,
                active_state,
                sub_state,
                enabled_state,
                description,
            },
        );
    }

    // Include installed non-template service unit files that aren't currently loaded.
    for (unit, enabled_state) in enabled_map {
        if unit.contains("@.") || seen.contains_key(&unit) {
            continue;
        }
        seen.insert(
            unit.clone(),
            SystemdUnitInfo {
                unit,
                load_state: "loaded".into(),
                active_state: "inactive".into(),
                sub_state: "dead".into(),
                enabled_state,
                description: String::new(),
            },
        );
    }

    let mut out: Vec<SystemdUnitInfo> = seen.into_values().collect();
    out.sort_by(|a, b| {
        let rank = |s: &SystemdUnitInfo| match s.active_state.as_str() {
            "failed" => 0,
            "active" => 1,
            "activating" | "reloading" => 2,
            _ => 3,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.unit.cmp(&b.unit))
    });
    out
}

pub async fn list_systemd_services() -> Result<Vec<SystemdUnitInfo>, String> {
    let units = Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--all",
            "--no-pager",
            "--no-legend",
            "--plain",
        ])
        .output()
        .await
        .map_err(|e| format!("systemctl unavailable: {e}"))?;

    let files = Command::new("systemctl")
        .args([
            "list-unit-files",
            "--type=service",
            "--no-pager",
            "--no-legend",
        ])
        .output()
        .await
        .ok();

    let units_str = String::from_utf8_lossy(&units.stdout);
    let files_str = files
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    Ok(parse_systemd_outputs(&units_str, &files_str))
}

pub async fn control_systemd_unit(
    tasks: &TaskHub,
    raw_unit: &str,
    action: &str,
) -> Result<String, String> {
    let unit = validate_service_unit(raw_unit)?;
    let valid_action = matches!(
        action,
        "start" | "stop" | "restart" | "reload" | "enable" | "disable"
    );
    if !valid_action {
        return Err(format!(
            "invalid action '{action}' (expected start, stop, restart, reload, enable, or disable)"
        ));
    }

    // Protect the control plane itself from accidental self-lockout.
    if matches!(unit.as_str(), "nexusd.service" | "nexus-daemon.service")
        && matches!(action, "stop" | "disable")
    {
        return Err(format!(
            "refusing to {action} {unit} from the web UI (use restart or host shell)"
        ));
    }

    if matches!(action, "start" | "restart") {
        let _ = Command::new("systemctl")
            .args(["reset-failed", &unit])
            .output()
            .await;
    }

    let out = Command::new("systemctl")
        .args([action, &unit])
        .output()
        .await
        .map_err(|e| format!("systemctl failed: {e}"))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if err.is_empty() {
            format!("systemctl {action} {unit} exited with {}", out.status)
        } else {
            err
        };
        tasks.record_instant(
            "systemd.control",
            format!("{action} {unit}"),
            &unit,
            false,
            &msg,
        );
        return Err(msg);
    }

    let msg = format!("{action} {unit} succeeded");
    tasks.record_instant(
        "systemd.control",
        format!("{action} {unit}"),
        &unit,
        true,
        &msg,
    );
    tasks.notify_state_changed("host");
    Ok(msg)
}

pub async fn unit_journal_logs(raw_unit: &str, lines: usize) -> Result<String, String> {
    let unit = validate_service_unit(raw_unit)?;
    let count = lines.clamp(10, 500).to_string();
    let out = Command::new("journalctl")
        .args(["-u", &unit, "-n", &count, "--no-pager", "-o", "short-iso"])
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
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_service_units_strictly() {
        assert_eq!(validate_service_unit("ssh").unwrap(), "ssh.service");
        assert_eq!(
            validate_service_unit("wg-quick@wg0.service").unwrap(),
            "wg-quick@wg0.service"
        );
        assert!(validate_service_unit("../etc/passwd").is_err());
        assert!(validate_service_unit("ssh; rm -rf /").is_err());
        assert!(validate_service_unit("--all").is_err());
    }

    #[test]
    fn parses_and_merges_systemctl_outputs() {
        let units = "ssh.service loaded active running OpenBSD Secure Shell server\nfoo.service loaded failed failed Broken Service\n";
        let files = "ssh.service enabled enabled\nfoo.service disabled disabled\nbar.service disabled disabled\ngetty@.service static -\n";
        let parsed = parse_systemd_outputs(units, files);
        assert_eq!(parsed.len(), 3);
        // Failed units sort first
        assert_eq!(parsed[0].unit, "foo.service");
        assert_eq!(parsed[0].active_state, "failed");
        assert_eq!(parsed[1].unit, "ssh.service");
        assert_eq!(parsed[1].enabled_state, "enabled");
        assert_eq!(parsed[2].unit, "bar.service");
        assert_eq!(parsed[2].active_state, "inactive");
    }
}
