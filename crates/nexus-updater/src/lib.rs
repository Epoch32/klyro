use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::process::Command;
use tracing::{info, warn};

pub const DEFAULT_REPO_URL: &str = "https://thehazell.github.io/Nexus/apt";
pub const DEFAULT_SUITE: &str = "bookworm";
pub const DEFAULT_KEYRING_PATH: &str = "/usr/share/keyrings/nexus-archive-keyring.gpg";
pub const DEFAULT_SOURCES_PATH: &str = "/etc/apt/sources.list.d/nexus.sources";
pub const SNAPSHOT_PREFIX: &str = "nexus-pre-upgrade-";

#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("invalid update channel '{0}' (expected stable, testing, or nightly)")]
    InvalidChannel(String),
    #[error("invalid repository URL '{0}' (must start with https:// or http:// and contain no whitespace)")]
    InvalidRepoUrl(String),
    #[error("invalid snapshot name '{0}'")]
    InvalidSnapshotName(String),
    #[error("quorum safety blocked update: {0}")]
    QuorumBlocked(String),
    #[error("apt tooling unavailable on this host: {0}")]
    AptUnavailable(String),
    #[error("snapshot backend unavailable on this host")]
    SnapshotUnavailable,
    #[error("command '{program}' failed: {stderr}")]
    CommandFailed { program: String, stderr: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Testing,
    Nightly,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Testing => "testing",
            Self::Nightly => "nightly",
        }
    }
}

impl FromStr for UpdateChannel {
    type Err = UpdaterError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stable" | "main" => Ok(Self::Stable),
            "testing" | "rc" => Ok(Self::Testing),
            "nightly" | "unstable" => Ok(Self::Nightly),
            other => Err(UpdaterError::InvalidChannel(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfig {
    pub channel: UpdateChannel,
    pub repo_url: String,
    pub suite: String,
    pub keyring_path: PathBuf,
    pub sources_path: PathBuf,
}

impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Stable,
            repo_url: DEFAULT_REPO_URL.into(),
            suite: DEFAULT_SUITE.into(),
            keyring_path: PathBuf::from(DEFAULT_KEYRING_PATH),
            sources_path: PathBuf::from(DEFAULT_SOURCES_PATH),
        }
    }
}

impl RepoConfig {
    pub fn validate(&self) -> Result<(), UpdaterError> {
        let url = self.repo_url.trim();
        let valid_scheme = url.starts_with("https://") || url.starts_with("http://");
        if !valid_scheme || url.chars().any(char::is_whitespace) {
            return Err(UpdaterError::InvalidRepoUrl(self.repo_url.clone()));
        }
        Ok(())
    }

    pub fn render_deb822(&self) -> Result<String, UpdaterError> {
        self.validate()?;
        Ok(format!(
            "Types: deb\n\
             URIs: {}\n\
             Suites: {}\n\
             Components: {}\n\
             Architectures: amd64\n\
             Signed-By: {}\n",
            self.repo_url.trim().trim_end_matches('/'),
            self.suite,
            self.channel.as_str(),
            self.keyring_path.display()
        ))
    }

    pub fn parse_deb822(content: &str, sources_path: PathBuf) -> Option<Self> {
        let mut repo_url = None;
        let mut suite = None;
        let mut channel = None;
        let mut keyring_path = None;

        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, val)) = line.split_once(':') {
                let val = val.trim();
                match key.trim() {
                    "URIs" => repo_url = Some(val.to_string()),
                    "Suites" => suite = Some(val.to_string()),
                    "Components" => channel = val.split_whitespace().next().and_then(|c| c.parse().ok()),
                    "Signed-By" => keyring_path = Some(PathBuf::from(val)),
                    _ => {}
                }
            }
        }

        Some(Self {
            channel: channel.unwrap_or(UpdateChannel::Stable),
            repo_url: repo_url?,
            suite: suite.unwrap_or_else(|| DEFAULT_SUITE.into()),
            keyring_path: keyring_path.unwrap_or_else(|| PathBuf::from(DEFAULT_KEYRING_PATH)),
            sources_path,
        })
    }

    pub fn load_or_default(sources_path: &Path) -> Self {
        fs::read_to_string(sources_path)
            .ok()
            .and_then(|raw| Self::parse_deb822(&raw, sources_path.to_path_buf()))
            .unwrap_or_else(|| Self {
                sources_path: sources_path.to_path_buf(),
                ..Self::default()
            })
    }

    pub fn write_atomic(&self) -> Result<(), UpdaterError> {
        let rendered = self.render_deb822()?;
        if let Some(parent) = self.sources_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.sources_path.with_extension("sources.tmp");
        fs::write(&tmp, rendered)?;
        fs::rename(&tmp, &self.sources_path)?;
        Ok(())
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPackage {
    pub name: String,
    pub current_version: String,
    pub candidate_version: String,
    pub is_nexus_package: bool,
    pub requires_reboot: bool,
}

/// Parses `apt list --upgradable` stdout into structured pending package entries.
pub fn parse_apt_upgradable(output: &str) -> Vec<PendingPackage> {
    let mut pkgs = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("Listing") || line.starts_with("WARNING:") {
            continue;
        }
        let Some((pkg_repo, rest)) = line.split_once(' ') else {
            continue;
        };
        let Some((name, _repo)) = pkg_repo.split_once('/') else {
            continue;
        };
        let candidate = rest.split_whitespace().next().unwrap_or_default();
        let current = rest
            .split("upgradable from: ")
            .nth(1)
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or("unknown");

        let is_nexus = name.starts_with("nexus-");
        let requires_reboot = name.starts_with("linux-image-")
            || name.starts_with("systemd")
            || name == "libc6"
            || name.starts_with("zfs-dkms");

        pkgs.push(PendingPackage {
            name: name.to_string(),
            current_version: current.to_string(),
            candidate_version: candidate.to_string(),
            is_nexus_package: is_nexus,
            requires_reboot,
        });
    }
    pkgs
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
pub struct UpdateCheckResult {
    pub channel: UpdateChannel,
    pub repo_url: String,
    pub snapshot_backend: String,
    pub reboot_required: bool,
    pub pending: Vec<PendingPackage>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ApplyOptions {
    pub nexus_only: bool,
    pub dry_run: bool,
    pub skip_snapshot: bool,
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyResult {
    pub applied: bool,
    pub dry_run: bool,
    pub snapshot_id: Option<String>,
    pub upgraded_packages: Vec<String>,
    pub reboot_required: bool,
    pub message: String,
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

#[derive(Clone)]
pub struct UpdateManager {
    sources_path: PathBuf,
    snapshot_backend: SnapshotBackend,
}

impl Default for UpdateManager {
    fn default() -> Self {
        Self::new(PathBuf::from(DEFAULT_SOURCES_PATH), SnapshotBackend::detect_host())
    }
}

impl UpdateManager {
    pub fn new(sources_path: PathBuf, snapshot_backend: SnapshotBackend) -> Self {
        Self {
            sources_path,
            snapshot_backend,
        }
    }

    pub fn repo_config(&self) -> RepoConfig {
        RepoConfig::load_or_default(&self.sources_path)
    }

    pub fn set_channel(
        &self,
        channel: UpdateChannel,
        repo_url: Option<String>,
    ) -> Result<RepoConfig, UpdaterError> {
        let mut cfg = self.repo_config();
        cfg.channel = channel;
        if let Some(url) = repo_url.filter(|u| !u.trim().is_empty()) {
            cfg.repo_url = url;
        }
        cfg.write_atomic()?;
        info!(channel = cfg.channel.as_str(), repo = %cfg.repo_url, "updated APT release channel");
        Ok(cfg)
    }

    pub async fn check_updates(&self) -> Result<UpdateCheckResult, UpdaterError> {
        let cfg = self.repo_config();
        run_cmd("apt-get", &["update", "-q"]).await.map_err(|e| match e {
            UpdaterError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
                UpdaterError::AptUnavailable("apt-get not found in PATH".into())
            }
            other => other,
        })?;
        let out = run_cmd("apt", &["list", "--upgradable"]).await?;
        let pending = parse_apt_upgradable(&out);
        let reboot_flag = Path::new("/var/run/reboot-required").exists();
        let reboot_required = reboot_flag || pending.iter().any(|p| p.requires_reboot);

        Ok(UpdateCheckResult {
            channel: cfg.channel,
            repo_url: cfg.repo_url,
            snapshot_backend: self.snapshot_backend.label().into(),
            reboot_required,
            pending,
        })
    }

    pub async fn apply_updates(
        &self,
        opts: ApplyOptions,
        quorum: QuorumContext,
    ) -> Result<ApplyResult, UpdaterError> {
        let check = self.check_updates().await?;
        let target_pkgs: Vec<&PendingPackage> = check
            .pending
            .iter()
            .filter(|p| !opts.nexus_only || p.is_nexus_package)
            .collect();

        if target_pkgs.is_empty() {
            return Ok(ApplyResult {
                applied: false,
                dry_run: opts.dry_run,
                snapshot_id: None,
                upgraded_packages: Vec::new(),
                reboot_required: check.reboot_required,
                message: "System is already up to date.".into(),
            });
        }

        let reboot_expected = target_pkgs.iter().any(|p| p.requires_reboot);
        check_quorum_safety(quorum, reboot_expected, opts.force)?;

        let upgraded_names: Vec<String> = target_pkgs.iter().map(|p| p.name.clone()).collect();
        if opts.dry_run {
            return Ok(ApplyResult {
                applied: false,
                dry_run: true,
                snapshot_id: None,
                upgraded_packages: upgraded_names,
                reboot_required: reboot_expected,
                message: format!(
                    "Dry run: {} package(s) would be upgraded (snapshot backend: {}).",
                    target_pkgs.len(),
                    self.snapshot_backend.label()
                ),
            });
        }

        let mut snapshot_id = None;
        if !opts.skip_snapshot {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let snap_name = format!("{SNAPSHOT_PREFIX}{ts}");
            if let Some(spec) = self.snapshot_backend.plan_create(&snap_name)? {
                info!(snapshot = %snap_name, backend = self.snapshot_backend.label(), "creating pre-upgrade snapshot");
                run_spec(&spec).await?;
                snapshot_id = Some(snap_name);
            } else {
                warn!("root filesystem does not support atomic snapshots; continuing without snapshot");
            }
        }

        let mut apt_args: Vec<String> = vec![
            "-o".into(),
            "Dpkg::Options::=--force-confdef".into(),
            "-o".into(),
            "Dpkg::Options::=--force-confold".into(),
        ];
        if opts.nexus_only {
            apt_args.push("install".into());
            apt_args.push("--only-upgrade".into());
            apt_args.push("-y".into());
            apt_args.extend(upgraded_names.iter().cloned());
        } else {
            apt_args.push("upgrade".into());
            apt_args.push("-y".into());
        }

        let arg_refs: Vec<&str> = apt_args.iter().map(String::as_str).collect();
        run_cmd_env("apt-get", &arg_refs, &[("DEBIAN_FRONTEND", "noninteractive")]).await?;

        let reboot_now = Path::new("/var/run/reboot-required").exists() || reboot_expected;
        Ok(ApplyResult {
            applied: true,
            dry_run: false,
            snapshot_id,
            upgraded_packages: upgraded_names,
            reboot_required: reboot_now,
            message: if reboot_now {
                "Upgrade complete. Reboot required to activate kernel/core updates.".into()
            } else {
                "Upgrade complete. Running VMs and containers were left uninterrupted.".into()
            },
        })
    }

    pub async fn list_snapshots(&self) -> Result<Vec<SnapshotInfo>, UpdaterError> {
        let Some(spec) = self.snapshot_backend.plan_list() else {
            return Ok(Vec::new());
        };
        let out = run_spec(&spec).await?;
        let mut snaps = Vec::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let raw_name = parts.next().unwrap_or_default().trim();
            let created = parts.next().unwrap_or_default().trim().to_string();
            let id = raw_name
                .rsplit_once('@')
                .map(|(_, s)| s)
                .unwrap_or(raw_name);
            if id.starts_with(SNAPSHOT_PREFIX) {
                snaps.push(SnapshotInfo {
                    id: id.to_string(),
                    backend: self.snapshot_backend.label().into(),
                    created,
                });
            }
        }
        Ok(snaps)
    }

    pub async fn rollback_snapshot(&self, snapshot_id: &str) -> Result<RollbackResult, UpdaterError> {
        let Some(spec) = self.snapshot_backend.plan_rollback(snapshot_id)? else {
            return Err(UpdaterError::SnapshotUnavailable);
        };
        run_spec(&spec).await?;
        Ok(RollbackResult {
            snapshot_id: snapshot_id.to_string(),
            reboot_required: true,
            message: format!(
                "Rollback to '{snapshot_id}' scheduled/applied via {}. Reboot to finish restoring root.",
                self.snapshot_backend.label()
            ),
        })
    }
}

async fn run_spec(spec: &CommandSpec) -> Result<String, UpdaterError> {
    let args: Vec<&str> = spec.args.iter().map(String::as_str).collect();
    run_cmd(&spec.program, &args).await
}

async fn run_cmd(program: &str, args: &[&str]) -> Result<String, UpdaterError> {
    run_cmd_env(program, args, &[]).await
}

async fn run_cmd_env(
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Result<String, UpdaterError> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd.output().await?;
    if !output.status.success() {
        return Err(UpdaterError::CommandFailed {
            program: program.to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deb822_roundtrip_and_url_validation() {
        let cfg = RepoConfig {
            channel: UpdateChannel::Testing,
            repo_url: "https://updates.example.com/nexus/".into(),
            ..Default::default()
        };
        let rendered = cfg.render_deb822().unwrap();
        assert!(rendered.contains("URIs: https://updates.example.com/nexus"));
        assert!(rendered.contains("Components: testing"));
        assert!(rendered.contains("Signed-By: /usr/share/keyrings/nexus-archive-keyring.gpg"));

        let parsed = RepoConfig::parse_deb822(&rendered, cfg.sources_path.clone()).unwrap();
        assert_eq!(parsed.channel, UpdateChannel::Testing);
        assert_eq!(parsed.repo_url, "https://updates.example.com/nexus");

        let bad = RepoConfig {
            repo_url: "ftp://evil.example/repo\nInjected: yes".into(),
            ..Default::default()
        };
        assert!(bad.render_deb822().is_err());
    }

    #[test]
    fn detects_zfs_lvm_and_plain_root_mounts() {
        let zfs_mounts = "rpool/ROOT/debian / zfs rw,xattr,posixacl 0 0\n";
        assert_eq!(
            SnapshotBackend::detect_from_mounts(zfs_mounts),
            SnapshotBackend::Zfs {
                root_dataset: "rpool/ROOT/debian".into()
            }
        );

        let lvm_mounts = "/dev/mapper/nexus--vg-root / ext4 rw,relatime 0 0\n";
        assert_eq!(
            SnapshotBackend::detect_from_mounts(lvm_mounts),
            SnapshotBackend::LvmThin {
                vg: "nexus-vg".into(),
                lv: "root".into()
            }
        );

        let plain_mounts = "/dev/nvme0n1p2 / ext4 rw,relatime 0 0\n";
        assert_eq!(
            SnapshotBackend::detect_from_mounts(plain_mounts),
            SnapshotBackend::None
        );
    }

    #[test]
    fn parses_apt_upgradable_and_flags_kernel_reboot() {
        let sample = "\
Listing... Done
nexus-daemon/bookworm 0.2.0 amd64 [upgradable from: 0.1.0]
nexus-cli/bookworm 0.2.0 amd64 [upgradable from: 0.1.0]
linux-image-6.1.0-28-amd64/bookworm-security 6.1.119-1 amd64 [upgradable from: 6.1.115-1]
";
        let pkgs = parse_apt_upgradable(sample);
        assert_eq!(pkgs.len(), 3);
        assert!(pkgs[0].is_nexus_package && !pkgs[0].requires_reboot);
        assert_eq!(pkgs[0].current_version, "0.1.0");
        assert_eq!(pkgs[0].candidate_version, "0.2.0");
        assert!(!pkgs[2].is_nexus_package && pkgs[2].requires_reboot);
    }

    #[test]
    fn quorum_safety_protects_ha_clusters_on_reboot() {
        // Single node always allowed
        assert!(check_quorum_safety(
            QuorumContext { total_voters: 1, is_leader: true },
            true,
            false
        ).is_ok());

        // 2-node cluster blocked on reboot unless forced
        assert!(check_quorum_safety(
            QuorumContext { total_voters: 2, is_leader: false },
            true,
            false
        ).is_err());

        // 3-node leader blocked on reboot unless forced, follower allowed
        assert!(check_quorum_safety(
            QuorumContext { total_voters: 3, is_leader: true },
            true,
            false
        ).is_err());
        assert!(check_quorum_safety(
            QuorumContext { total_voters: 3, is_leader: false },
            true,
            false
        ).is_ok());

        // Non-rebooting nexus-only upgrade always allowed on leader
        assert!(check_quorum_safety(
            QuorumContext { total_voters: 3, is_leader: true },
            false,
            false
        ).is_ok());
    }
}
