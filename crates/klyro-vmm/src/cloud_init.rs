use crate::iso9660::build_joliet_iso;
use crate::vm_mount_tag;
use klyro_core::manifest::{MountMode, MountSpec, VmmKind};
use klyro_core::types::MountMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

/// Host/cloud shared filesystem mounted inside a Linux VM via Cloud-Init `bootcmd` + `/etc/fstab`.
#[derive(Debug, Clone)]
pub struct CloudInitMount {
    pub tag: String,
    pub guest_path: String,
    pub fs_type: String,
    pub options: String,
}

/// Builds guest auto-mount directives matching the hypervisor's VirtIO-FS / 9p tags.
pub fn build_guest_mounts(vmm: VmmKind, mounts: &MountMap<MountSpec>) -> Vec<CloudInitMount> {
    mounts
        .iter()
        .enumerate()
        .map(|(idx, (guest_path, spec))| {
            let tag = vm_mount_tag(vmm, idx, guest_path.as_str());
            let is_ro = matches!(spec.mode, MountMode::Ro);
            let (fs_type, options) = match vmm {
                VmmKind::CloudHypervisor => (
                    "virtiofs".to_string(),
                    if is_ro { "nofail,ro".into() } else { "nofail".into() },
                ),
                VmmKind::Qemu => (
                    "9p".to_string(),
                    if is_ro {
                        "trans=virtio,version=9p2000.L,msize=104857600,nofail,ro".into()
                    } else {
                        "trans=virtio,version=9p2000.L,msize=104857600,nofail".into()
                    },
                ),
            };
            CloudInitMount {
                tag,
                guest_path: guest_path.as_str().to_string(),
                fs_type,
                options,
            }
        })
        .collect()
}

/// Structured Cloud-Init configuration stored inside `VmWorkload.cloud_init`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudInitConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_true")]
    pub ssh_pwauth: bool,
    #[serde(default)]
    pub ssh_authorized_keys: Vec<String>,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub runcmd: Vec<String>,
    #[serde(default)]
    pub timezone: String,
    #[serde(default)]
    pub use_dhcp: bool,
    #[serde(default)]
    pub nameservers: Vec<String>,
    #[serde(default)]
    pub custom_user_data: String,
    #[serde(skip)]
    pub guest_mounts: Vec<CloudInitMount>,
}

fn default_true() -> bool {
    true
}

impl CloudInitConfig {
    pub fn from_manifest_map(map: &BTreeMap<String, serde_json::Value>) -> Self {
        let val = serde_json::Value::Object(
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        );
        serde_json::from_value(val).unwrap_or_default()
    }

    pub fn to_manifest_map(&self) -> BTreeMap<String, serde_json::Value> {
        let Ok(serde_json::Value::Object(obj)) = serde_json::to_value(self) else {
            return BTreeMap::new();
        };
        obj.into_iter().collect()
    }

    /// Returns true if user-facing cloud-init settings are configured.
    pub fn has_user_config(&self) -> bool {
        self.enabled
            || !self.username.trim().is_empty()
            || !self.password.is_empty()
            || !self.ssh_authorized_keys.is_empty()
            || !self.packages.is_empty()
            || !self.runcmd.is_empty()
            || !self.custom_user_data.trim().is_empty()
            || !self.hostname.trim().is_empty()
    }

    /// Returns true if any meaningful cloud-init field or guest mount is populated.
    pub fn is_active(&self) -> bool {
        self.has_user_config() || !self.guest_mounts.is_empty()
    }
}

/// Secondary NIC parameters injected into NoCloud `network-config` (without a duplicate default route).
#[derive(Debug, Clone)]
pub struct CloudInitExtraNic {
    pub mac_address: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
}

/// Network parameters injected into NoCloud `network-config` (Netplan v2).
#[derive(Debug, Clone)]
pub struct CloudInitNet {
    pub mac_address: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub search_domains: Vec<String>,
    pub extra_nics: Vec<CloudInitExtraNic>,
}

/// Renders NoCloud `meta-data`, `user-data`, and `network-config` and writes a
/// pure-Rust ISO 9660 + Joliet seed image with volume label `cidata`.
pub fn write_nocloud_seed_iso(
    dest_path: &Path,
    instance_id: &str,
    cfg: &CloudInitConfig,
    net: &CloudInitNet,
) -> Result<(), std::io::Error> {
    let hostname = if cfg.hostname.trim().is_empty() {
        instance_id.replace('_', "-")
    } else {
        cfg.hostname.trim().to_string()
    };

    let user_data = render_user_data(&hostname, cfg);
    let network_config = render_network_config(cfg, net);
    // Include a deterministic hash of user_data + network_config in instance-id so editing
    // Cloud-Init settings and restarting the VM re-applies them cleanly without wiping the disk.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in user_data.as_bytes().iter().chain(network_config.as_bytes()) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let meta_data = format!(
        "instance-id: {instance_id}-{h:08x}\nlocal-hostname: {hostname}\n"
    );

    let iso_bytes = build_joliet_iso(
        "cidata",
        &[
            ("meta-data", meta_data.as_bytes()),
            ("user-data", user_data.as_bytes()),
            ("network-config", network_config.as_bytes()),
        ],
    );

    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest_path.with_extension("iso.part");
    fs::write(&tmp, iso_bytes)?;
    fs::rename(&tmp, dest_path)?;
    Ok(())
}

fn append_guest_mount_bootcmd(out: &mut String, mounts: &[CloudInitMount]) {
    if mounts.is_empty() {
        return;
    }
    out.push_str("bootcmd:\n");
    for m in mounts {
        let modprobe = if m.fs_type == "virtiofs" {
            "modprobe virtiofs 2>/dev/null || true"
        } else {
            "modprobe 9pnet_virtio 9p 2>/dev/null || true"
        };
        let gp = m.guest_path.replace('\'', "'\\''");
        let tag = m.tag.replace('\'', "'\\''");
        let marker = format!("# klyro-mount:{tag}");
        let fstab_line = format!("{} {} {} {} 0 0 {}", m.tag, m.guest_path, m.fs_type, m.options, marker);
        let fstab_esc = fstab_line.replace('\'', "'\\''");
        let script = format!(
            "{modprobe}; mkdir -p '{gp}'; \
             grep -vF '{marker}' /etc/fstab > /etc/fstab.klyro.tmp 2>/dev/null || true; \
             printf '%s\\n' '{fstab_esc}' >> /etc/fstab.klyro.tmp && mv /etc/fstab.klyro.tmp /etc/fstab; \
             mountpoint -q '{gp}' || mount -t {} -o {} '{tag}' '{gp}' || true",
            m.fs_type, m.options
        );
        out.push_str(&format!("  - [sh, -c, {}]\n", yaml_quote(&script)));
    }
}

pub fn render_user_data(hostname: &str, cfg: &CloudInitConfig) -> String {
    let custom = cfg.custom_user_data.trim();
    if custom.starts_with("#cloud-config") {
        let mut out = format!("{custom}\n");
        if !cfg.guest_mounts.is_empty() && !custom.contains("\nbootcmd:") && !custom.starts_with("bootcmd:") {
            append_guest_mount_bootcmd(&mut out, &cfg.guest_mounts);
        }
        return out;
    }

    let mut out = String::from("#cloud-config\n");
    if !cfg.has_user_config() {
        append_guest_mount_bootcmd(&mut out, &cfg.guest_mounts);
        return out;
    }
    out.push_str(&format!("hostname: {}\n", yaml_quote(hostname)));
    out.push_str("manage_etc_hosts: true\n");

    if !cfg.timezone.trim().is_empty() {
        out.push_str(&format!("timezone: {}\n", yaml_quote(cfg.timezone.trim())));
    }

    let user = if cfg.username.trim().is_empty() {
        "klyro"
    } else {
        cfg.username.trim()
    };

    out.push_str(&format!("ssh_pwauth: {}\n", if cfg.ssh_pwauth { "true" } else { "false" }));
    out.push_str("users:\n");
    out.push_str("  - default\n");
    out.push_str(&format!("  - name: {}\n", yaml_quote(user)));
    out.push_str("    groups: [sudo, adm]\n");
    out.push_str("    sudo: ALL=(ALL) NOPASSWD:ALL\n");
    out.push_str("    shell: /bin/bash\n");
    if !cfg.password.is_empty() {
        out.push_str("    lock_passwd: false\n");
        out.push_str(&format!("    plain_text_passwd: {}\n", yaml_quote(&cfg.password)));
    } else {
        out.push_str("    lock_passwd: true\n");
    }

    let keys: Vec<&str> = cfg
        .ssh_authorized_keys
        .iter()
        .map(|k| k.trim())
        .filter(|k| !k.is_empty())
        .collect();
    if !keys.is_empty() {
        out.push_str("    ssh_authorized_keys:\n");
        for k in &keys {
            out.push_str(&format!("      - {}\n", yaml_quote(k)));
        }
    }

    if !cfg.password.is_empty() {
        out.push_str("chpasswd:\n");
        out.push_str("  expire: false\n");
        out.push_str("  users:\n");
        out.push_str(&format!("    - name: {}\n", yaml_quote(user)));
        out.push_str(&format!("      password: {}\n", yaml_quote(&cfg.password)));
        out.push_str("      type: text\n");
    }

    let pkgs: Vec<&str> = cfg
        .packages
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if !pkgs.is_empty() {
        out.push_str("package_update: true\n");
        out.push_str("packages:\n");
        for p in &pkgs {
            out.push_str(&format!("  - {}\n", yaml_quote(p)));
        }
    }

    let cmds: Vec<&str> = cfg
        .runcmd
        .iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .collect();
    if !cmds.is_empty() {
        out.push_str("runcmd:\n");
        for c in &cmds {
            out.push_str(&format!("  - {}\n", yaml_quote(c)));
        }
    }

    append_guest_mount_bootcmd(&mut out, &cfg.guest_mounts);

    if !custom.is_empty() {
        out.push('\n');
        out.push_str(custom);
        out.push('\n');
    }

    out
}

pub fn render_network_config(cfg: &CloudInitConfig, net: &CloudInitNet) -> String {
    let mut out = String::from("version: 2\nethernets:\n  klyro0:\n");
    out.push_str("    match:\n");
    out.push_str(&format!("      macaddress: {}\n", yaml_quote(&net.mac_address)));
    if cfg.use_dhcp {
        out.push_str("    dhcp4: true\n");
    } else {
        out.push_str("    dhcp4: false\n");
        out.push_str(&format!("    addresses:\n      - {}/{}\n", net.ip, net.prefix_len));
        out.push_str(&format!(
            "    routes:\n      - to: 0.0.0.0/0\n        via: {}\n",
            net.gateway
        ));
        let dns: Vec<&str> = cfg
            .nameservers
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        out.push_str("    nameservers:\n");
        let searches: Vec<&str> = if net.search_domains.is_empty() {
            vec!["klyro", "vm.klyro", "lxc.klyro", "oci.klyro"]
        } else {
            net.search_domains.iter().map(|s| s.as_str()).collect()
        };
        out.push_str("      search:\n");
        for dom in searches {
            out.push_str(&format!("        - {}\n", yaml_quote(dom)));
        }
        out.push_str("      addresses:\n");
        if dns.is_empty() {
            // Point guests at the Klyro SDN gateway (`dnsmasq` on `:53`) for internal `.klyro`
            // resolution, with 1.1.1.1 fallback so guests still have internet if dnsmasq is off.
            out.push_str(&format!("        - {}\n", net.gateway));
            out.push_str("        - 1.1.1.1\n");
        } else {
            for ns in dns {
                out.push_str(&format!("        - {}\n", yaml_quote(ns)));
            }
        }
    }
    for (idx, extra) in net.extra_nics.iter().enumerate() {
        let nic_name = format!("klyro{}", idx + 1);
        out.push_str(&format!("  {nic_name}:\n"));
        out.push_str("    match:\n");
        out.push_str(&format!(
            "      macaddress: {}\n",
            yaml_quote(&extra.mac_address)
        ));
        if cfg.use_dhcp {
            out.push_str("    dhcp4: true\n");
            out.push_str("    dhcp4-overrides:\n");
            out.push_str("      use-routes: false\n");
            out.push_str("      use-dns: false\n");
        } else {
            out.push_str("    dhcp4: false\n");
            out.push_str(&format!(
                "    addresses:\n      - {}/{}\n",
                extra.ip, extra.prefix_len
            ));
        }
    }
    out
}

fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\'', "''");
    format!("'{escaped}'")
}
