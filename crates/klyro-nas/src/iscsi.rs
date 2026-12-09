use klyro_vault::{SealedSecret, Vault};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IscsiTarget {
    pub id: String,
    pub iqn: String,
    #[serde(default = "default_fileio")]
    pub backstore_kind: String,
    pub backing_path: String,
    #[serde(default = "default_size_gb")]
    pub size_gb: u64,
    #[serde(default = "default_portal_ip")]
    pub portal_ip: String,
    #[serde(default = "default_portal_port")]
    pub portal_port: u16,
    #[serde(default)]
    pub allowed_initiators: Vec<String>,
    #[serde(default)]
    pub chap_enabled: bool,
    #[serde(default)]
    pub chap_user: String,
    #[serde(default)]
    pub chap_password_sealed: Option<SealedSecret>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
}

fn default_fileio() -> String {
    "fileio".to_string()
}

fn default_size_gb() -> u64 {
    50
}

fn default_portal_ip() -> String {
    "0.0.0.0".to_string()
}

fn default_portal_port() -> u16 {
    3260
}


#[derive(Debug, Clone, Deserialize)]
pub struct UpsertIscsiTargetRequest {
    pub id: String,
    #[serde(default)]
    pub iqn: String,
    #[serde(default = "default_fileio")]
    pub backstore_kind: String,
    #[serde(default)]
    pub backing_path: String,
    #[serde(default = "default_size_gb")]
    pub size_gb: u64,
    #[serde(default = "default_portal_ip")]
    pub portal_ip: String,
    #[serde(default = "default_portal_port")]
    pub portal_port: u16,
    #[serde(default)]
    pub allowed_initiators: Vec<String>,
    #[serde(default)]
    pub chap_enabled: bool,
    #[serde(default)]
    pub chap_user: String,
    #[serde(default)]
    pub chap_password: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IscsiTargetView {
    pub id: String,
    pub iqn: String,
    pub backstore_kind: String,
    pub backing_path: String,
    pub size_gb: u64,
    pub portal_ip: String,
    pub portal_port: u16,
    pub allowed_initiators: Vec<String>,
    pub chap_enabled: bool,
    pub chap_user: String,
    pub read_only: bool,
    pub enabled: bool,
    pub active_in_kernel: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IscsiOverview {
    pub targetcli_installed: bool,
    pub targets: Vec<IscsiTargetView>,
}

pub fn validate_target_id(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 36
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("target id must be 1-36 lowercase chars [a-z0-9_-]".into());
    }
    Ok(s)
}

pub fn validate_iqn(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if !s.starts_with("iqn.")
        || s.len() < 12
        || s.len() > 128
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'_'))
    {
        return Err(format!(
            "invalid IQN '{s}' (expected format like iqn.2026-01.org.klyro:san01)"
        ));
    }
    Ok(s)
}

fn validate_backing_path(raw: &str) -> Result<String, String> {
    let p = raw.trim();
    if !p.starts_with('/')
        || p.contains("..")
        || !p
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.'))
    {
        return Err(format!("invalid backing path '{p}'"));
    }
    Ok(p.to_string())
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("nas_iscsi.json")
}

fn load_targets(data_dir: &Path) -> Vec<IscsiTarget> {
    klyro_core::util::load_json_or_default(&store_path(data_dir))
}

fn save_targets(data_dir: &Path, list: &[IscsiTarget]) -> Result<(), String> {
    klyro_core::util::save_json_atomic(&store_path(data_dir), &list, None)
}

fn targetcli_present() -> bool {
    klyro_host_ops::host::binary_exists("targetcli")
}

fn is_active_in_lio(iqn: &str) -> bool {
    Path::new("/sys/kernel/config/target/iscsi").join(iqn).is_dir()
}

pub fn inspect_iscsi_overview(data_dir: &Path) -> IscsiOverview {
    let targets = load_targets(data_dir)
        .into_iter()
        .map(|t| IscsiTargetView {
            active_in_kernel: is_active_in_lio(&t.iqn),
            id: t.id,
            iqn: t.iqn,
            backstore_kind: t.backstore_kind,
            backing_path: t.backing_path,
            size_gb: t.size_gb,
            portal_ip: t.portal_ip,
            portal_port: t.portal_port,
            allowed_initiators: t.allowed_initiators,
            chap_enabled: t.chap_enabled,
            chap_user: t.chap_user,
            read_only: t.read_only,
            enabled: t.enabled,
        })
        .collect();
    IscsiOverview {
        targetcli_installed: targetcli_present(),
        targets,
    }
}

pub fn plan_targetcli_commands(target: &IscsiTarget, chap_secret: Option<&str>) -> Vec<Vec<String>> {
    let bs_name = format!("klyro_{}", target.id);
    let bs_path = if target.backstore_kind == "block" {
        format!("/backstores/block/{bs_name}")
    } else {
        format!("/backstores/fileio/{bs_name}")
    };
    let mut cmds: Vec<Vec<String>> = Vec::new();
    if target.backstore_kind == "block" {
        cmds.push(vec![
            "/backstores/block".into(),
            "create".into(),
            format!("name={bs_name}"),
            format!("dev={}", target.backing_path),
            format!("readonly={}", if target.read_only { "true" } else { "false" }),
        ]);
    } else {
        cmds.push(vec![
            "/backstores/fileio".into(),
            "create".into(),
            format!("name={bs_name}"),
            format!("file_or_dev={}", target.backing_path),
            format!("size={}G", target.size_gb.max(1)),
            "sparse=true".into(),
        ]);
    }
    cmds.push(vec!["/iscsi".into(), "create".into(), target.iqn.clone()]);
    let tpg = format!("/iscsi/{}/tpg1", target.iqn);
    cmds.push(vec![format!("{tpg}/luns"), "create".into(), bs_path]);
    if target.portal_ip != "0.0.0.0" || target.portal_port != 3260 {
        cmds.push(vec![
            format!("{tpg}/portals"),
            "create".into(),
            target.portal_ip.clone(),
            target.portal_port.to_string(),
        ]);
    }

    if target.allowed_initiators.is_empty() {
        cmds.push(vec![
            tpg.clone(),
            "set".into(),
            "attribute".into(),
            "generate_node_acls=1".into(),
            format!(
                "demo_mode_write_protect={}",
                if target.read_only { 1 } else { 0 }
            ),
            format!("authentication={}", if target.chap_enabled { 1 } else { 0 }),
        ]);
    } else {
        cmds.push(vec![
            tpg.clone(),
            "set".into(),
            "attribute".into(),
            "generate_node_acls=0".into(),
            format!("authentication={}", if target.chap_enabled { 1 } else { 0 }),
        ]);
        for init in &target.allowed_initiators {
            cmds.push(vec![format!("{tpg}/acls"), "create".into(), init.clone()]);
            if target.chap_enabled
                && !target.chap_user.is_empty()
                && let Some(pw) = chap_secret
            {
                cmds.push(vec![
                    format!("{tpg}/acls/{init}"),
                    "set".into(),
                    "auth".into(),
                    format!("userid={}", target.chap_user),
                    format!("password={pw}"),
                ]);
            }
        }
    }
    cmds.push(vec!["saveconfig".into()]);
    cmds
}

async fn apply_single_target(vault: &Vault, target: &IscsiTarget) -> Result<(), String> {
    if !targetcli_present() {
        return Err("targetcli-fb is not installed".into());
    }
    if target.backstore_kind == "fileio"
        && let Some(parent) = Path::new(&target.backing_path).parent()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    let chap_secret = if target.chap_enabled {
        target
            .chap_password_sealed
            .as_ref()
            .and_then(|s| vault.unseal(&format!("nas/iscsi/{}", target.id), s).ok())
            .and_then(|b| String::from_utf8(b).ok())
    } else {
        None
    };

    // Execute all targetcli commands in a single Python process over stdin so we avoid
    // 6-10 Python startups per target and keep CHAP passwords out of argv/`ps`.
    let mut script = String::new();
    for args in plan_targetcli_commands(target, chap_secret.as_deref()) {
        script.push_str(&args.join(" "));
        script.push('\n');
    }
    script.push_str("exit\n");

    let mut child = Command::new("targetcli")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("targetcli failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        stdin
            .write_all(script.as_bytes())
            .await
            .map_err(|e| format!("targetcli stdin failed: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("targetcli wait failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let fatal_lines: Vec<&str> = stderr
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.to_ascii_lowercase().contains("already exists"))
            .collect();
        if !fatal_lines.is_empty() {
            return Err(fatal_lines.join("; "));
        }
    }
    Ok(())
}

pub async fn upsert_iscsi_target(
    data_dir: &Path,
    vault: &Vault,
    req: UpsertIscsiTargetRequest,
) -> Result<(IscsiTargetView, String), String> {
    let id = validate_target_id(&req.id)?;
    let iqn = if req.iqn.trim().is_empty() {
        format!("iqn.2026-01.org.klyro:{id}")
    } else {
        validate_iqn(&req.iqn)?
    };
    let kind = match req.backstore_kind.trim().to_ascii_lowercase().as_str() {
        "block" => "block".to_string(),
        "fileio" => "fileio".to_string(),
        other => return Err(format!("invalid backstore_kind '{other}' (block or fileio)")),
    };
    let backing_path = if req.backing_path.trim().is_empty() {
        if kind == "block" {
            return Err("backing_path (e.g. /dev/zvol/tank/lun0) is required for block backstore".into());
        }
        data_dir
            .join("iscsi")
            .join(format!("{id}.img"))
            .to_string_lossy()
            .to_string()
    } else {
        validate_backing_path(&req.backing_path)?
    };

    let mut clean_inits = Vec::new();
    for init in &req.allowed_initiators {
        if !init.trim().is_empty() {
            clean_inits.push(validate_iqn(init)?);
        }
    }

    let mut list = load_targets(data_dir);
    let prev_sealed = list
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.chap_password_sealed.clone());
    let chap_password_sealed = if req.chap_enabled {
        if !req.chap_password.is_empty() {
            Some(
                vault
                    .seal(&format!("nas/iscsi/{id}"), req.chap_password.as_bytes())
                    .map_err(|e| format!("Vault seal failed: {e}"))?,
            )
        } else {
            prev_sealed
        }
    } else {
        None
    };

    let target = IscsiTarget {
        id: id.clone(),
        iqn: iqn.clone(),
        backstore_kind: kind,
        backing_path,
        size_gb: req.size_gb.max(1),
        portal_ip: if req.portal_ip.trim().is_empty() {
            "0.0.0.0".into()
        } else {
            req.portal_ip.trim().to_string()
        },
        portal_port: if req.portal_port == 0 { 3260 } else { req.portal_port },
        allowed_initiators: clean_inits,
        chap_enabled: req.chap_enabled,
        chap_user: req.chap_user.trim().to_string(),
        chap_password_sealed,
        read_only: req.read_only,
        enabled: req.enabled,
    };

    if let Some(pos) = list.iter().position(|t| t.id == id) {
        list[pos] = target.clone();
    } else {
        list.push(target.clone());
    }
    save_targets(data_dir, &list)?;

    let msg = if target.enabled && targetcli_present() {
        match apply_single_target(vault, &target).await {
            Ok(()) => format!("Applied iSCSI target '{iqn}' in LIO kernel target"),
            Err(e) => format!("Saved target '{iqn}'; LIO apply warning: {e}"),
        }
    } else {
        format!("Saved iSCSI target '{iqn}' (install targetcli-fb to activate)")
    };

    let view = IscsiTargetView {
        active_in_kernel: is_active_in_lio(&target.iqn),
        id: target.id,
        iqn: target.iqn,
        backstore_kind: target.backstore_kind,
        backing_path: target.backing_path,
        size_gb: target.size_gb,
        portal_ip: target.portal_ip,
        portal_port: target.portal_port,
        allowed_initiators: target.allowed_initiators,
        chap_enabled: target.chap_enabled,
        chap_user: target.chap_user,
        read_only: target.read_only,
        enabled: target.enabled,
    };
    Ok((view, msg))
}

pub async fn delete_iscsi_target(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid = validate_target_id(id)?;
    let mut list = load_targets(data_dir);
    let Some(pos) = list.iter().position(|t| t.id == valid) else {
        return Err(format!("iSCSI target '{valid}' not found"));
    };
    let target = list.remove(pos);
    if targetcli_present() {
        let _ = Command::new("targetcli")
            .args(["/iscsi", "delete", &target.iqn])
            .output()
            .await;
        let bs = format!("/backstores/{}", target.backstore_kind);
        let _ = Command::new("targetcli")
            .args([&bs, "delete", &format!("klyro_{}", target.id)])
            .output()
            .await;
        let _ = Command::new("targetcli").arg("saveconfig").output().await;
    }
    save_targets(data_dir, &list)?;
    Ok(format!("Removed iSCSI target '{}'", target.iqn))
}

pub async fn apply_all_iscsi_targets(data_dir: &Path, vault: &Vault) -> Result<String, String> {
    if !targetcli_present() {
        return Err("targetcli-fb is not installed".into());
    }
    let list = load_targets(data_dir);
    let mut count = 0usize;
    for t in list.iter().filter(|t| t.enabled) {
        apply_single_target(vault, t).await?;
        count += 1;
    }
    Ok(format!("Applied {count} iSCSI SAN target(s) to LIO"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_targetcli_block_and_chap_commands() {
        let target = IscsiTarget {
            id: "proxmox01".into(),
            iqn: "iqn.2026-01.org.klyro:proxmox01".into(),
            backstore_kind: "block".into(),
            backing_path: "/dev/zvol/tank/proxmox01".into(),
            size_gb: 200,
            portal_ip: "0.0.0.0".into(),
            portal_port: 3260,
            allowed_initiators: vec!["iqn.1993-08.org.debian:01:node2".into()],
            chap_enabled: true,
            chap_user: "sanuser".into(),
            chap_password_sealed: None,
            read_only: false,
            enabled: true,
        };
        let cmds = plan_targetcli_commands(&target, Some("s3cr3tpass"));
        assert!(cmds.iter().any(|c| c[0] == "/backstores/block" && c.contains(&"dev=/dev/zvol/tank/proxmox01".to_string())));
        assert!(cmds.iter().any(|c| c.contains(&"userid=sanuser".to_string())));
        assert_eq!(cmds.last().unwrap(), &vec!["saveconfig".to_string()]);
        assert!(validate_iqn("bad-iqn").is_err());
    }
}
