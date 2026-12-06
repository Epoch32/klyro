use super::host::binary_exists;
use super::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConsoleEvent {
    Output { data: String },
    Exit { code: i32 },
}

#[derive(Debug, Clone, Serialize)]
pub struct ConsoleSessionInfo {
    pub id: String,
    pub target: String,
    pub command: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Deserialize)]
pub struct CreateConsoleRequest {
    #[serde(default = "default_target")]
    pub target: String, // "host" | "workload:<id>"
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
}

fn default_target() -> String {
    "host".into()
}
fn default_cols() -> u16 {
    100
}
fn default_rows() -> u16 {
    28
}

struct PtySession {
    info: ConsoleSessionInfo,
    master_fd: OwnedFd,
    is_pty: bool,
    persistent: bool,
    child: Mutex<Option<Child>>,
    scrollback: Arc<Mutex<String>>,
    tx: broadcast::Sender<ConsoleEvent>,
}

#[derive(Clone)]
pub struct ConsoleManager {
    seq: Arc<AtomicU64>,
    sessions: Arc<RwLock<BTreeMap<String, Arc<PtySession>>>>,
}

impl Default for ConsoleManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ConsoleManager {
    pub fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(1)),
            sessions: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn list(&self) -> Vec<ConsoleSessionInfo> {
        self.sessions
            .read()
            .expect("console sessions read")
            .values()
            .map(|s| s.info.clone())
            .collect()
    }

    /// Attaches a persistent background serial hub to a running VM's UNIX socket (`ttyS0`).
    /// Every byte emitted by UEFI, GRUB, Linux kernel, and guest getty is captured into the
    /// workload log file AND buffered in memory so opening the Console tab at any time replays
    /// the full boot scrollback and streams interactively.
    pub fn attach_vm_serial(
        &self,
        workload_id: &str,
        sock_path: PathBuf,
        log_path: PathBuf,
    ) {
        let session_id = format!("vm-serial-{workload_id}");
        // Remove any stale hub from an earlier boot of this VM
        self.sessions
            .write()
            .expect("console sessions write")
            .remove(&session_id);

        let sessions_ref = self.sessions.clone();
        let wid = workload_id.to_string();
        let sid = session_id.clone();

        std::thread::spawn(move || {
            // Wait up to 3 seconds for Cloud Hypervisor / QEMU to bind the serial UNIX socket.
            let mut connected = None;
            for _ in 0..60 {
                if let Ok(stream) = std::os::unix::net::UnixStream::connect(&sock_path) {
                    connected = Some(stream);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let Some(stream) = connected else {
                return;
            };
            let master_fd: OwnedFd = stream.into();
            let reader_fd = unsafe {
                let dup_raw = libc::fcntl(master_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
                if dup_raw < 0 {
                    return;
                }
                OwnedFd::from_raw_fd(dup_raw)
            };

            let info = ConsoleSessionInfo {
                id: sid.clone(),
                target: format!("workload:{wid}"),
                command: format!("serial ttyS0 ({})", sock_path.display()),
                created_at_ms: now_unix_ms(),
            };
            let (tx, _) = broadcast::channel(512);
            let scrollback = Arc::new(Mutex::new(String::with_capacity(16_384)));

            let session = Arc::new(PtySession {
                info,
                master_fd,
                is_pty: false,
                persistent: true,
                child: Mutex::new(None),
                scrollback: scrollback.clone(),
                tx: tx.clone(),
            });
            sessions_ref
                .write()
                .expect("console sessions write")
                .insert(sid.clone(), session);

            let mut file = std::fs::File::from(reader_fd);
            let mut log_out = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .ok();
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(lf) = log_out.as_mut() {
                            let _ = lf.write_all(&buf[..n]);
                            let _ = lf.flush();
                        }
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        {
                            let mut sb = scrollback.lock().expect("scrollback lock");
                            sb.push_str(&chunk);
                            if sb.len() > 32_768 {
                                let mut safe_cut = sb.len() - 32_768;
                                while safe_cut < sb.len() && !sb.is_char_boundary(safe_cut) {
                                    safe_cut += 1;
                                }
                                sb.drain(..safe_cut);
                            }
                        }
                        let _ = tx.send(ConsoleEvent::Output { data: chunk });
                    }
                }
            }
            let _ = tx.send(ConsoleEvent::Exit { code: 0 });
            sessions_ref
                .write()
                .expect("console sessions write")
                .remove(&sid);
        });
    }

    pub fn detach_vm_serial(&self, workload_id: &str) {
        let session_id = format!("vm-serial-{workload_id}");
        if let Some(s) = self
            .sessions
            .write()
            .expect("console sessions write")
            .remove(&session_id)
        {
            let _ = s.tx.send(ConsoleEvent::Exit { code: 0 });
        }
    }

    pub fn create_session(
        &self,
        target: &str,
        workload_kind: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Result<ConsoleSessionInfo, String> {
        self.create_session_in(target, workload_kind, None, cols, rows)
    }

    pub fn create_session_in(
        &self,
        target: &str,
        workload_kind: Option<&str>,
        vmm_run_dir: Option<&Path>,
        cols: u16,
        rows: u16,
    ) -> Result<ConsoleSessionInfo, String> {
        // For VM workloads, return the persistent live serial hub (which already holds the full
        // UEFI/GRUB/kernel boot scrollback and streams ttyS0 interactively).
        if let (Some(wid), Some("vm")) = (target.strip_prefix("workload:"), workload_kind) {
            let hub_id = format!("vm-serial-{wid}");
            if let Some(existing) = self
                .sessions
                .read()
                .expect("console sessions read")
                .get(&hub_id)
            {
                return Ok(existing.info.clone());
            }
            if let Some(run_dir) = vmm_run_dir {
                let sock_path = run_dir.join(format!("{wid}.serial.sock"));
                if !sock_path.exists() {
                    return Err(format!(
                        "VM '{wid}' is not running or has no serial socket — start or restart it first"
                    ));
                }
                let fallback_log = run_dir.join(format!("{wid}.serial.log"));
                self.attach_vm_serial(wid, sock_path, fallback_log);
                for _ in 0..20 {
                    if let Some(existing) = self
                        .sessions
                        .read()
                        .expect("console sessions read")
                        .get(&hub_id)
                    {
                        return Ok(existing.info.clone());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                return Err(format!("timed out attaching to VM '{wid}' serial console"));
            }
        }

        let (shell_bin, shell_args, cmd_label) = resolve_console_command(target, workload_kind);

        let (master_fd, slave_fd) = open_pty(cols, rows)?;

        let slave_raw = slave_fd.as_raw_fd();
        let mut cmd = Command::new(&shell_bin);
        cmd.args(&shell_args)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("KLYRO_CONSOLE_TARGET", target);

        // Safety: only async-signal-safe syscalls inside pre_exec before exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(slave_raw, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::dup2(slave_raw, 0) < 0
                    || libc::dup2(slave_raw, 1) < 0
                    || libc::dup2(slave_raw, 2) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if slave_raw > 2 {
                    libc::close(slave_raw);
                }
                Ok(())
            });
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn console '{cmd_label}': {e}"))?;
        // Parent drops its handle to slave PTY so EOF works when child exits.
        drop(slave_fd);

        let id = format!("pty-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let info = ConsoleSessionInfo {
            id: id.clone(),
            target: target.to_string(),
            command: cmd_label,
            created_at_ms: now_unix_ms(),
        };

        let (tx, _) = broadcast::channel(256);
        let scrollback = Arc::new(Mutex::new(String::with_capacity(8192)));

        // Duplicate master fd for dedicated blocking reader thread.
        let reader_fd = unsafe {
            let dup_raw = libc::fcntl(master_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
            if dup_raw < 0 {
                return Err(format!(
                    "failed to dup pty fd: {}",
                    std::io::Error::last_os_error()
                ));
            }
            OwnedFd::from_raw_fd(dup_raw)
        };

        let session = Arc::new(PtySession {
            info: info.clone(),
            master_fd,
            is_pty: true,
            persistent: false,
            child: Mutex::new(Some(child)),
            scrollback: scrollback.clone(),
            tx: tx.clone(),
        });

        self.sessions
            .write()
            .expect("console sessions write")
            .insert(id.clone(), session.clone());

        let sessions_ref = self.sessions.clone();
        let sid_clone = id.clone();
        std::thread::spawn(move || {
            let mut file = std::fs::File::from(reader_fd);
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        {
                            let mut sb = scrollback.lock().expect("scrollback lock");
                            sb.push_str(&chunk);
                            if sb.len() > 32_768 {
                                let mut safe_cut = sb.len() - 32_768;
                                while safe_cut < sb.len() && !sb.is_char_boundary(safe_cut) {
                                    safe_cut += 1;
                                }
                                sb.drain(..safe_cut);
                            }
                        }
                        let _ = tx.send(ConsoleEvent::Output { data: chunk });
                    }
                    Err(_) => break,
                }
            }
            let exit_code = session
                .child
                .lock()
                .ok()
                .and_then(|mut c| c.as_mut().and_then(|ch| ch.wait().ok()))
                .and_then(|s| s.code())
                .unwrap_or(0);
            let _ = tx.send(ConsoleEvent::Exit { code: exit_code });
            sessions_ref
                .write()
                .expect("console sessions write")
                .remove(&sid_clone);
        });

        Ok(info)
    }

    pub fn subscribe(&self, id: &str) -> Option<(String, broadcast::Receiver<ConsoleEvent>)> {
        let guard = self.sessions.read().expect("console sessions read");
        let sess = guard.get(id)?;
        let sb = sess.scrollback.lock().expect("scrollback lock").clone();
        Some((sb, sess.tx.subscribe()))
    }

    pub fn write_input(&self, id: &str, data: &str) -> Result<(), String> {
        let guard = self.sessions.read().expect("console sessions read");
        let sess = guard
            .get(id)
            .ok_or_else(|| format!("console session '{id}' not found"))?;
        let raw = sess.master_fd.as_raw_fd();
        let bytes = data.as_bytes();
        let mut written = 0;
        while written < bytes.len() {
            let n = unsafe {
                libc::write(
                    raw,
                    bytes[written..].as_ptr().cast(),
                    bytes.len() - written,
                )
            };
            if n < 0 {
                return Err(format!(
                    "pty write error: {}",
                    std::io::Error::last_os_error()
                ));
            }
            written += n as usize;
        }
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let guard = self.sessions.read().expect("console sessions read");
        let sess = guard
            .get(id)
            .ok_or_else(|| format!("console session '{id}' not found"))?;
        if !sess.is_pty {
            return Ok(());
        }
        set_pty_winsize(sess.master_fd.as_raw_fd(), cols, rows)
    }

    pub fn close(&self, id: &str) -> bool {
        // Persistent VM serial hubs stay alive across browser tab switches/closes.
        if let Some(s) = self.sessions.read().expect("console sessions read").get(id)
            && s.persistent
        {
            return false;
        }
        let sess = self
            .sessions
            .write()
            .expect("console sessions write")
            .remove(id);
        if let Some(s) = sess {
            if let Ok(mut child) = s.child.lock()
                && let Some(ch) = child.as_mut()
            {
                let _ = ch.kill();
            }
            let _ = s.tx.send(ConsoleEvent::Exit { code: 0 });
            true
        } else {
            false
        }
    }
}

fn resolve_console_command(target: &str, workload_kind: Option<&str>) -> (String, Vec<String>, String) {
    if let Some(gid) = target.strip_prefix("game:")
        && binary_exists("ctr")
    {
        let cid = format!("game-{gid}");
        return (
            "ctr".into(),
            vec![
                "-n".into(),
                "klyro".into(),
                "tasks".into(),
                "exec".into(),
                "-t".into(),
                "--exec-id".into(),
                format!("web-{}", now_unix_ms()),
                cid.clone(),
                "/bin/sh".into(),
            ],
            format!("ctr -n klyro tasks exec -t {cid} /bin/sh"),
        );
    }
    if let Some(wid) = target.strip_prefix("workload:") {
        match workload_kind {
            Some("lxc") if binary_exists("lxc-attach") => {
                return (
                    "lxc-attach".into(),
                    vec!["-n".into(), wid.into()],
                    format!("lxc-attach -n {wid}"),
                );
            }
            Some("oci") if binary_exists("ctr") => {
                return (
                    "ctr".into(),
                    vec![
                        "-n".into(),
                        "klyro".into(),
                        "tasks".into(),
                        "exec".into(),
                        "-t".into(),
                        "--exec-id".into(),
                        format!("web-{}", now_unix_ms()),
                        wid.into(),
                        "/bin/sh".into(),
                    ],
                    format!("ctr -n klyro tasks exec -t {wid} /bin/sh"),
                );
            }
            _ => {}
        }
    }

    if Path::new("/bin/bash").exists() {
        ("/bin/bash".into(), vec!["-i".into()], "/bin/bash -i".into())
    } else {
        ("/bin/sh".into(), vec!["-i".into()], "/bin/sh -i".into())
    }
}

fn open_pty(cols: u16, rows: u16) -> Result<(OwnedFd, OwnedFd), String> {
    unsafe {
        let master_raw = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if master_raw < 0 {
            return Err(format!(
                "posix_openpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let master = OwnedFd::from_raw_fd(master_raw);
        if libc::grantpt(master.as_raw_fd()) != 0 {
            return Err(format!("grantpt failed: {}", std::io::Error::last_os_error()));
        }
        if libc::unlockpt(master.as_raw_fd()) != 0 {
            return Err(format!(
                "unlockpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut name_buf = [0 as libc::c_char; 256];
        if libc::ptsname_r(master.as_raw_fd(), name_buf.as_mut_ptr(), name_buf.len()) != 0 {
            return Err(format!(
                "ptsname_r failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let slave_name = CStr::from_ptr(name_buf.as_ptr());
        let slave_raw = libc::open(slave_name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
        if slave_raw < 0 {
            return Err(format!(
                "open slave pty failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let slave = OwnedFd::from_raw_fd(slave_raw);
        let _ = set_pty_winsize(master.as_raw_fd(), cols, rows);
        let _ = std::io::stdout().flush();
        Ok((master, slave))
    }
}

fn set_pty_winsize(fd: i32, cols: u16, rows: u16) -> Result<(), String> {
    let ws = libc::winsize {
        ws_row: rows.max(8),
        ws_col: cols.max(20),
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) };
    if rc < 0 {
        Err(format!(
            "TIOCSWINSZ failed: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}
