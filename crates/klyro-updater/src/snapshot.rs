use crate::UpdaterError;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotBackend {
    Zfs { root_dataset: String },
    LvmThin { vg: String, lv: String },
    None,
}

impl SnapshotBackend {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Zfs { .. } => "zfs",
            Self::LvmThin { .. } => "lvm-thin",
            Self::None => "none",
        }
    }

    /// Detects the root filesystem snapshot capability from `/proc/mounts` lines.
    pub fn detect_from_mounts(mounts: &str) -> Self {
        for line in mounts.lines() {
            let mut parts = line.split_whitespace();
            let (Some(device), Some(mountpoint), Some(fstype)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if mountpoint != "/" {
                continue;
            }
            if fstype == "zfs" {
                return Self::Zfs {
                    root_dataset: device.to_string(),
                };
            }
            if let Some(mapper) = device.strip_prefix("/dev/mapper/")
                && let Some((vg, lv)) = split_lvm_mapper_name(mapper)
            {
                return Self::LvmThin { vg, lv };
            }
        }
        Self::None
    }

    pub fn detect_host() -> Self {
        fs::read_to_string("/proc/mounts")
            .map(|m| Self::detect_from_mounts(&m))
            .unwrap_or(Self::None)
    }

    pub fn plan_create(&self, snapshot_name: &str) -> Result<Option<CommandSpec>, UpdaterError> {
        validate_snapshot_name(snapshot_name)?;
        Ok(match self {
            Self::Zfs { root_dataset } => Some(CommandSpec {
                program: "zfs".into(),
                args: vec!["snapshot".into(), format!("{root_dataset}@{snapshot_name}")],
            }),
            Self::LvmThin { vg, lv } => Some(CommandSpec {
                program: "lvcreate".into(),
                args: vec![
                    "-s".into(),
                    "-n".into(),
                    snapshot_name.into(),
                    format!("/dev/{vg}/{lv}"),
                ],
            }),
            Self::None => None,
        })
    }

    pub fn plan_rollback(&self, snapshot_name: &str) -> Result<Option<CommandSpec>, UpdaterError> {
        validate_snapshot_name(snapshot_name)?;
        Ok(match self {
            Self::Zfs { root_dataset } => Some(CommandSpec {
                program: "zfs".into(),
                args: vec![
                    "rollback".into(),
                    "-r".into(),
                    format!("{root_dataset}@{snapshot_name}"),
                ],
            }),
            Self::LvmThin { vg, .. } => Some(CommandSpec {
                program: "lvconvert".into(),
                args: vec!["--merge".into(), format!("/dev/{vg}/{snapshot_name}")],
            }),
            Self::None => None,
        })
    }

    pub fn plan_list(&self) -> Option<CommandSpec> {
        match self {
            Self::Zfs { root_dataset } => Some(CommandSpec {
                program: "zfs".into(),
                args: vec![
                    "list".into(),
                    "-H".into(),
                    "-t".into(),
                    "snapshot".into(),
                    "-o".into(),
                    "name,creation".into(),
                    "-r".into(),
                    root_dataset.clone(),
                ],
            }),
            Self::LvmThin { vg, .. } => Some(CommandSpec {
                program: "lvs".into(),
                args: vec![
                    "--noheadings".into(),
                    "-o".into(),
                    "lv_name,lv_time".into(),
                    vg.clone(),
                ],
            }),
            Self::None => None,
        }
    }
}

/// Splits `/dev/mapper/vg--name-lv--root` into `("vg-name", "lv-root")` per device-mapper escaping rules.
fn split_lvm_mapper_name(mapper: &str) -> Option<(String, String)> {
    let bytes = mapper.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'-' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'-' {
                i += 2;
                continue;
            }
            let vg = mapper[..i].replace("--", "-");
            let lv = mapper[i + 1..].replace("--", "-");
            if !vg.is_empty() && !lv.is_empty() {
                return Some((vg, lv));
            }
            return None;
        }
        i += 1;
    }
    None
}

pub fn validate_snapshot_name(name: &str) -> Result<(), UpdaterError> {
    let valid = !name.is_empty()
        && name.len() <= 96
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !name.contains("..");
    if valid {
        Ok(())
    } else {
        Err(UpdaterError::InvalidSnapshotName(name.to_string()))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct QuorumContext {
    pub total_voters: usize,
    pub is_leader: bool,
}

/// Prevents taking down a Raft quorum during disruptive/rebooting updates unless `--force` is passed.
pub fn check_quorum_safety(
    quorum: QuorumContext,
    reboot_expected: bool,
    force: bool,
) -> Result<(), UpdaterError> {
    if force || !reboot_expected || quorum.total_voters <= 1 {
        return Ok(());
    }
    if quorum.total_voters == 2 {
        return Err(UpdaterError::QuorumBlocked(
            "2-node Raft cluster would lose majority during reboot; add a 3rd voter or pass --force"
                .into(),
        ));
    }
    if quorum.is_leader {
        return Err(UpdaterError::QuorumBlocked(
            "this node is the active Raft leader; upgrade follower nodes first or pass --force"
                .into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: String,
    pub backend: String,
    pub created: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackResult {
    pub snapshot_id: String,
    pub reboot_required: bool,
    pub message: String,
}
