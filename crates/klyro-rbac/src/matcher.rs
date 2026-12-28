use crate::types::{ResourceKind, ScheduleWindow, Scope, TimeGate, TimeGateMode};
use std::net::IpAddr;

/// Simple glob matcher supporting `*` wildcards.
pub fn glob_matches(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if !pattern.contains('*') {
        return pattern == value;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut rem = value;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            if let Some(after) = rem.strip_prefix(part) {
                rem = after;
            } else {
                return false;
            }
        } else if idx == parts.len() - 1 {
            return rem.ends_with(part);
        } else if let Some(pos) = rem.find(part) {
            rem = &rem[pos + part.len()..];
        } else {
            return false;
        }
    }
    true
}

pub fn permission_matches(pattern: &str, permission: &str) -> bool {
    glob_matches(
        &pattern.trim().to_ascii_lowercase(),
        &permission.trim().to_ascii_lowercase(),
    )
}

pub fn cidr_matches(cidrs: &[String], ip_str: Option<&str>) -> bool {
    if cidrs.is_empty() {
        return true;
    }
    let Some(raw_ip) = ip_str.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(ip) = raw_ip.parse::<IpAddr>() else {
        return false;
    };
    cidrs.iter().any(|c| match_single_cidr(c.trim(), ip))
}

fn match_single_cidr(cidr: &str, ip: IpAddr) -> bool {
    if let Some((addr_s, prefix_s)) = cidr.split_once('/') {
        let (Ok(net), Ok(prefix)) = (addr_s.parse::<IpAddr>(), prefix_s.parse::<u8>()) else {
            return false;
        };
        match (net, ip) {
            (IpAddr::V4(n), IpAddr::V4(a)) if prefix <= 32 => {
                let mask = if prefix == 0 {
                    0u32
                } else {
                    u32::MAX << (32 - prefix)
                };
                (u32::from(n) & mask) == (u32::from(a) & mask)
            }
            (IpAddr::V6(n), IpAddr::V6(a)) if prefix <= 128 => {
                let mask = if prefix == 0 {
                    0u128
                } else {
                    u128::MAX << (128 - prefix)
                };
                (u128::from(n) & mask) == (u128::from(a) & mask)
            }
            _ => false,
        }
    } else {
        cidr.parse::<IpAddr>().is_ok_and(|net| net == ip)
    }
}

pub fn evaluate_time_gate(gate: &TimeGate, now_ms: u64) -> Result<(), String> {
    let label = if gate.label.trim().is_empty() {
        "time gate"
    } else {
        gate.label.trim()
    };
    if let Some(nbf) = gate.not_before_ms
        && now_ms < nbf
    {
        return Err(format!("blocked by {label}: not active yet"));
    }
    if let Some(exp) = gate.expires_at_ms
        && now_ms >= exp
    {
        return Err(format!("blocked by {label}: expired"));
    }
    if let Some(sched) = &gate.schedule {
        evaluate_schedule(sched, now_ms, label)?;
    }
    Ok(())
}

fn evaluate_schedule(sched: &ScheduleWindow, now_ms: u64, label: &str) -> Result<(), String> {
    let local_secs = (now_ms / 1000) as i64 + (sched.tz_offset_minutes as i64 * 60);
    let local_days = local_secs.div_euclid(86_400);
    // 1970-01-01 was Thursday (4 with 0=Sunday..=6=Saturday)
    let dow = (local_days + 4).rem_euclid(7) as u8;
    let prev_dow = (dow + 6) % 7;
    let minute = (local_secs.rem_euclid(86_400) / 60) as u16;

    let day_ok = |d: u8| sched.days_of_week.is_empty() || sched.days_of_week.contains(&d);
    let in_window = if sched.start_minute <= sched.end_minute {
        day_ok(dow) && minute >= sched.start_minute && minute < sched.end_minute
    } else {
        // Overnight window (e.g., 22:00 -> 06:00)
        (day_ok(dow) && minute >= sched.start_minute)
            || (day_ok(prev_dow) && minute < sched.end_minute)
    };

    match sched.mode {
        TimeGateMode::AllowDuring if !in_window => Err(format!(
            "blocked by {label}: outside allowed schedule window"
        )),
        TimeGateMode::DenyDuring if in_window => Err(format!(
            "blocked by {label}: inside freeze/blackout window"
        )),
        _ => Ok(()),
    }
}

pub fn scope_matches(
    scope: &Scope,
    target_project: Option<&str>,
    target_kind: ResourceKind,
    target_id: Option<&str>,
) -> bool {
    match scope {
        Scope::Global => true,
        Scope::Project { project_id } => {
            target_project.is_some_and(|tp| glob_matches(project_id, tp))
        }
        Scope::Resource {
            resource_kind,
            resource_id,
        } => {
            let kind_ok = *resource_kind == ResourceKind::Any || *resource_kind == target_kind;
            if !kind_ok {
                return false;
            }
            match target_id {
                Some(tid) => glob_matches(resource_id, tid),
                None => resource_id == "*",
            }
        }
    }
}

/// True if `child` scope never exceeds `parent` scope (used to prevent delegation escalation).
pub fn scope_is_subset(child: &Scope, parent: &Scope) -> bool {
    match (parent, child) {
        (Scope::Global, _) => true,
        (
            Scope::Project { project_id: pp },
            Scope::Project { project_id: cp },
        ) => glob_matches(pp, cp),
        (
            Scope::Resource {
                resource_kind: pk,
                resource_id: pr,
            },
            Scope::Resource {
                resource_kind: ck,
                resource_id: cr,
            },
        ) => (*pk == ResourceKind::Any || pk == ck) && glob_matches(pr, cr),
        _ => false,
    }
}
