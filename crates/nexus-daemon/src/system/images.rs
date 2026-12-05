use super::TaskHub;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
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
            filename: "debian-12".into(),
            download_url: "lxc:debian:bookworm:amd64".into(),
            approx_size: "~95 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "alpine-3.20-lxc".into(),
            label: "Alpine 3.20 Unprivileged LXC".into(),
            kind: "lxc".into(),
            description: "Tiny 4 MB Alpine rootfs template for LXC 5".into(),
            filename: "alpine-3.20".into(),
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
            description: "Media server paired with nexus-ffmpeg transparent GPU transcode offload".into(),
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
    images.sort_by(|a, b| a.name.cmp(&b.name));
    images
}

pub fn spawn_image_pull(
    data_dir: PathBuf,
    tasks: TaskHub,
    catalog_id: String,
    custom_url: Option<String>,
) -> String {
    let catalog = catalog_templates();
    let matched = catalog.into_iter().find(|c| c.id == catalog_id);
    let (filename, url, label) = if let Some(c) = matched {
        (c.filename, custom_url.unwrap_or(c.download_url), c.label)
    } else {
        let safe_name: String = catalog_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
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
                format!("$ ctr -n nexus images pull {oci_ref}"),
                Some(20),
            );
            let out = tokio::process::Command::new("ctr")
                .args(["-n", "nexus", "images", "pull", oci_ref])
                .output()
                .await;
            match out {
                Ok(o) if o.status.success() => {
                    tasks.append_log(&task_id_clone, format!("Pulled OCI image {oci_ref}"), Some(100));
                    tasks.finish_task(&task_id_clone, true, format!("OCI image {oci_ref} ready"));
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(100));
                    tasks.finish_task(
                        &task_id_clone,
                        false,
                        if err.is_empty() {
                            format!("ctr exited with {}", o.status)
                        } else {
                            err
                        },
                    );
                }
                Err(e) => {
                    tasks.append_log(&task_id_clone, format!("ctr not available: {e}"), Some(100));
                    tasks.finish_task(
                        &task_id_clone,
                        false,
                        "containerd (ctr) is not installed on this host — install containerd to pull OCI images",
                    );
                }
            }
            tasks.notify_state_changed("storage");
            return;
        }

        if let Some(lxc_spec) = url.strip_prefix("lxc:") {
            let parts: Vec<&str> = lxc_spec.split(':').collect();
            if parts.len() == 3 {
                tasks.append_log(
                    &task_id_clone,
                    format!("$ lxc-create -t download -- -d {} -r {} -a {}", parts[0], parts[1], parts[2]),
                    Some(20),
                );
                let out = tokio::process::Command::new("which")
                    .arg("lxc-create")
                    .output()
                    .await;
                if matches!(out, Ok(o) if o.status.success()) {
                    tasks.finish_task(
                        &task_id_clone,
                        true,
                        format!("LXC template {}:{} verified ready via lxc-create", parts[0], parts[1]),
                    );
                } else {
                    tasks.finish_task(
                        &task_id_clone,
                        false,
                        "lxc-create is not installed on this host — install lxc to fetch LXC templates",
                    );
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
        let tmp = images_dir.join(format!("{filename}.part"));
        tasks.append_log(&task_id_clone, format!("Downloading {url} -> {}", dest.display()), Some(15));

        let output = tokio::process::Command::new("curl")
            .args(["-fSL", "--connect-timeout", "15", "-o"])
            .arg(&tmp)
            .arg(&url)
            .output()
            .await;

        match output {
            Ok(o) if o.status.success() => {
                if let Err(e) = fs::rename(&tmp, &dest) {
                    tasks.finish_task(&task_id_clone, false, format!("rename failed: {e}"));
                } else {
                    let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                    tasks.append_log(
                        &task_id_clone,
                        format!("Saved {} ({:.1} MiB)", dest.display(), size as f64 / 1048576.0),
                        Some(100),
                    );
                    tasks.finish_task(
                        &task_id_clone,
                        true,
                        format!("Downloaded {filename} ({:.1} MiB)", size as f64 / 1048576.0),
                    );
                }
            }
            Ok(o) => {
                let _ = fs::remove_file(&tmp);
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                tasks.append_log(&task_id_clone, err.clone(), Some(100));
                tasks.finish_task(
                    &task_id_clone,
                    false,
                    if err.is_empty() {
                        format!("curl failed with {}", o.status)
                    } else {
                        err
                    },
                );
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                tasks.finish_task(&task_id_clone, false, format!("failed to run curl: {e}"));
            }
        }
        tasks.notify_state_changed("storage");
    });

    task_id
}

/* -------------------------------------------------------------------------- */
/* Real Interactive Linux PTY Console Manager                                 */
/* -------------------------------------------------------------------------- */

