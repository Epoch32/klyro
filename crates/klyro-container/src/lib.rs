pub mod compose;

pub use compose::import_docker_compose_yaml;

use klyro_core::manifest::{MountMode, OciWorkload};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ContainerError {
    #[error("invalid mount source '{0}'")]
    InvalidMountSource(String),

    #[error("docker-compose import error: {0}")]
    ComposeImport(String),
}

#[derive(Debug, Clone)]
pub struct OciHostConfig {
    pub containerd_namespace: String,
    pub oci_runtime: String,
    pub fuse_mount_root: PathBuf,
    pub ffmpeg_shim_bin: PathBuf,
}

impl Default for OciHostConfig {
    fn default() -> Self {
        Self {
            containerd_namespace: "klyro".into(),
            oci_runtime: "io.containerd.youki.v1".into(),
            fuse_mount_root: PathBuf::from("/run/klyro/fuse"),
            ffmpeg_shim_bin: PathBuf::from("/usr/local/libexec/klyro/klyro-ffmpeg"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContainerLaunchPlan {
    pub binary: String,
    pub args: Vec<String>,
}

fn resolve_mount_source(source: &str, cfg: &OciHostConfig) -> Result<String, ContainerError> {
    if let Some(offload_id) = source.strip_prefix("offload.") {
        return Ok(cfg.fuse_mount_root.join(offload_id).display().to_string());
    }
    if let Some(host_path) = source.strip_prefix("host://") {
        return Ok(host_path.to_string());
    }
    if let Some(dataset) = source.strip_prefix("zfs://") {
        return Ok(format!("/{dataset}"));
    }
    Err(ContainerError::InvalidMountSource(source.into()))
}

/// Plans a `containerd` (`ctr`) launch command using the Rust `youki` OCI runtime + offload hooks.
pub fn plan_oci_launch(
    id: &str,
    spec: &OciWorkload,
    cfg: &OciHostConfig,
) -> Result<ContainerLaunchPlan, ContainerError> {
    let mut args = vec![
        "--namespace".into(),
        cfg.containerd_namespace.clone(),
        "run".into(),
        "--detach".into(),
        "--runtime".into(),
        cfg.oci_runtime.clone(),
        "--memory-limit".into(),
        spec.resources.memory.as_bytes().to_string(),
        "--cpus".into(),
        spec.resources.vcpus.to_string(),
    ];

    if spec.resources.gpu.is_some() {
        args.push("--device".into());
        args.push("/dev/dri".into());
    }

    for (k, v) in &spec.env {
        args.push("--env".into());
        args.push(format!("{k}={v}"));
    }

    for (guest_path, mount) in spec.mounts.iter() {
        let src = resolve_mount_source(&mount.source, cfg)?;
        let ro = matches!(mount.mode, MountMode::Ro);
        let opts = if ro { "rbind:ro" } else { "rbind:rw" };
        args.push("--mount".into());
        args.push(format!("type=bind,src={src},dst={guest_path},options={opts}"));
    }

    if let Some(ffmpeg) = &spec.offload_hooks.ffmpeg_shim {
        args.push("--mount".into());
        args.push(format!(
            "type=bind,src={},dst=/usr/local/bin/ffmpeg,options=rbind:ro",
            cfg.ffmpeg_shim_bin.display()
        ));
        args.push("--env".into());
        args.push(format!("KLYRO_FFMPEG_ROUTE={}", ffmpeg.offload_id()));
    }

    if let Some(s3) = &spec.offload_hooks.s3_env_inject {
        args.push("--env".into());
        args.push("AWS_ENDPOINT_URL=http://s3.offload.klyro".into());
        args.push("--env".into());
        args.push(format!("KLYRO_S3_ROUTE={}", s3.offload_id()));
    }

    args.push(spec.image.clone());
    args.push(id.to_string());

    if let Some(cmd) = &spec.command {
        args.extend(cmd.iter().cloned());
    }

    Ok(ContainerLaunchPlan {
        binary: "ctr".into(),
        args,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_core::manifest::{OffloadHooks, Resources, RestartPolicy, Workload};
    use klyro_core::types::{ByteSize, MountMap, MountPath, NetworkRef, OffloadRef};
    use std::collections::BTreeMap;

    #[test]
    fn oci_plan_wires_youki_gpu_tiered_mount_and_offload_hooks() {
        let mut mounts = MountMap::default();
        mounts.insert(
            MountPath::parse("/media").unwrap(),
            klyro_core::manifest::MountSpec {
                source: "offload.tiered_media_fs".into(),
                mode: MountMode::Ro,
            },
        );
        let spec = OciWorkload {
            image: "ghcr.io/jellyfin/jellyfin:latest".into(),
            command: None,
            env: BTreeMap::new(),
            restart: RestartPolicy::UnlessStopped,
            network: NetworkRef::parse("sdn.default").unwrap(),
            dns_name: None,
            resources: Resources {
                vcpus: 4,
                memory: ByteSize::parse("4GiB").unwrap(),
                gpu: Some("local.gpu0".into()),
                pci_passthrough: Vec::new(),
            },
            mounts,
            offload_hooks: OffloadHooks {
                ffmpeg_shim: Some(OffloadRef::parse("offload.video_transcode").unwrap()),
                s3_env_inject: Some(OffloadRef::parse("offload.media_objects").unwrap()),
            },
            start_on_boot: false,
            target_node: None,
        };

        let plan = plan_oci_launch("jellyfin", &spec, &OciHostConfig::default()).unwrap();
        assert_eq!(plan.binary, "ctr");
        assert!(plan.args.iter().any(|a| a == "io.containerd.youki.v1"));
        assert!(plan.args.iter().any(|a| a == "/dev/dri"));
        assert!(plan
            .args
            .iter()
            .any(|a| a.contains("src=/run/klyro/fuse/tiered_media_fs,dst=/media,options=rbind:ro")));
        assert!(plan.args.iter().any(|a| a == "KLYRO_FFMPEG_ROUTE=video_transcode"));
        assert!(plan.args.iter().any(|a| a == "AWS_ENDPOINT_URL=http://s3.offload.klyro"));
    }

    #[test]
    fn imports_docker_compose_yaml_to_valid_klyro_manifest() {
        let compose = r#"
services:
  jellyfin:
    image: ghcr.io/jellyfin/jellyfin:latest
    restart: unless-stopped
    environment:
      - TZ=America/Chicago
      - PUID=1000
    volumes:
      - /srv/media:/media:ro
      - jellyfin_cfg:/config
  redis:
    image: redis:7-alpine
    restart: always
"#;
        let manifest = import_docker_compose_yaml(compose, "sdn.default").unwrap();
        assert_eq!(manifest.workload.len(), 2);

        let toml_out = toml::to_string_pretty(&manifest).unwrap();
        let reparsed: klyro_core::manifest::WorkloadsManifest = toml::from_str(&toml_out).unwrap();
        let jf = reparsed
            .workload
            .get(&klyro_core::types::Identifier::parse("jellyfin").unwrap())
            .unwrap();
        match jf {
            Workload::Oci(oci) => {
                assert_eq!(oci.image, "ghcr.io/jellyfin/jellyfin:latest");
                assert_eq!(oci.env.get("TZ").map(String::as_str), Some("America/Chicago"));
                assert_eq!(oci.mounts.len(), 2);
            }
            _ => panic!("expected OCI workload"),
        }
    }
}
