use super::TaskHub;
use super::host::resolve_binary;
use super::progress::{
    ProgressWindow, download_file_with_progress, fmt_bytes, run_ctr_pull_with_progress,
};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Serialize)]
pub struct LocalImageInfo {
    pub name: String,
    pub kind: String, // "vm-image" | "iso" | "lxc-template" | "oci"
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogImage {
    pub id: String,
    pub label: String,
    pub kind: String, // "vm" | "lxc" | "oci"
    pub description: String,
    pub filename: String,
    pub download_url: String,
    pub approx_size: String,
    pub installed: bool,
}

pub fn catalog_templates() -> Vec<CatalogImage> {
    vec![
        CatalogImage {
            id: "debian-12-cloud".into(),
            label: "Debian 12 (Bookworm) Cloud".into(),
            kind: "vm".into(),
            description: "Official Debian 12 genericcloud raw/qcow2 image for Cloud Hypervisor & QEMU".into(),
            filename: "debian-12-cloud.qcow2".into(),
            download_url: "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2".into(),
            approx_size: "~350 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "ubuntu-24.04-cloud".into(),
            label: "Ubuntu 24.04 LTS (Noble) Cloud".into(),
            kind: "vm".into(),
            description: "Official Ubuntu 24.04 server cloud image with cloud-init".into(),
            filename: "ubuntu-24.04-cloud.img".into(),
            download_url: "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img".into(),
            approx_size: "~590 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "alpine-3.20-virt".into(),
            label: "Alpine Linux 3.20 Virt ISO".into(),
            kind: "vm".into(),
            description: "Ultra-lightweight Alpine virt ISO (~60 MB) for fast boot testing".into(),
            filename: "alpine-3.20-virt.iso".into(),
            download_url: "https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/x86_64/alpine-virt-3.20.3-x86_64.iso".into(),
            approx_size: "~60 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "debian-12-lxc".into(),
            label: "Debian 12 Unprivileged LXC".into(),
            kind: "lxc".into(),
            description: "Minimal Debian 12 rootfs template for unprivileged LXC 5 containers".into(),
            filename: "debian-12.tar.xz".into(),
            download_url: "lxc:debian:bookworm:amd64".into(),
            approx_size: "~95 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "alpine-3.20-lxc".into(),
            label: "Alpine 3.20 Unprivileged LXC".into(),
            kind: "lxc".into(),
            description: "Tiny 4 MB Alpine rootfs template for LXC 5".into(),
            filename: "alpine-3.20.tar.xz".into(),
            download_url: "lxc:alpine:3.20:amd64".into(),
            approx_size: "~4 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "nginx:alpine".into(),
            label: "NGINX Alpine (OCI)".into(),
            kind: "oci".into(),
            description: "Official lightweight NGINX reverse proxy / static web server".into(),
            filename: "nginx:alpine".into(),
            download_url: "oci:docker.io/library/nginx:alpine".into(),
            approx_size: "~18 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "postgres:16-alpine".into(),
            label: "PostgreSQL 16 (OCI)".into(),
            kind: "oci".into(),
            description: "PostgreSQL 16 database container on Alpine".into(),
            filename: "postgres:16-alpine".into(),
            download_url: "oci:docker.io/library/postgres:16-alpine".into(),
            approx_size: "~90 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "jellyfin/jellyfin:latest".into(),
            label: "Jellyfin Media Server (OCI)".into(),
            kind: "oci".into(),
            description: "Media server paired with klyro-ffmpeg transparent GPU transcode offload".into(),
            filename: "jellyfin/jellyfin:latest".into(),
            download_url: "oci:docker.io/jellyfin/jellyfin:latest".into(),
            approx_size: "~320 MB".into(),
            installed: false,
        },
    ]
}

pub fn scan_local_images(data_dir: &Path) -> Vec<LocalImageInfo> {
    let mut images = Vec::new();
    for (sub, default_kind) in [("images", "vm-image"), ("isos", "iso")] {
        let dir = data_dir.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let name = entry.file_name().to_string_lossy().to_string();
            let kind = if name.ends_with(".iso") {
                "iso"
            } else if name.ends_with(".tar.xz") || name.ends_with(".tar.gz") {
                "lxc-template"
            } else {
                default_kind
            };
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            images.push(LocalImageInfo {
                name,
                kind: kind.into(),
                size_bytes: meta.len(),
                modified_ms,
                path: path.display().to_string(),
            });
        }
    }
    images.extend(scan_containerd_oci_images());
    images.sort_by(|a, b| a.name.cmp(&b.name));
    images
}

fn parse_human_size(num_str: &str, unit_opt: Option<&str>) -> u64 {
    let trimmed = num_str.trim();
    let (digits, inline_unit) = match trimmed.find(|c: char| !c.is_ascii_digit() && c != '.') {
        Some(idx) => (&trimmed[..idx], &trimmed[idx..]),
        None => (trimmed, ""),
    };
    let Ok(val) = digits.parse::<f64>() else {
        return 0;
    };
    let unit = if !inline_unit.is_empty() {
        inline_unit
    } else {
        unit_opt.unwrap_or("B")
    };
    let mult: f64 = match unit.to_ascii_lowercase().as_str() {
        "kib" | "k" => 1024.0,
        "kb" => 1000.0,
        "mib" | "m" => 1024.0 * 1024.0,
        "mb" => 1_000_000.0,
        "gib" | "g" => 1024.0 * 1024.0 * 1024.0,
        "gb" => 1_000_000_000.0,
        "tib" | "t" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "tb" => 1_000_000_000_000.0,
        _ => 1.0,
    };
    (val * mult).max(0.0) as u64
}

pub fn parse_ctr_images_ls(output: &str) -> Vec<LocalImageInfo> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("REF") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let image_ref = cols[0].to_string();
        // Skip digest-only entries like `sha256:...`
        if image_ref.starts_with("sha256:") {
            continue;
        }
        let size_bytes = parse_human_size(cols[3], cols.get(4).copied());
        out.push(LocalImageInfo {
            name: image_ref.clone(),
            kind: "oci".into(),
            size_bytes,
            modified_ms: 0,
            path: format!("containerd://klyro/{image_ref}"),
        });
    }
    out
}

fn scan_containerd_oci_images() -> Vec<LocalImageInfo> {
    let Some(ctr) = resolve_binary("ctr") else {
        return Vec::new();
    };
    let Ok(out) = StdCommand::new(ctr)
        .args(["-n", "klyro", "images", "ls"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_ctr_images_ls(&String::from_utf8_lossy(&out.stdout))
}

/// Returns all normalized name aliases for a local image (including Docker Hub short names).
pub fn image_match_aliases(name: &str) -> Vec<String> {
    let mut aliases = vec![name.to_string()];
    if let Some(short) = name.strip_prefix("docker.io/library/") {
        aliases.push(short.to_string());
    }
    if let Some(short) = name.strip_prefix("docker.io/") {
        aliases.push(short.to_string());
    }
    aliases
}

pub fn spawn_image_pull(
    data_dir: PathBuf,
    tasks: TaskHub,
    catalog_id: String,
    custom_url: Option<String>,
) -> String {
    let catalog = catalog_templates();
    let matched = catalog.into_iter().find(|c| c.id == catalog_id);
    let vm_matched = if matched.is_none() {
        super::registry::vm_catalog_items()
            .into_iter()
            .find(|c| c.id == catalog_id)
    } else {
        None
    };
    let (filename, url, label) = if let Some(c) = matched {
        (c.filename, custom_url.unwrap_or(c.download_url), c.label)
    } else if let Some(c) = vm_matched {
        (c.filename, custom_url.unwrap_or(c.download_url), c.label)
    } else {
        let safe_name: String = catalog_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '/'))
            .collect();
        let fname = if safe_name.is_empty() {
            "custom-image.img".into()
        } else {
            safe_name
        };
        (
            fname.clone(),
            custom_url.unwrap_or_default(),
            format!("Image {fname}"),
        )
    };

    let task_id = tasks.start_task("image.pull", format!("Pull {label}"), &filename);
    let task_id_clone = task_id.clone();

    tokio::spawn(async move {
        let images_dir = data_dir.join("images");
        if let Err(e) = fs::create_dir_all(&images_dir) {
            tasks.finish_task(&task_id_clone, false, format!("mkdir failed: {e}"));
            return;
        }

        if let Some(oci_ref) = url.strip_prefix("oci:") {
            tasks.append_log(
                &task_id_clone,
                format!("$ ctr -n klyro images pull {oci_ref}"),
                None,
            );
            match run_ctr_pull_with_progress(&tasks, &task_id_clone, oci_ref).await {
                Ok(()) => {
                    tasks.append_log(&task_id_clone, format!("Pulled OCI image {oci_ref}"), None);
                    tasks.finish_task(&task_id_clone, true, format!("OCI image {oci_ref} ready"));
                }
                Err(err) => {
                    tasks.append_log(&task_id_clone, err.clone(), None);
                    let summary = if err.starts_with("ctr not available:") {
                        "containerd (ctr) is not installed on this host — install containerd to pull OCI images".to_string()
                    } else {
                        err
                    };
                    tasks.finish_task(&task_id_clone, false, summary);
                }
            }
            tasks.notify_state_changed("storage");
            return;
        }

        if let Some(lxc_spec) = url.strip_prefix("lxc:") {
            let parts: Vec<&str> = lxc_spec.split(':').collect();
            if parts.len() == 3 {
                let (distro, release, arch) = (parts[0], parts[1], parts[2]);
                tasks.append_log(
                    &task_id_clone,
                    format!(
                        "Resolving latest {distro}/{release}/{arch} rootfs from images.linuxcontainers.org…"
                    ),
                    None,
                );
                let index_out = tokio::process::Command::new("curl")
                    .args([
                        "-fsSL",
                        "--connect-timeout",
                        "10",
                        "https://images.linuxcontainers.org/meta/1.0/index-user",
                    ])
                    .output()
                    .await;
                let resolved_url = match index_out {
                    Ok(o) if o.status.success() => {
                        let body = String::from_utf8_lossy(&o.stdout);
                        resolve_lxc_rootfs_url(&body, distro, release, arch)
                    }
                    Ok(o) => Err(format!(
                        "failed to fetch LXC image index (exit {})",
                        o.status
                    )),
                    Err(e) => Err(format!("failed to invoke curl: {e}")),
                };
                match resolved_url {
                    Ok(rootfs_url) => {
                        let dest_name = if filename.ends_with(".tar.xz") {
                            filename.clone()
                        } else {
                            format!("{filename}.tar.xz")
                        };
                        let dest = images_dir.join(&dest_name);
                        tasks.append_log(
                            &task_id_clone,
                            format!("Downloading {rootfs_url} -> {}", dest.display()),
                            None,
                        );
                        match download_file_with_progress(
                            &tasks,
                            &task_id_clone,
                            &rootfs_url,
                            &dest,
                            &dest_name,
                            ProgressWindow::full(),
                        )
                        .await
                        {
                            Ok(size) => {
                                let pretty = fmt_bytes(size);
                                tasks.finish_task(
                                    &task_id_clone,
                                    true,
                                    format!("Downloaded LXC template {dest_name} ({pretty})"),
                                );
                            }
                            Err(err) => {
                                tasks.append_log(&task_id_clone, err.clone(), None);
                                tasks.finish_task(&task_id_clone, false, err);
                            }
                        }
                    }
                    Err(err) => {
                        tasks.append_log(&task_id_clone, err.clone(), None);
                        tasks.finish_task(&task_id_clone, false, err);
                    }
                }
                tasks.notify_state_changed("storage");
                return;
            }
        }

        if url.is_empty() || !(url.starts_with("https://") || url.starts_with("http://")) {
            tasks.finish_task(&task_id_clone, false, "A valid http(s):// image URL is required");
            return;
        }

        let dest = images_dir.join(&filename);
        tasks.append_log(
            &task_id_clone,
            format!("Downloading {url} -> {}", dest.display()),
            None,
        );

        match download_file_with_progress(
            &tasks,
            &task_id_clone,
            &url,
            &dest,
            &filename,
            ProgressWindow::full(),
        )
        .await
        {
            Ok(size) => {
                let pretty = fmt_bytes(size);
                tasks.append_log(
                    &task_id_clone,
                    format!("Saved {} ({pretty})", dest.display()),
                    None,
                );
                tasks.finish_task(
                    &task_id_clone,
                    true,
                    format!("Downloaded {filename} ({pretty})"),
                );
            }
            Err(err) => {
                tasks.append_log(&task_id_clone, err.clone(), None);
                tasks.finish_task(&task_id_clone, false, err);
            }
        }
        tasks.notify_state_changed("storage");
    });

    task_id
}

/// Resolves the latest `rootfs.tar.xz` download URL from LinuxContainers `index-user`.
pub fn resolve_lxc_rootfs_url(
    index_body: &str,
    distro: &str,
    release: &str,
    arch: &str,
) -> Result<String, String> {
    let mut exact: Vec<&str> = Vec::new();
    let mut fallback: Vec<&str> = Vec::new();
    for line in index_body.lines() {
        let cols: Vec<&str> = line.trim().split(';').collect();
        if cols.len() < 6 {
            continue;
        }
        if cols[0].eq_ignore_ascii_case(distro)
            && cols[2].eq_ignore_ascii_case(arch)
            && cols[3].eq_ignore_ascii_case("default")
        {
            if cols[1].eq_ignore_ascii_case(release) {
                exact.push(cols[5]);
            } else {
                fallback.push(cols[5]);
            }
        }
    }
    let chosen = exact
        .into_iter()
        .max()
        .or_else(|| fallback.into_iter().max())
        .ok_or_else(|| format!("no LXC rootfs found for {distro}:{release}:{arch} in image index"))?;
    let path = chosen.trim_end_matches('/');
    Ok(format!("https://images.linuxcontainers.org{path}/rootfs.tar.xz"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ctr_images_ls_and_matches_catalog_aliases() {
        let sample = "REF                                TYPE                                    DIGEST          SIZE      PLATFORMS   LABELS\ndocker.io/library/nginx:alpine     application/vnd.oci.image.index.v1+json sha256:abc      18.5 MiB  linux/amd64 -\ndocker.io/jellyfin/jellyfin:latest application/vnd.oci.image.index.v1+json sha256:def      320 MB    linux/amd64 -\n";
        let imgs = parse_ctr_images_ls(sample);
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].name, "docker.io/library/nginx:alpine");
        assert_eq!(imgs[0].kind, "oci");
        assert!(imgs[0].size_bytes > 18_000_000);
        assert!(image_match_aliases(&imgs[0].name).contains(&"nginx:alpine".to_string()));
        assert!(
            image_match_aliases(&imgs[1].name).contains(&"jellyfin/jellyfin:latest".to_string())
        );

        let lxc_idx = "debian;bookworm;amd64;default;20260401_05:24;/images/debian/bookworm/amd64/default/20260401_05:24/\nalpine;3.21;amd64;default;20260401_13:00;/images/alpine/3.21/amd64/default/20260401_13:00/\n";
        assert_eq!(
            resolve_lxc_rootfs_url(lxc_idx, "debian", "bookworm", "amd64").unwrap(),
            "https://images.linuxcontainers.org/images/debian/bookworm/amd64/default/20260401_05:24/rootfs.tar.xz"
        );
        // Falls back cleanly to latest release if exact point release was retired upstream
        assert!(
            resolve_lxc_rootfs_url(lxc_idx, "alpine", "3.20", "amd64")
                .unwrap()
                .contains("/images/alpine/3.21/")
        );
    }
}

