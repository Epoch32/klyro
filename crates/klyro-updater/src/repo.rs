use crate::{DEFAULT_KEYRING_PATH, DEFAULT_REPO_URL, DEFAULT_SOURCES_PATH, DEFAULT_SUITE, UpdaterError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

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
             Architectures: amd64 arm64\n\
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
                    "Components" => {
                        channel = val.split_whitespace().next().and_then(|c| c.parse().ok())
                    }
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPackage {
    pub name: String,
    pub current_version: String,
    pub candidate_version: String,
    pub is_klyro_package: bool,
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

        let is_klyro = name.starts_with("klyro-");
        let requires_reboot = name.starts_with("linux-image-")
            || name.starts_with("systemd")
            || name == "libc6"
            || name.starts_with("zfs-dkms");

        pkgs.push(PendingPackage {
            name: name.to_string(),
            current_version: current.to_string(),
            candidate_version: candidate.to_string(),
            is_klyro_package: is_klyro,
            requires_reboot,
        });
    }
    pkgs
}
