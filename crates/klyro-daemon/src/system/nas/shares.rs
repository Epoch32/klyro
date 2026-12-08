use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NasShare {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub smb_enabled: bool,
    #[serde(default)]
    pub smb_guest_ok: bool,
    #[serde(default)]
    pub smb_read_only: bool,
    #[serde(default)]
    pub smb_time_machine: bool,
    #[serde(default)]
    pub smb_valid_users: Vec<String>,
    #[serde(default)]
    pub nfs_enabled: bool,
    #[serde(default)]
    pub nfs_allowed_cidrs: Vec<String>,
    #[serde(default)]
    pub nfs_read_only: bool,
    #[serde(default = "default_true")]
    pub nfs_root_squash: bool,
    #[serde(default)]
    pub webdav_enabled: bool,
    #[serde(default)]
    pub webdav_read_only: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct SmbSessionInfo {
    pub pid: String,
    pub username: String,
    pub machine: String,
    pub ip: String,
    pub protocol: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SharesOverview {
    pub samba_installed: bool,
    pub nfs_installed: bool,
    pub shares: Vec<NasShare>,
    pub smb_users: Vec<String>,
    pub sessions: Vec<SmbSessionInfo>,
}

pub fn validate_share_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 40
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("share id must be 1-40 chars of [a-zA-Z0-9_-]".into());
    }
    Ok(s.to_string())
}

pub fn validate_share_path(raw: &str) -> Result<String, String> {
    let p = raw.trim();
    if !p.starts_with('/')
        || p == "/"
        || p.contains("..")
        || p.contains('\n')
        || p.contains('\r')
        || p.contains(';')
    {
        return Err(format!("invalid share path '{p}'"));
    }
    let blocked = ["/etc", "/proc", "/sys", "/dev", "/boot", "/root", "/usr", "/bin", "/sbin"];
    if blocked.iter().any(|b| p == *b || p.starts_with(&format!("{b}/"))) {
        return Err(format!("refusing to share system directory '{p}'"));
    }
    Ok(p.trim_end_matches('/').to_string())
}

pub fn validate_username(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    if u.is_empty()
        || u.len() > 32
        || !u
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        || u == "root"
    {
        return Err("username must be 1-32 chars of [a-zA-Z0-9_.-] and not 'root'".into());
    }
    Ok(u.to_string())
}

pub fn validate_cidr_or_host(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'/' | b'-' | b'*'))
    {
        return Err(format!("invalid NFS client spec '{s}'"));
    }
    Ok(s.to_string())
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("nas_shares.json")
}

pub fn load_shares(data_dir: &Path) -> Vec<NasShare> {
    let Ok(raw) = std::fs::read_to_string(store_path(data_dir)) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_shares(data_dir: &Path, shares: &[NasShare]) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(shares).map_err(|e| e.to_string())?;
    std::fs::write(store_path(data_dir), json).map_err(|e| e.to_string())
}

pub fn render_smb_shares_conf(shares: &[NasShare]) -> String {
    let mut lines = vec![
        "# Managed by Klyro NAS — included from /etc/samba/smb.conf".to_string(),
        String::new(),
    ];
    for s in shares.iter().filter(|s| s.enabled && s.smb_enabled) {
        lines.push(format!("[{}]", s.id));
        if !s.comment.trim().is_empty() {
            lines.push(format!("   comment = {}", s.comment.replace('\n', " ")));
        }
        lines.push(format!("   path = {}", s.path));
        lines.push("   browseable = yes".into());
        lines.push(format!(
            "   read only = {}",
            if s.smb_read_only { "yes" } else { "no" }
        ));
        lines.push(format!(
            "   guest ok = {}",
            if s.smb_guest_ok { "yes" } else { "no" }
        ));
        if !s.smb_valid_users.is_empty() {
            lines.push(format!("   valid users = {}", s.smb_valid_users.join(" ")));
        }
        lines.push("   create mask = 0664".into());
        lines.push("   directory mask = 0775".into());
        if s.smb_time_machine {
            lines.push("   vfs objects = catia fruit streams_xattr".into());
            lines.push("   fruit:metadata = stream".into());
            lines.push("   fruit:model = MacSamba".into());
            lines.push("   fruit:time machine = yes".into());
        }
        lines.push(String::new());
    }
    lines.join("\n")
}

pub fn render_nfs_exports(shares: &[NasShare]) -> String {
    let mut lines = vec![
        "# Managed by Klyro NAS — /etc/exports.d/klyro.exports".to_string(),
    ];
    for s in shares.iter().filter(|s| s.enabled && s.nfs_enabled) {
        let mode = if s.nfs_read_only { "ro" } else { "rw" };
        let squash = if s.nfs_root_squash {
            "root_squash"
        } else {
            "no_root_squash"
        };
        let opts = format!("({mode},sync,no_subtree_check,{squash})");
        let cidrs = if s.nfs_allowed_cidrs.is_empty() {
            vec!["10.0.0.0/8".to_string(), "192.168.0.0/16".to_string()]
        } else {
            s.nfs_allowed_cidrs.clone()
        };
        let clients: Vec<String> = cidrs.into_iter().map(|c| format!("{c}{opts}")).collect();
        lines.push(format!("\"{}\" {}", s.path, clients.join(" ")));
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn parse_smbstatus_brief(stdout: &str) -> Vec<SmbSessionInfo> {
    let mut sessions = Vec::new();
    let mut in_table = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("---") {
            in_table = true;
            continue;
        }
        if !in_table || trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() >= 5 && cols[0].chars().all(|c| c.is_ascii_digit()) {
            sessions.push(SmbSessionInfo {
                pid: cols[0].to_string(),
                username: cols[1].to_string(),
                machine: cols[3].to_string(),
                ip: cols[4].to_string(),
                protocol: cols.get(5).copied().unwrap_or("SMB3").to_string(),
            });
        }
    }
    sessions
}

fn bin_present(paths: &[&str]) -> bool {
    paths.iter().any(|p| Path::new(p).exists())
}

pub async fn list_smb_users() -> Vec<String> {
    let Ok(out) = Command::new("pdbedit").arg("-L").output().await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split(':').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

pub async fn list_smb_sessions() -> Vec<SmbSessionInfo> {
    let Ok(out) = Command::new("smbstatus").arg("-b").output().await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_smbstatus_brief(&String::from_utf8_lossy(&out.stdout))
}

pub async fn inspect_shares_overview(data_dir: &Path) -> SharesOverview {
    let samba_installed = bin_present(&["/usr/sbin/smbd", "/sbin/smbd"]);
    let nfs_installed = bin_present(&["/usr/sbin/exportfs", "/sbin/exportfs"]);
    let smb_users = if samba_installed {
        list_smb_users().await
    } else {
        Vec::new()
    };
    let sessions = if samba_installed {
        list_smb_sessions().await
    } else {
        Vec::new()
    };
    SharesOverview {
        samba_installed,
        nfs_installed,
        shares: load_shares(data_dir),
        smb_users,
        sessions,
    }
}

pub async fn apply_nas_share_configs(shares: &[NasShare]) -> Result<String, String> {
    let mut notes = Vec::new();

    // Ensure backing directories exist
    for s in shares.iter().filter(|s| s.enabled) {
        let _ = std::fs::create_dir_all(&s.path);
    }

    // 1. Samba config
    if bin_present(&["/usr/sbin/smbd", "/sbin/smbd"]) {
        let smb_conf = render_smb_shares_conf(shares);
        let _ = std::fs::create_dir_all("/etc/samba");
        std::fs::write("/etc/samba/klyro-shares.conf", smb_conf)
            .map_err(|e| format!("failed to write /etc/samba/klyro-shares.conf: {e}"))?;
        let main_path = Path::new("/etc/samba/smb.conf");
        let existing = std::fs::read_to_string(main_path).unwrap_or_default();
        let include_line = "include = /etc/samba/klyro-shares.conf";
        if !existing.contains(include_line) {
            let mut updated = existing;
            if !updated.ends_with('\n') && !updated.is_empty() {
                updated.push('\n');
            }
            updated.push_str("\n# Klyro NAS managed shares\n");
            updated.push_str(include_line);
            updated.push('\n');
            let _ = std::fs::write(main_path, updated);
        }
        let _ = Command::new("smbcontrol").args(["all", "reload-config"]).output().await;
        let _ = Command::new("systemctl").args(["reload-or-restart", "smbd"]).output().await;
        notes.push("Samba reloaded");
    }

    // 2. NFS exports
    if bin_present(&["/usr/sbin/exportfs", "/sbin/exportfs"]) {
        let exports = render_nfs_exports(shares);
        let _ = std::fs::create_dir_all("/etc/exports.d");
        std::fs::write("/etc/exports.d/klyro.exports", exports)
            .map_err(|e| format!("failed to write /etc/exports.d/klyro.exports: {e}"))?;
        let out = Command::new("exportfs").arg("-ra").output().await;
        if let Ok(o) = out && !o.status.success() {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return Err(format!("exportfs -ra failed: {err}"));
        }
        notes.push("NFS exports applied");
    }

    if notes.is_empty() {
        Ok("Saved NAS share configuration (install Samba or NFS to activate network daemons)".into())
    } else {
        Ok(notes.join(" & "))
    }
}

pub async fn upsert_nas_share(data_dir: &Path, mut share: NasShare) -> Result<(NasShare, String), String> {
    share.id = validate_share_id(&share.id)?;
    share.name = if share.name.trim().is_empty() {
        share.id.clone()
    } else {
        share.name.trim().to_string()
    };
    share.path = validate_share_path(&share.path)?;
    let mut clean_users = Vec::new();
    for u in &share.smb_valid_users {
        if !u.trim().is_empty() {
            clean_users.push(validate_username(u)?);
        }
    }
    share.smb_valid_users = clean_users;
    let mut clean_cidrs = Vec::new();
    for c in &share.nfs_allowed_cidrs {
        if !c.trim().is_empty() {
            clean_cidrs.push(validate_cidr_or_host(c)?);
        }
    }
    share.nfs_allowed_cidrs = clean_cidrs;

    let mut shares = load_shares(data_dir);
    if let Some(pos) = shares.iter().position(|s| s.id == share.id) {
        shares[pos] = share.clone();
    } else {
        shares.push(share.clone());
    }
    save_shares(data_dir, &shares)?;
    let status = apply_nas_share_configs(&shares)
        .await
        .unwrap_or_else(|e| format!("Saved share; daemon reload warning: {e}"));
    Ok((share, status))
}

pub async fn delete_nas_share(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid_id = validate_share_id(id)?;
    let mut shares = load_shares(data_dir);
    let before = shares.len();
    shares.retain(|s| s.id != valid_id);
    if shares.len() == before {
        return Err(format!("share '{valid_id}' not found"));
    }
    save_shares(data_dir, &shares)?;
    let _ = apply_nas_share_configs(&shares).await;
    Ok(format!("Removed NAS share '{valid_id}'"))
}

pub async fn upsert_smb_user(username: &str, password: &str) -> Result<String, String> {
    let user = validate_username(username)?;
    if password.len() < 6 {
        return Err("SMB password must be at least 6 characters".into());
    }
    // Create local system user (no shell login) if absent
    let check = Command::new("id").arg(&user).output().await;
    if !matches!(check, Ok(o) if o.status.success()) {
        let add = Command::new("useradd")
            .args(["-M", "-s", "/usr/sbin/nologin", &user])
            .output()
            .await
            .map_err(|e| format!("failed to run useradd: {e}"))?;
        if !add.status.success() {
            return Err(String::from_utf8_lossy(&add.stderr).trim().to_string());
        }
    }
    let mut child = Command::new("smbpasswd")
        .args(["-s", "-a", &user])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run smbpasswd: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let payload = format!("{password}\n{password}\n");
        stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| format!("smbpasswd stdin failed: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("smbpasswd wait failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Configured SMB account '{user}'"))
}

pub async fn delete_smb_user(username: &str) -> Result<String, String> {
    let user = validate_username(username)?;
    let out = Command::new("smbpasswd")
        .args(["-x", &user])
        .output()
        .await
        .map_err(|e| format!("smbpasswd failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Removed SMB account '{user}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_smb_and_nfs_configs_and_parses_sessions() {
        let share = NasShare {
            id: "backups".into(),
            name: "Backups".into(),
            path: "/srv/backups".into(),
            comment: "Time Machine & backups".into(),
            enabled: true,
            smb_enabled: true,
            smb_guest_ok: false,
            smb_read_only: false,
            smb_time_machine: true,
            smb_valid_users: vec!["hazel".into()],
            nfs_enabled: true,
            nfs_allowed_cidrs: vec!["10.20.0.0/16".into()],
            nfs_read_only: false,
            nfs_root_squash: true,
            webdav_enabled: true,
            webdav_read_only: false,
        };
        let smb = render_smb_shares_conf(std::slice::from_ref(&share));
        assert!(smb.contains("[backups]"));
        assert!(smb.contains("fruit:time machine = yes"));
        assert!(smb.contains("valid users = hazel"));

        let nfs = render_nfs_exports(&[share]);
        assert!(nfs.contains("\"/srv/backups\" 10.20.0.0/16(rw,sync,no_subtree_check,root_squash)"));

        let brief = "PID     Username     Group        Machine                                   Protocol Version\n-------------------------------------------------------------------------\n4120    hazel        hazel        10.20.0.44 (ipv4:10.20.0.44:51234)        SMB3_11\n";
        let sess = parse_smbstatus_brief(brief);
        assert_eq!(sess.len(), 1);
        assert_eq!(sess[0].username, "hazel");
        assert!(validate_share_path("/etc/shadow").is_err());
    }
}
