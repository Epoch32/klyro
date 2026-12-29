use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode};
use klyro_core::manifest::{DiskBus, VmDisk, Workload};
use klyro_core::types::{ByteSize, Identifier};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::path::Path as FsPath;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HttpWorkloadDisk {
    pub name: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default = "default_bus")]
    pub bus: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct DetectedPort {
    pub port: u16,
    pub protocol: String,
    pub scheme: String,
    pub source: String,
}

fn default_bus() -> String {
    "virtio_blk".into()
}

fn parse_bus(raw: &str) -> DiskBus {
    match raw.trim().to_ascii_lowercase().as_str() {
        "scsi" => DiskBus::Scsi,
        "nvme" => DiskBus::Nvme,
        _ => DiskBus::VirtioBlk,
    }
}

fn bus_str(bus: DiskBus) -> String {
    match bus {
        DiskBus::VirtioBlk => "virtio_blk".into(),
        DiskBus::Scsi => "scsi".into(),
        DiskBus::Nvme => "nvme".into(),
    }
}

pub(crate) fn http_vm_disks_for(wk: &Workload) -> Vec<HttpWorkloadDisk> {
    match wk {
        Workload::Vm(vm) => vm
            .disks
            .iter()
            .map(|d| {
                let actual_bytes = if d.source.starts_with('/') {
                    fs::metadata(&d.source).ok().filter(|m| m.is_file()).map(|m| m.len())
                } else {
                    None
                };
                HttpWorkloadDisk {
                    name: d.name.as_str().to_string(),
                    source: d.source.clone(),
                    size: d.size.as_ref().map(|s| {
                        format!("{}GiB", (s.as_bytes() / (1024 * 1024 * 1024)).max(1))
                    }),
                    bus: bus_str(d.bus),
                    actual_bytes,
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Validates VM data disks, auto-provisions sparse raw images under `<data_dir>/disks/`,
/// and safely grows (never shrinks) existing managed raw disks when target `size` increases.
pub(crate) fn parse_and_provision_vm_disks(
    items: Vec<HttpWorkloadDisk>,
    data_dir: &FsPath,
    workload_id: &str,
) -> Result<Vec<VmDisk>, String> {
    let mut out = Vec::with_capacity(items.len());
    let mut seen_names = BTreeSet::new();
    let disks_dir = data_dir.join("disks");

    for item in items {
        let name = Identifier::parse(item.name.trim())
            .map_err(|e| format!("invalid disk name '{}': {e}", item.name))?;
        if !seen_names.insert(name.as_str().to_string()) {
            return Err(format!("duplicate disk name '{}'", name.as_str()));
        }
        let parsed_size = match item.size.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(sz) => Some(
                ByteSize::parse(sz)
                    .map_err(|e| format!("invalid size '{sz}' for disk '{}': {e}", name.as_str()))?,
            ),
            None => None,
        };

        let raw_src = item.source.trim();
        let managed_path = disks_dir.join(format!("{workload_id}-{}.raw", name.as_str()));
        let managed_path_str = managed_path.display().to_string();
        let source = if raw_src.is_empty() || raw_src == "managed" {
            let sz = parsed_size.as_ref().ok_or_else(|| {
                format!("size is required when creating managed raw disk '{}'", name.as_str())
            })?;
            fs::create_dir_all(&disks_dir).map_err(|e| format!("mkdir disks dir: {e}"))?;
            match OpenOptions::new().create_new(true).write(true).open(&managed_path) {
                Ok(file) => {
                    file.set_len(sz.as_bytes())
                        .map_err(|e| format!("size raw disk {}: {e}", managed_path.display()))?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let file = OpenOptions::new()
                        .write(true)
                        .open(&managed_path)
                        .map_err(|oe| format!("open raw disk {}: {oe}", managed_path.display()))?;
                    let cur = file.metadata().map(|m| m.len()).unwrap_or(0);
                    if sz.as_bytes() > cur {
                        file.set_len(sz.as_bytes())
                            .map_err(|ge| format!("grow raw disk {}: {ge}", managed_path.display()))?;
                    }
                }
                Err(e) => return Err(format!("create raw disk {}: {e}", managed_path.display())),
            }
            managed_path_str
        } else {
            if raw_src.contains("..") {
                return Err(format!("invalid disk source '{raw_src}'"));
            }
            if raw_src == managed_path_str
                && let Some(sz) = parsed_size.as_ref()
                && managed_path.is_file()
            {
                let file = OpenOptions::new()
                    .write(true)
                    .open(&managed_path)
                    .map_err(|oe| format!("open raw disk {}: {oe}", managed_path.display()))?;
                let cur = file.metadata().map(|m| m.len()).unwrap_or(0);
                if sz.as_bytes() > cur {
                    file.set_len(sz.as_bytes())
                        .map_err(|ge| format!("grow raw disk {}: {ge}", managed_path.display()))?;
                }
            }
            raw_src.to_string()
        };

        out.push(VmDisk {
            name,
            source,
            size: parsed_size,
            bus: parse_bus(&item.bus),
        });
    }
    Ok(out)
}

/// Normalizes short Docker Hub image refs (e.g. `nginx:alpine` -> `docker.io/library/nginx:alpine`).
pub(crate) fn normalize_oci_image_ref(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let with_tag = if trimmed.contains(':') || trimmed.contains('@') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:latest")
    };
    let first = with_tag.split('/').next().unwrap_or("");
    if !with_tag.contains('/') {
        format!("docker.io/library/{with_tag}")
    } else if !first.contains('.') && !first.contains(':') && first != "localhost" {
        format!("docker.io/{with_tag}")
    } else {
        with_tag
    }
}

/// Pulls the latest tag of an OCI workload's image via `ctr` and recreates the container in-place.
pub(crate) async fn http_pull_recreate_oci(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let Workload::Oci(ref oci) = wk else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "image pull & recreate is only supported on OCI container workloads",
        ));
    };

    let image_ref = normalize_oci_image_ref(&oci.image);
    let task_id = svc.tasks.start_task(
        "workload.update_image",
        format!("Pull & recreate OCI '{id}' ({})", oci.image),
        &id,
    );
    let task_id_cl = task_id.clone();
    let svc_cl = svc.clone();
    let wid = id.clone();
    let wk_cl = wk.clone();
    let img_cl = image_ref.clone();

    tokio::spawn(async move {
        svc_cl
            .tasks
            .append_log(&task_id_cl, format!("$ ctr -n klyro images pull {img_cl}"), None);
        let pull = Command::new("ctr")
            .args(["-n", "klyro", "images", "pull", &img_cl])
            .output()
            .await;
        match pull {
            Ok(out) if out.status.success() => {
                svc_cl.tasks.append_log(
                    &task_id_cl,
                    format!("Pulled latest image '{img_cl}', recreating container '{wid}'…"),
                    None,
                );
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                svc_cl
                    .tasks
                    .finish_task(&task_id_cl, false, format!("ctr pull failed: {err}"));
                return;
            }
            Err(e) => {
                svc_cl
                    .tasks
                    .finish_task(&task_id_cl, false, format!("failed to run ctr: {e}"));
                return;
            }
        }

        let _ = svc_cl.workloads.stop(&wid, &wk_cl, false).await;
        let _ = Command::new("ctr")
            .args(["-n", "klyro", "tasks", "rm", "-f", &wid])
            .output()
            .await;
        let _ = Command::new("ctr")
            .args(["-n", "klyro", "containers", "rm", &wid])
            .output()
            .await;

        match svc_cl
            .workloads
            .start(&wid, &wk_cl, &svc_cl.dns_zone, false)
            .await
        {
            Ok(_) => {
                svc_cl.tasks.finish_task(
                    &task_id_cl,
                    true,
                    format!("Pulled '{img_cl}' and recreated '{wid}'"),
                );
                svc_cl.tasks.notify_state_changed("workloads");
                svc_cl.tasks.notify_state_changed("storage");
            }
            Err(e) => {
                svc_cl.tasks.finish_task(
                    &task_id_cl,
                    false,
                    format!("Pulled '{img_cl}', but restart failed: {e}"),
                );
                svc_cl.tasks.notify_state_changed("workloads");
            }
        }
    });

    Ok(Json(serde_json::json!({
        "ok": true,
        "task_id": task_id,
        "workload_id": id,
        "image": image_ref,
    })))
}

/// Extracts exposed HTTP/HTTPS ports from OCI image config JSON, `PORT` env vars, and image presets.
pub(crate) fn detect_ports_from_metadata(
    image: &str,
    env: &BTreeMap<String, String>,
    oci_config_json: Option<&str>,
) -> Vec<DetectedPort> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    let mut push_port = |port: u16, proto: &str, source: &str| {
        if port == 0 || !seen.insert(port) {
            return;
        }
        let scheme = if matches!(port, 443 | 8443 | 9443 | 8006) {
            "https"
        } else {
            "http"
        };
        out.push(DetectedPort {
            port,
            protocol: proto.to_string(),
            scheme: scheme.to_string(),
            source: source.to_string(),
        });
    };

    if let Some(raw_json) = oci_config_json
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_json)
    {
        let exposed = val
            .pointer("/config/ExposedPorts")
            .or_else(|| val.pointer("/Config/ExposedPorts"))
            .and_then(|v| v.as_object());
        if let Some(map) = exposed {
            for key in map.keys() {
                let (port_s, proto) = key.split_once('/').unwrap_or((key.as_str(), "tcp"));
                if proto.eq_ignore_ascii_case("tcp")
                    && let Ok(p) = port_s.parse::<u16>()
                {
                    push_port(p, "tcp", "oci-exposed");
                }
            }
        }
    }

    for env_key in ["PORT", "HTTP_PORT", "APP_PORT", "SERVER_PORT", "WEBUI_PORT"] {
        if let Some(v) = env.get(env_key)
            && let Ok(p) = v.trim().parse::<u16>()
        {
            push_port(p, "tcp", "env");
        }
    }

    let img_lc = image.to_ascii_lowercase();
    let presets: &[(&str, u16)] = &[
        ("jellyfin", 8096),
        ("plex", 32400),
        ("grafana", 3000),
        ("gitea", 3000),
        ("forgejo", 3000),
        ("uptime-kuma", 3001),
        ("immich", 2283),
        ("homeassistant", 8123),
        ("home-assistant", 8123),
        ("portainer", 9443),
        ("vaultwarden", 80),
        ("nextcloud", 80),
        ("nginx", 80),
        ("caddy", 80),
        ("traefik", 8080),
        ("prometheus", 9090),
        ("pihole", 80),
        ("adguard", 3000),
        ("sonarr", 8989),
        ("radarr", 7878),
        ("prowlarr", 9696),
        ("qbittorrent", 8080),
    ];
    for (needle, port) in presets {
        if img_lc.contains(needle) {
            push_port(*port, "tcp", "image-preset");
        }
    }
    out
}

async fn read_ctr_image_config_json(image_ref: &str) -> Option<String> {
    let out = Command::new("ctr")
        .args(["-n", "klyro", "images", "inspect", image_ref])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let digest = val.pointer("/Target/digest").and_then(|v| v.as_str())?;
    let raw = Command::new("ctr")
        .args(["-n", "klyro", "content", "get", digest])
        .output()
        .await
        .ok()?;
    if !raw.status.success() {
        return None;
    }
    let manifest: serde_json::Value = serde_json::from_slice(&raw.stdout).ok()?;
    let cfg_digest = manifest.pointer("/config/digest").and_then(|v| v.as_str())?;
    let cfg_raw = Command::new("ctr")
        .args(["-n", "klyro", "content", "get", cfg_digest])
        .output()
        .await
        .ok()?;
    cfg_raw
        .status
        .success()
        .then(|| String::from_utf8_lossy(&cfg_raw.stdout).into_owned())
}

pub(crate) async fn http_detect_workload_ports(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;

    let ports = match &wk {
        Workload::Oci(oci) => {
            let norm = normalize_oci_image_ref(&oci.image);
            let cfg_json = read_ctr_image_config_json(&norm).await;
            detect_ports_from_metadata(&oci.image, &oci.env, cfg_json.as_deref())
        }
        Workload::Vm(vm) => detect_ports_from_metadata(&vm.image, &BTreeMap::new(), None),
        Workload::Lxc(lxc) => detect_ports_from_metadata(&lxc.template, &BTreeMap::new(), None),
    };
    let suggested_port = ports.first().map(|p| p.port);
    let suggested_scheme = ports
        .first()
        .map(|p| p.scheme.as_str())
        .unwrap_or("http");

    Ok(Json(serde_json::json!({
        "workload_id": id,
        "suggested_port": suggested_port,
        "suggested_scheme": suggested_scheme,
        "ports": ports,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_short_oci_image_refs() {
        assert_eq!(normalize_oci_image_ref("nginx:alpine"), "docker.io/library/nginx:alpine");
        assert_eq!(normalize_oci_image_ref("redis"), "docker.io/library/redis:latest");
        assert_eq!(
            normalize_oci_image_ref("jellyfin/jellyfin:latest"),
            "docker.io/jellyfin/jellyfin:latest"
        );
        assert_eq!(
            normalize_oci_image_ref("ghcr.io/linuxserver/plex:latest"),
            "ghcr.io/linuxserver/plex:latest"
        );
    }

    #[test]
    fn detects_ports_from_oci_config_env_and_presets() {
        let cfg = r#"{"config":{"ExposedPorts":{"8096/tcp":{},"7359/udp":{}}}}"#;
        let mut env = BTreeMap::new();
        env.insert("PORT".into(), "8443".into());
        let ports = detect_ports_from_metadata("ghcr.io/jellyfin/jellyfin:latest", &env, Some(cfg));
        assert_eq!(ports[0].port, 8096);
        assert_eq!(ports[0].source, "oci-exposed");
        assert_eq!(ports[1].port, 8443);
        assert_eq!(ports[1].scheme, "https");
        assert_eq!(ports[1].source, "env");
    }

    #[test]
    fn provisions_managed_sparse_vm_disk_and_rejects_duplicates() {
        let dir = std::env::temp_dir().join(format!(
            "klyro-vm-disks-test-{}",
            crate::system::now_unix_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        let disks = parse_and_provision_vm_disks(
            vec![
                HttpWorkloadDisk {
                    name: "data0".into(),
                    source: "managed".into(),
                    size: Some("1GiB".into()),
                    bus: "nvme".into(),
                    actual_bytes: None,
                },
                HttpWorkloadDisk {
                    name: "archive".into(),
                    source: "zfs://tank/vm_archive".into(),
                    size: None,
                    bus: "virtio_blk".into(),
                    actual_bytes: None,
                },
            ],
            &dir,
            "app_vm",
        )
        .unwrap();
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].bus, DiskBus::Nvme);
        let raw_path = dir.join("disks").join("app_vm-data0.raw");
        assert!(raw_path.is_file());
        assert_eq!(fs::metadata(&raw_path).unwrap().len(), 1024 * 1024 * 1024);

        // Growing an existing managed disk increases its size; smaller size never shrinks it.
        parse_and_provision_vm_disks(
            vec![HttpWorkloadDisk {
                name: "data0".into(),
                source: "managed".into(),
                size: Some("2GiB".into()),
                bus: "nvme".into(),
                actual_bytes: None,
            }],
            &dir,
            "app_vm",
        )
        .unwrap();
        assert_eq!(fs::metadata(&raw_path).unwrap().len(), 2 * 1024 * 1024 * 1024);

        parse_and_provision_vm_disks(
            vec![HttpWorkloadDisk {
                name: "data0".into(),
                source: raw_path.display().to_string(),
                size: Some("1GiB".into()),
                bus: "nvme".into(),
                actual_bytes: None,
            }],
            &dir,
            "app_vm",
        )
        .unwrap();
        assert_eq!(fs::metadata(&raw_path).unwrap().len(), 2 * 1024 * 1024 * 1024);

        let dup = parse_and_provision_vm_disks(
            vec![
                HttpWorkloadDisk {
                    name: "data0".into(),
                    source: "zfs://tank/a".into(),
                    size: None,
                    bus: "scsi".into(),
                    actual_bytes: None,
                },
                HttpWorkloadDisk {
                    name: "data0".into(),
                    source: "zfs://tank/b".into(),
                    size: None,
                    bus: "scsi".into(),
                    actual_bytes: None,
                },
            ],
            &dir,
            "app_vm",
        );
        assert!(dup.unwrap_err().contains("duplicate disk name"));
        let _ = fs::remove_dir_all(&dir);
    }
}
