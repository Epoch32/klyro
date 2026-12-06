use super::images::LocalImageInfo;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct RegistryItem {
    pub id: String,
    pub label: String,
    pub kind: String, // "vm" | "lxc" | "oci"
    pub description: String,
    pub filename: String,
    pub download_url: String,
    pub approx_size: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stars: Option<u64>,
    pub official: bool,
    pub installed: bool,
}

type LxcCacheEntry = (Instant, Vec<RegistryItem>);
static LXC_CACHE: OnceLock<RwLock<Option<LxcCacheEntry>>> = OnceLock::new();

pub fn host_lxc_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "arm" => "armhf",
        "riscv64" => "riscv64",
        _ => "amd64",
    }
}

fn url_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Expanded curated list of official VM cloud images and ISOs from upstream mirrors.
pub fn vm_catalog_items() -> Vec<RegistryItem> {
    let entries: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "debian-12-cloud",
            "Debian 12 (Bookworm) Cloud",
            "Official Debian 12 genericcloud image with cloud-init",
            "debian-12-cloud.qcow2",
            "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2",
            "~350 MB",
        ),
        (
            "debian-13-cloud",
            "Debian 13 (Trixie) Cloud",
            "Official Debian 13 (Trixie) genericcloud image with cloud-init",
            "debian-13-cloud.qcow2",
            "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
            "~360 MB",
        ),
        (
            "ubuntu-24.04-cloud",
            "Ubuntu 24.04 LTS (Noble) Cloud",
            "Official Ubuntu 24.04 LTS server cloud image with cloud-init",
            "ubuntu-24.04-cloud.img",
            "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img",
            "~590 MB",
        ),
        (
            "ubuntu-22.04-cloud",
            "Ubuntu 22.04 LTS (Jammy) Cloud",
            "Official Ubuntu 22.04 LTS server cloud image with cloud-init",
            "ubuntu-22.04-cloud.img",
            "https://cloud-images.ubuntu.com/jammy/current/jammy-server-cloudimg-amd64.img",
            "~650 MB",
        ),
        (
            "fedora-41-cloud",
            "Fedora 41 Cloud Base",
            "Official Fedora 41 Cloud Base qcow2 image with cloud-init",
            "fedora-41-cloud.qcow2",
            "https://download.fedoraproject.org/pub/fedora/linux/releases/41/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-41-1.4.x86_64.qcow2",
            "~420 MB",
        ),
        (
            "rocky-9-cloud",
            "Rocky Linux 9 GenericCloud",
            "Enterprise RHEL-compatible Rocky Linux 9 cloud image",
            "rocky-9-cloud.qcow2",
            "https://dl.rockylinux.org/pub/rocky/9/images/x86_64/Rocky-9-GenericCloud-Base.latest.x86_64.qcow2",
            "~600 MB",
        ),
        (
            "almalinux-9-cloud",
            "AlmaLinux 9 GenericCloud",
            "Enterprise RHEL-compatible AlmaLinux 9 cloud image",
            "almalinux-9-cloud.qcow2",
            "https://repo.almalinux.org/almalinux/9/cloud/x86_64/images/AlmaLinux-9-GenericCloud-latest.x86_64.qcow2",
            "~580 MB",
        ),
        (
            "archlinux-cloud",
            "Arch Linux Cloud",
            "Official rolling-release Arch Linux cloud-init qcow2 image",
            "archlinux-cloud.qcow2",
            "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2",
            "~510 MB",
        ),
        (
            "alpine-3.20-virt",
            "Alpine Linux 3.20 Virt ISO",
            "Ultra-lightweight Alpine virt ISO (~60 MB) for fast boot testing",
            "alpine-3.20-virt.iso",
            "https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/x86_64/alpine-virt-3.20.3-x86_64.iso",
            "~60 MB",
        ),
    ];
    entries
        .iter()
        .map(|(id, label, desc, fname, url, size)| RegistryItem {
            id: (*id).into(),
            label: (*label).into(),
            kind: "vm".into(),
            description: (*desc).into(),
            filename: (*fname).into(),
            download_url: (*url).into(),
            approx_size: (*size).into(),
            source: "official-mirror".into(),
            stars: None,
            official: true,
            installed: false,
        })
        .collect()
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
    }
}

/// Parses LinuxContainers `index-user` into deduplicated latest-build LXC templates for `arch`.
pub fn parse_lxc_index(index_body: &str, arch: &str) -> Vec<RegistryItem> {
    let mut latest: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    for line in index_body.lines() {
        let cols: Vec<&str> = line.trim().split(';').collect();
        if cols.len() < 6 {
            continue;
        }
        let (distro, release, row_arch, variant, build_id) =
            (cols[0], cols[1], cols[2], cols[3], cols[4]);
        if !row_arch.eq_ignore_ascii_case(arch) || !variant.eq_ignore_ascii_case("default") {
            continue;
        }
        let key = (distro.to_ascii_lowercase(), release.to_ascii_lowercase());
        let replace = latest
            .get(&key)
            .is_none_or(|(prev_build, _)| build_id > prev_build.as_str());
        if replace {
            latest.insert(key, (build_id.to_string(), cols[5].to_string()));
        }
    }

    latest
        .into_iter()
        .map(|((distro, release), (build_id, _path))| {
            let safe_rel = release.replace('/', "-");
            let id = format!("{distro}-{safe_rel}-lxc");
            let filename = format!("{distro}-{safe_rel}.tar.xz");
            RegistryItem {
                id,
                label: format!("{} {} (LXC)", title_case(&distro), release),
                kind: "lxc".into(),
                description: format!("Official unprivileged LXC rootfs ({arch}, build {build_id})"),
                filename,
                download_url: format!("lxc:{distro}:{release}:{arch}"),
                approx_size: "rootfs.tar.xz".into(),
                source: "images.linuxcontainers.org".into(),
                stars: None,
                official: true,
                installed: false,
            }
        })
        .collect()
}

pub async fn fetch_lxc_catalog(query: &str) -> Result<Vec<RegistryItem>, String> {
    let cache = LXC_CACHE.get_or_init(|| RwLock::new(None));
    let mut all_items = {
        let guard = cache.read().expect("lxc cache read");
        guard
            .as_ref()
            .filter(|(ts, _)| ts.elapsed() < Duration::from_secs(900))
            .map(|(_, items)| items.clone())
    };

    if all_items.is_none() {
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "8",
                "--max-time",
                "15",
                "https://images.linuxcontainers.org/meta/1.0/index-user",
            ])
            .output()
            .await
            .map_err(|e| format!("failed to run curl: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "images.linuxcontainers.org returned exit {}",
                out.status
            ));
        }
        let parsed = parse_lxc_index(&String::from_utf8_lossy(&out.stdout), host_lxc_arch());
        *cache.write().expect("lxc cache write") = Some((Instant::now(), parsed.clone()));
        all_items = Some(parsed);
    }

    let q = query.trim().to_ascii_lowercase();
    let items = all_items.unwrap_or_default();
    if q.is_empty() {
        return Ok(items);
    }
    Ok(items
        .into_iter()
        .filter(|i| {
            i.label.to_ascii_lowercase().contains(&q)
                || i.id.to_ascii_lowercase().contains(&q)
                || i.description.to_ascii_lowercase().contains(&q)
        })
        .collect())
}

pub fn parse_docker_hub_search(json_body: &str) -> Result<Vec<RegistryItem>, String> {
    let val: serde_json::Value =
        serde_json::from_str(json_body).map_err(|e| format!("invalid Docker Hub JSON: {e}"))?;
    let Some(arr) = val.get("results").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(repo) = entry.get("repo_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let desc = entry
            .get("short_description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let stars = entry.get("star_count").and_then(|v| v.as_u64());
        let official = entry
            .get("is_official")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let full_ref = if repo.contains('/') {
            format!("docker.io/{repo}:latest")
        } else {
            format!("docker.io/library/{repo}:latest")
        };
        out.push(RegistryItem {
            id: format!("{repo}:latest"),
            label: repo.to_string(),
            kind: "oci".into(),
            description: if desc.is_empty() {
                "OCI container image from Docker Hub".into()
            } else {
                desc
            },
            filename: format!("{repo}:latest"),
            download_url: format!("oci:{full_ref}"),
            approx_size: "OCI image".into(),
            source: "hub.docker.com".into(),
            stars,
            official,
            installed: false,
        });
    }
    Ok(out)
}

fn direct_oci_ref_item(raw: &str) -> Option<RegistryItem> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(' ') {
        return None;
    }
    let has_registry = trimmed.contains('.') && trimmed.contains('/');
    let has_tag = trimmed.contains(':');
    if !has_registry && !has_tag {
        return None;
    }
    let with_tag = if has_tag {
        trimmed.to_string()
    } else {
        format!("{trimmed}:latest")
    };
    let full_ref = if has_registry {
        with_tag.clone()
    } else if with_tag.contains('/') {
        format!("docker.io/{with_tag}")
    } else {
        format!("docker.io/library/{with_tag}")
    };
    Some(RegistryItem {
        id: with_tag.clone(),
        label: with_tag.clone(),
        kind: "oci".into(),
        description: format!("Direct OCI pull ({full_ref})"),
        filename: with_tag,
        download_url: format!("oci:{full_ref}"),
        approx_size: "Direct ref".into(),
        source: "direct-oci".into(),
        stars: None,
        official: false,
        installed: false,
    })
}

pub async fn search_oci_registry(query: &str) -> Result<Vec<RegistryItem>, String> {
    let trimmed = query.trim();
    let search_term = if trimmed.is_empty() {
        "official"
    } else {
        trimmed.split(':').next().unwrap_or(trimmed)
    };
    let mut results = Vec::new();
    if let Some(direct) = direct_oci_ref_item(trimmed) {
        results.push(direct);
    }

    let url = format!(
        "https://hub.docker.com/v2/search/repositories/?query={}&page_size=24",
        url_encode_query(search_term)
    );
    let out = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "8", "--max-time", "12", &url])
        .output()
        .await
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if out.status.success() {
        if let Ok(parsed) = parse_docker_hub_search(&String::from_utf8_lossy(&out.stdout)) {
            results.extend(parsed);
        }
    } else if results.is_empty() {
        return Err(format!("Docker Hub search returned exit {}", out.status));
    }
    Ok(results)
}

pub async fn fetch_oci_tags(repo: &str) -> Result<Vec<String>, String> {
    let clean = repo
        .trim()
        .trim_start_matches("docker.io/")
        .split(':')
        .next()
        .unwrap_or("")
        .trim();
    if clean.is_empty()
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
    {
        return Err("invalid repository name".into());
    }
    let path = if clean.contains('/') {
        clean.to_string()
    } else {
        format!("library/{clean}")
    };
    let url = format!(
        "https://hub.docker.com/v2/repositories/{path}/tags/?page_size=24&ordering=last_updated"
    );
    let out = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "8", "--max-time", "12", &url])
        .output()
        .await
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if !out.status.success() {
        return Ok(vec!["latest".into()]);
    }
    let val: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let mut tags: Vec<String> = val
        .get("results")
        .and_then(|r| r.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if tags.is_empty() {
        tags.push("latest".into());
    }
    Ok(tags)
}

/// Marks items in `items` as `installed = true` when they match any local image or OCI alias.
pub fn mark_installed(items: &mut [RegistryItem], local_images: &[LocalImageInfo]) {
    let mut names = std::collections::BTreeSet::new();
    for img in local_images {
        for alias in super::images::image_match_aliases(&img.name) {
            names.insert(alias);
        }
    }
    for item in items {
        let oci_ref = item.download_url.strip_prefix("oci:");
        if names.contains(&item.filename)
            || names.contains(&item.id)
            || oci_ref.is_some_and(|r| names.contains(r))
        {
            item.installed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lxc_index_and_docker_hub_results() {
        let lxc = "debian;bookworm;amd64;default;20260301_05:24;/images/debian/bookworm/amd64/default/20260301/\ndebian;bookworm;amd64;default;20260401_05:24;/images/debian/bookworm/amd64/default/20260401/\nubuntu;noble;arm64;default;20260401;/images/ubuntu/noble/arm64/default/20260401/\n";
        let items = parse_lxc_index(lxc, "amd64");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].filename, "debian-bookworm.tar.xz");
        assert!(items[0].description.contains("20260401"));

        let hub = r#"{"results":[{"repo_name":"redis","short_description":"In-memory DB","star_count":13000,"is_official":true},{"repo_name":"linuxserver/plex","short_description":"Media server","star_count":2100,"is_official":false}]}"#;
        let oci = parse_docker_hub_search(hub).unwrap();
        assert_eq!(oci.len(), 2);
        assert_eq!(oci[0].download_url, "oci:docker.io/library/redis:latest");
        assert_eq!(oci[1].download_url, "oci:docker.io/linuxserver/plex:latest");
    }
}
