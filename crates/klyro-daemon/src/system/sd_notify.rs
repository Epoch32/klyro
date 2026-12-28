//! Minimal zero-dependency `sd_notify(3)` client for systemd readiness and watchdog pings.

use std::os::unix::net::UnixDatagram;
use std::time::Duration;

/// Sends a notification payload directly to the given `NOTIFY_SOCKET` address.
/// Supports both filesystem Unix paths and Linux abstract namespace sockets (`@name`).
pub fn notify_to(socket_addr: &str, state: &str) -> bool {
    let trimmed = socket_addr.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(sock) = UnixDatagram::unbound() else {
        return false;
    };
    if let Some(name) = trimmed.strip_prefix('@') {
        #[cfg(target_os = "linux")]
        {
            use std::os::linux::net::SocketAddrExt;
            use std::os::unix::net::SocketAddr;
            let Ok(addr) = SocketAddr::from_abstract_name(name.as_bytes()) else {
                return false;
            };
            sock.send_to_addr(state.as_bytes(), &addr).is_ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = name;
            false
        }
    } else {
        sock.send_to(state.as_bytes(), trimmed).is_ok()
    }
}

/// Sends a notification payload to `$NOTIFY_SOCKET` when supervised by systemd.
pub fn notify(state: &str) -> bool {
    let Ok(addr) = std::env::var("NOTIFY_SOCKET") else {
        return false;
    };
    notify_to(&addr, state)
}

pub fn notify_ready() -> bool {
    notify("READY=1")
}

pub fn notify_stopping() -> bool {
    notify("STOPPING=1")
}

pub fn notify_watchdog() -> bool {
    notify("WATCHDOG=1")
}

/// Parses `WATCHDOG_USEC` and optional `WATCHDOG_PID` into a safe heartbeat interval (half the timeout).
pub fn parse_watchdog_interval(
    usec_raw: Option<&str>,
    pid_raw: Option<&str>,
    my_pid: u32,
) -> Option<Duration> {
    if let Some(pid_str) = pid_raw.map(str::trim).filter(|s| !s.is_empty()) {
        let target_pid = pid_str.parse::<u32>().ok()?;
        if target_pid != my_pid {
            return None;
        }
    }
    let usec = usec_raw?.trim().parse::<u64>().ok()?;
    if usec == 0 {
        return None;
    }
    Some(Duration::from_micros(usec / 2).max(Duration::from_secs(1)))
}

/// Spawns a lightweight background task that sends `WATCHDOG=1` when `WATCHDOG_USEC` is configured.
pub fn spawn_watchdog_task() {
    let usec = std::env::var("WATCHDOG_USEC").ok();
    let pid = std::env::var("WATCHDOG_PID").ok();
    let Some(interval) = parse_watchdog_interval(usec.as_deref(), pid.as_deref(), std::process::id())
    else {
        return;
    };
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            notify_watchdog();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_watchdog_interval_and_pid() {
        assert_eq!(
            parse_watchdog_interval(Some("30000000"), Some("42"), 42),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            parse_watchdog_interval(Some("30000000"), Some("99"), 42),
            None
        );
        assert_eq!(
            parse_watchdog_interval(Some("500000"), None, 42),
            Some(Duration::from_secs(1))
        );
        assert_eq!(parse_watchdog_interval(Some("0"), None, 42), None);
        assert_eq!(parse_watchdog_interval(None, None, 42), None);
    }

    #[test]
    fn sends_ready_datagram_to_unix_socket() {
        let dir = std::env::temp_dir().join(format!("klyro-sd-notify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join("notify.sock");
        let listener = UnixDatagram::bind(&sock_path).unwrap();
        listener
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();

        assert!(notify_to(&sock_path.display().to_string(), "READY=1"));
        let mut buf = [0u8; 64];
        let (n, _) = listener.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"READY=1");

        let _ = fs::remove_dir_all(&dir);
    }
}
