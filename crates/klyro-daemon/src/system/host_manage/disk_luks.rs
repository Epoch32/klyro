use super::disk_ops::{
    is_device_or_child_mounted, mkfs_command_args, persist_fstab_entry, validate_block_device,
    validate_filesystem, validate_fs_label, validate_managed_mountpoint,
};
use crate::system::TaskHub;
use klyro_vault::{SealedSecret, Vault};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LuksFormatRequest {
    pub device: String,
    pub mapper_name: String,
    #[serde(default = "default_ext4")]
    pub filesystem: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub passphrase: String,
    #[serde(default = "default_true")]
    pub seal_in_vault: bool,
    #[serde(default)]
    pub mountpoint: String,
    #[serde(default)]
    pub persist_fstab: bool,
}

fn default_ext4() -> String {
    "ext4".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LuksUnlockRequest {
    pub device: String,
    pub mapper_name: String,
    #[serde(default)]
    pub passphrase: String,
    #[serde(default)]
    pub mountpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LuksLockRequest {
    pub mapper_name: String,
    #[serde(default)]
    pub mountpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredLuksRecord {
    device: String,
    mapper_name: String,
    mountpoint: String,
    filesystem: String,
    vault_sealed: bool,
    sealed_key: Option<SealedSecret>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LuksVolumeInfo {
    pub mapper_name: String,
    pub mapper_path: String,
    pub device: String,
    pub unlocked: bool,
    pub vault_sealed: bool,
    pub filesystem: String,
    pub mountpoint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LuksStatusSnapshot {
    pub cryptsetup_installed: bool,
    pub volumes: Vec<LuksVolumeInfo>,
}

pub fn validate_mapper_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("mapper_name must be 1-32 chars of [a-zA-Z0-9_-]".to_string());
    }
    Ok(name.to_string())
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("luks_volumes.json")
}

fn load_store(data_dir: &Path) -> BTreeMap<String, StoredLuksRecord> {
    let Ok(raw) = std::fs::read_to_string(store_path(data_dir)) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_store(data_dir: &Path, map: &BTreeMap<String, StoredLuksRecord>) -> Result<(), String> {
    let path = store_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

fn generate_random_key_hex() -> Result<String, String> {
    let mut buf = [0u8; 32];
    let mut f = std::fs::File::open("/dev/urandom")
        .map_err(|e| format!("failed to open /dev/urandom: {e}"))?;
    f.read_exact(&mut buf)
        .map_err(|e| format!("failed to read random key: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn aad_for(mapper_name: &str) -> String {
    format!("storage/luks/{mapper_name}")
}

fn cryptsetup_present() -> bool {
    ["/sbin/cryptsetup", "/usr/sbin/cryptsetup", "/usr/bin/cryptsetup"]
        .iter()
        .any(|p| Path::new(p).exists())
}

async fn run_cryptsetup_with_stdin(args: &[&str], secret: &[u8]) -> Result<(), String> {
    let mut child = Command::new("cryptsetup")
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run cryptsetup: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(secret)
            .await
            .map_err(|e| format!("failed to pass key to cryptsetup: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("cryptsetup wait failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "cryptsetup exited with error".to_string()
        } else {
            stderr
        });
    }
    Ok(())
}

pub fn list_luks_volumes(data_dir: &Path) -> LuksStatusSnapshot {
    let store = load_store(data_dir);
    let mut volumes = Vec::new();
    for rec in store.values() {
        let mapper_path = format!("/dev/mapper/{}", rec.mapper_name);
        volumes.push(LuksVolumeInfo {
            mapper_name: rec.mapper_name.clone(),
            unlocked: Path::new(&mapper_path).exists(),
            mapper_path,
            device: rec.device.clone(),
            vault_sealed: rec.vault_sealed,
            filesystem: rec.filesystem.clone(),
            mountpoint: rec.mountpoint.clone(),
        });
    }
    LuksStatusSnapshot {
        cryptsetup_installed: cryptsetup_present(),
        volumes,
    }
}

pub async fn spawn_luks_format(
    tasks: TaskHub,
    vault: Arc<Vault>,
    data_dir: PathBuf,
    req: LuksFormatRequest,
) -> Result<String, String> {
    let dev = validate_block_device(&req.device)?;
    let mapper = validate_mapper_name(&req.mapper_name)?;
    let fs = validate_filesystem(&req.filesystem)?;
    let label = validate_fs_label(&req.label)?;
    let mountpoint = validate_managed_mountpoint(&req.mountpoint)?;

    if !Path::new(&dev).exists() {
        return Err(format!("block device '{dev}' not found"));
    }
    if is_device_or_child_mounted(&dev).await? {
        return Err(format!("refusing to encrypt '{dev}': device is mounted"));
    }
    if !req.seal_in_vault && req.passphrase.trim().len() < 8 {
        return Err("passphrase must be at least 8 characters when not sealing in Vault".into());
    }

    let key_material = if req.passphrase.trim().is_empty() {
        generate_random_key_hex()?
    } else {
        req.passphrase.trim().to_string()
    };
    let sealed_key = if req.seal_in_vault {
        Some(
            vault
                .seal(&aad_for(&mapper), key_material.as_bytes())
                .map_err(|e| format!("Vault seal failed: {e}"))?,
        )
    } else {
        None
    };

    let task_id = tasks.start_task(
        "disk.luks.format",
        format!("LUKS2 encrypt {dev} -> /dev/mapper/{mapper}"),
        &dev,
    );
    let tid = task_id.clone();

    tokio::spawn(async move {
        let result: Result<String, String> = async {
            tasks.append_log(&tid, format!("Formatting LUKS2 container on {dev}…"), Some(25));
            run_cryptsetup_with_stdin(
                &[
                    "luksFormat",
                    "--type",
                    "luks2",
                    "--batch-mode",
                    "--key-file",
                    "-",
                    &dev,
                ],
                key_material.as_bytes(),
            )
            .await?;

            tasks.append_log(&tid, format!("Opening /dev/mapper/{mapper}…"), Some(50));
            run_cryptsetup_with_stdin(
                &["open", "--key-file", "-", &dev, &mapper],
                key_material.as_bytes(),
            )
            .await?;

            let mapper_path = format!("/dev/mapper/{mapper}");
            let (mkfs_bin, mkfs_args) = mkfs_command_args(&fs, &label, &mapper_path);
            tasks.append_log(&tid, format!("Formatting inner {fs} filesystem…"), Some(75));
            let out = Command::new(&mkfs_bin)
                .args(&mkfs_args)
                .output()
                .await
                .map_err(|e| format!("failed to run {mkfs_bin}: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }

            if !mountpoint.is_empty() {
                std::fs::create_dir_all(&mountpoint).map_err(|e| e.to_string())?;
                let mout = Command::new("mount")
                    .args([&mapper_path, &mountpoint])
                    .output()
                    .await
                    .map_err(|e| format!("mount failed: {e}"))?;
                if !mout.status.success() {
                    return Err(String::from_utf8_lossy(&mout.stderr).trim().to_string());
                }
                if req.persist_fstab {
                    persist_fstab_entry(&mapper_path, &mountpoint, &fs).await?;
                }
            }

            let mut store = load_store(&data_dir);
            store.insert(
                mapper.clone(),
                StoredLuksRecord {
                    device: dev.clone(),
                    mapper_name: mapper.clone(),
                    mountpoint: mountpoint.clone(),
                    filesystem: fs.clone(),
                    vault_sealed: req.seal_in_vault,
                    sealed_key,
                },
            );
            save_store(&data_dir, &store)?;
            Ok(format!("Encrypted {dev} as LUKS2 /dev/mapper/{mapper} ({fs})"))
        }
        .await;

        match result {
            Ok(msg) => tasks.finish_task(&tid, true, msg),
            Err(err) => tasks.finish_task(&tid, false, err),
        }
    });

    Ok(task_id)
}

pub async fn unlock_luks_volume(
    vault: &Vault,
    data_dir: &Path,
    req: LuksUnlockRequest,
) -> Result<String, String> {
    let mapper = validate_mapper_name(&req.mapper_name)?;
    let store = load_store(data_dir);
    let rec = store.get(&mapper);
    let dev = if req.device.trim().is_empty() {
        rec.map(|r| r.device.clone())
            .ok_or_else(|| format!("unknown LUKS mapping '{mapper}'; provide device path"))?
    } else {
        validate_block_device(&req.device)?
    };
    let secret = if !req.passphrase.trim().is_empty() {
        req.passphrase.trim().as_bytes().to_vec()
    } else if let Some(sealed) = rec.and_then(|r| r.sealed_key.as_ref()) {
        vault
            .unseal(&aad_for(&mapper), sealed)
            .map_err(|e| format!("Vault unseal failed: {e}"))?
    } else {
        return Err("passphrase required (no Vault-sealed key stored for this volume)".into());
    };

    run_cryptsetup_with_stdin(&["open", "--key-file", "-", &dev, &mapper], &secret).await?;
    let mp = if !req.mountpoint.trim().is_empty() {
        validate_managed_mountpoint(&req.mountpoint)?
    } else {
        rec.map(|r| r.mountpoint.clone()).unwrap_or_default()
    };
    if !mp.is_empty() {
        std::fs::create_dir_all(&mp).map_err(|e| e.to_string())?;
        let mapper_path = format!("/dev/mapper/{mapper}");
        let out = Command::new("mount")
            .args([&mapper_path, &mp])
            .output()
            .await
            .map_err(|e| format!("mount failed: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
    }
    Ok(format!("Unlocked /dev/mapper/{mapper}"))
}

pub async fn lock_luks_volume(data_dir: &Path, req: LuksLockRequest) -> Result<String, String> {
    let mapper = validate_mapper_name(&req.mapper_name)?;
    let store = load_store(data_dir);
    let mp = if !req.mountpoint.trim().is_empty() {
        validate_managed_mountpoint(&req.mountpoint)?
    } else {
        store
            .get(&mapper)
            .map(|r| r.mountpoint.clone())
            .unwrap_or_default()
    };
    if !mp.is_empty() {
        let _ = Command::new("umount").arg(&mp).output().await;
    }
    let out = Command::new("cryptsetup")
        .args(["close", &mapper])
        .output()
        .await
        .map_err(|e| format!("cryptsetup close failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Locked /dev/mapper/{mapper}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_vault::MasterKey;

    #[test]
    fn validates_mapper_and_seals_luks_record() {
        assert!(validate_mapper_name("nas_crypt0").is_ok());
        assert!(validate_mapper_name("../bad").is_err());

        let vault = Vault::new(MasterKey::generate());
        let key = generate_random_key_hex().unwrap();
        assert_eq!(key.len(), 64);
        let sealed = vault.seal(&aad_for("vault_data"), key.as_bytes()).unwrap();
        let unsealed = vault.unseal(&aad_for("vault_data"), &sealed).unwrap();
        assert_eq!(unsealed, key.as_bytes());
    }
}
