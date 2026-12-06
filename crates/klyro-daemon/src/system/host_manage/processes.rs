use crate::system::TaskHub;
use serde::Serialize;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct HostProcessInfo {
    pub pid: i32,
    pub ppid: i32,
    pub user: String,
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub rss_bytes: u64,
    pub state: String,
    pub elapsed: String,
    pub name: String,
    pub command: String,
}

pub fn parse_ps_output(raw: &str) -> Vec<HostProcessInfo> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(pid) = parts.next().and_then(|s| s.parse::<i32>().ok()) else {
            continue;
        };
        let ppid = parts
            .next()
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0);
        let user = parts.next().unwrap_or("?").to_string();
        let cpu_pct = parts
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0);
        let mem_pct = parts
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0);
        let rss_kib = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let state = parts.next().unwrap_or("?").to_string();
        let elapsed = parts.next().unwrap_or("00:00").to_string();
        let name = parts.next().unwrap_or("?").to_string();
        let command = parts.collect::<Vec<_>>().join(" ");
        out.push(HostProcessInfo {
            pid,
            ppid,
            user,
            cpu_pct,
            mem_pct,
            rss_bytes: rss_kib.saturating_mul(1024),
            state,
            elapsed,
            name,
            command,
        });
    }
    out
}

pub async fn list_host_processes() -> Result<Vec<HostProcessInfo>, String> {
    let out = Command::new("ps")
        .args([
            "-eo",
            "pid,ppid,user:24,pcpu,pmem,rss,stat,etime,comm,args",
            "--sort=-pcpu",
            "--no-headers",
        ])
        .output()
        .await
        .map_err(|e| format!("ps unavailable: {e}"))?;
    let mut list = parse_ps_output(&String::from_utf8_lossy(&out.stdout));
    list.truncate(100);
    Ok(list)
}

pub fn signal_host_process(tasks: &TaskHub, pid: i32, sig_name: &str) -> Result<String, String> {
    if pid <= 1 {
        return Err("refusing to signal PID 1 or invalid PID".into());
    }
    if pid == std::process::id() as i32 {
        return Err("refusing to signal klyrod itself".into());
    }
    let sig = match sig_name.to_ascii_uppercase().as_str() {
        "TERM" | "SIGTERM" => libc::SIGTERM,
        "KILL" | "SIGKILL" => libc::SIGKILL,
        "HUP" | "SIGHUP" => libc::SIGHUP,
        _ => {
            return Err(format!(
                "unsupported signal '{sig_name}' (expected TERM, KILL, or HUP)"
            ));
        }
    };

    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid, sig) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!("failed to send SIG{sig_name} to PID {pid}: {err}"));
        }
    }

    let msg = format!("Sent SIG{} to PID {pid}", sig_name.to_ascii_uppercase());
    tasks.record_instant(
        "host.process",
        format!("Signal PID {pid}"),
        format!("pid:{pid}"),
        true,
        &msg,
    );
    Ok(msg)
}

pub fn trigger_host_power(tasks: &TaskHub, action: &str) -> Result<String, String> {
    let subcmd = match action {
        "reboot" => "reboot",
        "poweroff" | "shutdown" => "poweroff",
        _ => {
            return Err(format!(
                "invalid power action '{action}' (expected reboot or poweroff)"
            ));
        }
    };

    let msg = if subcmd == "reboot" {
        "Scheduled host reboot in 2 seconds".to_string()
    } else {
        "Scheduled host poweroff in 2 seconds".to_string()
    };

    tasks.record_instant(
        "host.power",
        format!("Host {subcmd}"),
        "host",
        true,
        &msg,
    );

    let cmd = subcmd.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = Command::new("systemctl").arg(&cmd).output().await;
    });

    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_rows() {
        let raw = "  1234     1 root                     12.5  3.1  512000 Ssl   02:14:05 klyrod /usr/bin/klyrod --http-addr 127.0.0.1:8080\n";
        let list = parse_ps_output(raw);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].pid, 1234);
        assert_eq!(list[0].user, "root");
        assert_eq!(list[0].rss_bytes, 512_000 * 1024);
        assert_eq!(list[0].name, "klyrod");
        assert!(list[0].command.contains("--http-addr"));
    }
}
