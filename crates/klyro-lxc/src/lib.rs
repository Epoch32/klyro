use klyro_core::manifest::{LxcWorkload, MountMode};
use std::fmt::Write as _;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LxcError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid mount source '{0}'")]
    InvalidMountSource(String),
}

#[derive(Debug, Clone)]
pub struct LxcExtraNic {
    pub bridge: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
}

#[derive(Debug, Clone)]
pub struct LxcNetConfig {
    pub bridge: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub resolv_conf: Option<PathBuf>,
    pub extra_nics: Vec<LxcExtraNic>,
}

#[derive(Debug, Clone)]
pub struct LxcHostPaths {
    pub lxc_root: PathBuf,
    pub fuse_mount_root: PathBuf,
    pub ffmpeg_shim_bin: PathBuf,
}

impl Default for LxcHostPaths {
    fn default() -> Self {
        Self {
            lxc_root: PathBuf::from("/var/lib/klyro/lxc"),
            fuse_mount_root: PathBuf::from("/run/klyro/fuse"),
            ffmpeg_shim_bin: PathBuf::from("/usr/local/libexec/klyro/klyro-ffmpeg"),
        }
    }
}

pub fn resolve_mount_source(source: &str, paths: &LxcHostPaths) -> Result<String, LxcError> {
    if let Some(offload_id) = source.strip_prefix("offload.") {
        return Ok(paths.fuse_mount_root.join(offload_id).display().to_string());
    }
    if let Some(host_path) = source.strip_prefix("host://") {
        return Ok(host_path.to_string());
    }
    if let Some(dataset) = source.strip_prefix("zfs://") {
        return Ok(format!("/{dataset}"));
    }
    Err(LxcError::InvalidMountSource(source.into()))
}

/// Renders a hardened LXC 5 container config with cgroups v2 limits, SDN veth, and offload hooks.
pub fn render_lxc_config(
    id: &str,
    spec: &LxcWorkload,
    net: &LxcNetConfig,
    paths: &LxcHostPaths,
) -> Result<String, LxcError> {
    let mut cfg = String::new();
    let rootfs = paths.lxc_root.join(id).join("rootfs");

    let _ = writeln!(cfg, "lxc.uts.name = {id}");
    let _ = writeln!(cfg, "lxc.rootfs.path = dir:{}", rootfs.display());

    if spec.unprivileged {
        let _ = writeln!(cfg, "lxc.idmap = u 0 100000 65536");
        let _ = writeln!(cfg, "lxc.idmap = g 0 100000 65536");
    }

    let cpu_quota_us = spec.resources.vcpus as u64 * 100_000;
    let _ = writeln!(cfg, "lxc.cgroup2.cpu.max = {cpu_quota_us} 100000");
    let _ = writeln!(cfg, "lxc.cgroup2.memory.max = {}", spec.resources.memory.as_bytes());

    let _ = writeln!(cfg, "lxc.net.0.type = veth");
    let _ = writeln!(cfg, "lxc.net.0.link = {}", net.bridge);
    let _ = writeln!(cfg, "lxc.net.0.flags = up");
    let _ = writeln!(cfg, "lxc.net.0.ipv4.address = {}/{}", net.ip, net.prefix_len);
    let _ = writeln!(cfg, "lxc.net.0.ipv4.gateway = {}", net.gateway);

    for (idx, extra) in net.extra_nics.iter().enumerate() {
        let n = idx + 1;
        let _ = writeln!(cfg, "lxc.net.{n}.type = veth");
        let _ = writeln!(cfg, "lxc.net.{n}.link = {}", extra.bridge);
        let _ = writeln!(cfg, "lxc.net.{n}.flags = up");
        let _ = writeln!(
            cfg,
            "lxc.net.{n}.ipv4.address = {}/{}",
            extra.ip, extra.prefix_len
        );
    }

    if let Some(resolv) = &net.resolv_conf {
        let _ = writeln!(
            cfg,
            "lxc.mount.entry = {} etc/resolv.conf none bind,ro,create=file 0 0",
            resolv.display()
        );
    }

    for (guest_path, mount) in spec.mounts.iter() {
        let host_src = resolve_mount_source(&mount.source, paths)?;
        let rel_dest = guest_path.as_str().trim_start_matches('/');
        let mode = match mount.mode {
            MountMode::Rw => "rw",
            MountMode::Ro => "ro",
        };
        let _ = writeln!(
            cfg,
            "lxc.mount.entry = {host_src} {rel_dest} none bind,{mode},create=dir 0 0"
        );
    }

    if let Some(ffmpeg) = &spec.offload_hooks.ffmpeg_shim {
        let _ = writeln!(
            cfg,
            "lxc.mount.entry = {} usr/local/bin/ffmpeg none bind,ro,create=file 0 0",
            paths.ffmpeg_shim_bin.display()
        );
        let _ = writeln!(cfg, "lxc.environment = KLYRO_FFMPEG_ROUTE={}", ffmpeg.offload_id());
    }

    if let Some(s3) = &spec.offload_hooks.s3_env_inject {
        let _ = writeln!(cfg, "lxc.environment = AWS_ENDPOINT_URL=http://s3.offload.klyro");
        let _ = writeln!(cfg, "lxc.environment = KLYRO_S3_ROUTE={}", s3.offload_id());
    }

    Ok(cfg)
}

pub fn plan_lxc_start(id: &str, paths: &LxcHostPaths) -> Vec<String> {
    vec![
        "lxc-start".into(),
        "-P".into(),
        paths.lxc_root.display().to_string(),
        "-n".into(),
        id.into(),
        "-d".into(),
    ]
}

pub fn plan_lxc_stop(id: &str, paths: &LxcHostPaths) -> Vec<String> {
    vec![
        "lxc-stop".into(),
        "-P".into(),
        paths.lxc_root.display().to_string(),
        "-n".into(),
        id.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_core::manifest::{MountSpec, OffloadHooks, Resources};
    use klyro_core::types::{ByteSize, MountMap, MountPath, NetworkRef, OffloadRef};

    #[test]
    fn renders_unprivileged_lxc_with_tiered_mount_and_ffmpeg_shim() {
        let mut mounts = MountMap::default();
        mounts.insert(
            MountPath::parse("/media").unwrap(),
            MountSpec {
                source: "offload.tiered_media_fs".into(),
                mode: MountMode::Ro,
            },
        );
        let spec = LxcWorkload {
            template: "debian-12".into(),
            unprivileged: true,
            rootfs_size: Some(ByteSize::parse("40GiB").unwrap()),
            network: NetworkRef::parse("sdn.default").unwrap(),
            extra_networks: Vec::new(),
            dns_name: None,
            resources: Resources {
                vcpus: 4,
                memory: ByteSize::parse("4GiB").unwrap(),
                gpu: None,
                pci_passthrough: Vec::new(),
            },
            mounts,
            offload_hooks: OffloadHooks {
                ffmpeg_shim: Some(OffloadRef::parse("offload.video_transcode").unwrap()),
                s3_env_inject: None,
            },
            start_on_boot: false,
            target_node: None,
        };

        let net = LxcNetConfig {
            bridge: "nxbr0".into(),
            ip: Ipv4Addr::new(10, 88, 0, 12),
            prefix_len: 24,
            gateway: Ipv4Addr::new(10, 88, 0, 1),
            resolv_conf: Some(PathBuf::from("/var/lib/klyro/run/dns/resolv.conf")),
            extra_nics: vec![LxcExtraNic {
                bridge: "br-vlan20".into(),
                ip: Ipv4Addr::new(10, 42, 20, 12),
                prefix_len: 24,
            }],
        };

        let cfg = render_lxc_config("media_ct", &spec, &net, &LxcHostPaths::default()).unwrap();
        assert!(cfg.contains("lxc.idmap = u 0 100000 65536"));
        assert!(cfg.contains("lxc.net.1.link = br-vlan20"));
        assert!(cfg.contains("lxc.net.1.ipv4.address = 10.42.20.12/24"));
        assert!(cfg.contains("lxc.cgroup2.cpu.max = 400000 100000"));
        assert!(cfg.contains("/run/klyro/fuse/tiered_media_fs media none bind,ro,create=dir"));
        assert!(cfg.contains("usr/local/bin/ffmpeg none bind,ro,create=file"));
        assert!(cfg.contains("KLYRO_FFMPEG_ROUTE=video_transcode"));
        assert!(cfg.contains("/var/lib/klyro/run/dns/resolv.conf etc/resolv.conf none bind,ro,create=file"));
    }
}
