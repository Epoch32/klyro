use crate::vm_mount_tag;
use klyro_core::manifest::{MountMode, MountSpec, VmmKind};
use klyro_core::types::MountMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

const SECTOR_SIZE: usize = 2048;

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

/// Network parameters injected into NoCloud `network-config` (Netplan v2).
#[derive(Debug, Clone)]
pub struct CloudInitNet {
    pub mac_address: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub search_domains: Vec<String>,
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
    out
}

fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\'', "''");
    format!("'{escaped}'")
}

/* -------------------------------------------------------------------------- */
/* Pure-Rust ISO 9660 + Joliet (Level 3) Single-Directory Image Builder       */
/* -------------------------------------------------------------------------- */

fn write_both_u16(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
    buf[off + 2..off + 4].copy_from_slice(&val.to_be_bytes());
}

fn write_both_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    buf[off + 4..off + 8].copy_from_slice(&val.to_be_bytes());
}

fn encode_utf16be(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

fn iso9660_short_name(name: &str) -> Vec<u8> {
    let mut base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .take(8)
        .collect();
    base.push_str(".;1");
    base.into_bytes()
}

fn build_dir_record(lba: u32, size: u32, is_dir: bool, file_id: &[u8]) -> Vec<u8> {
    let mut len = 33 + file_id.len();
    if len % 2 != 0 {
        len += 1;
    }
    let mut rec = vec![0u8; len];
    rec[0] = len as u8;
    write_both_u32(&mut rec, 2, lba);
    write_both_u32(&mut rec, 10, size);
    // Recording date: 2026-01-01 00:00:00 UTC
    rec[18] = 126; // years since 1900
    rec[19] = 1;
    rec[20] = 1;
    rec[25] = if is_dir { 0x02 } else { 0x00 };
    write_both_u16(&mut rec, 28, 1); // volume sequence number
    rec[32] = file_id.len() as u8;
    rec[33..33 + file_id.len()].copy_from_slice(file_id);
    rec
}

fn build_path_table(root_lba: u32, big_endian: bool) -> Vec<u8> {
    let mut pt = vec![0u8; 10];
    pt[0] = 1; // name length = 1 (root)
    pt[1] = 0; // ext attr len
    if big_endian {
        pt[2..6].copy_from_slice(&root_lba.to_be_bytes());
        pt[6..8].copy_from_slice(&1u16.to_be_bytes());
    } else {
        pt[2..6].copy_from_slice(&root_lba.to_le_bytes());
        pt[6..8].copy_from_slice(&1u16.to_le_bytes());
    }
    pt[8] = 0; // root identifier
    pt[9] = 0; // pad
    pt
}

fn build_joliet_iso(volume_label: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    const PVD_LBA: u32 = 16;
    const SVD_LBA: u32 = 17;
    const TERM_LBA: u32 = 18;
    const PRI_ROOT_LBA: u32 = 19;
    const JOL_ROOT_LBA: u32 = 20;
    const PRI_PT_L_LBA: u32 = 21;
    const PRI_PT_M_LBA: u32 = 22;
    const JOL_PT_L_LBA: u32 = 23;
    const JOL_PT_M_LBA: u32 = 24;
    const FIRST_DATA_LBA: u32 = 25;

    // Assign contiguous sector LBAs for each file
    let mut file_extents: Vec<(&str, &[u8], u32)> = Vec::with_capacity(files.len());
    let mut next_lba = FIRST_DATA_LBA;
    for &(name, data) in files {
        let sectors = data.len().div_ceil(SECTOR_SIZE).max(1) as u32;
        file_extents.push((name, data, next_lba));
        next_lba += sectors;
    }
    let total_sectors = next_lba;

    // Build Primary & Joliet root directory sectors (each fits well inside 1 sector)
    let mut pri_root = vec![0u8; SECTOR_SIZE];
    let mut jol_root = vec![0u8; SECTOR_SIZE];

    let mut pri_pos = 0usize;
    let mut jol_pos = 0usize;

    for rec in [
        build_dir_record(PRI_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]),
        build_dir_record(PRI_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x01]),
    ] {
        pri_root[pri_pos..pri_pos + rec.len()].copy_from_slice(&rec);
        pri_pos += rec.len();
    }
    for rec in [
        build_dir_record(JOL_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]),
        build_dir_record(JOL_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x01]),
    ] {
        jol_root[jol_pos..jol_pos + rec.len()].copy_from_slice(&rec);
        jol_pos += rec.len();
    }

    for &(name, data, lba) in &file_extents {
        let pri_id = iso9660_short_name(name);
        let pri_rec = build_dir_record(lba, data.len() as u32, false, &pri_id);
        pri_root[pri_pos..pri_pos + pri_rec.len()].copy_from_slice(&pri_rec);
        pri_pos += pri_rec.len();

        let jol_id = encode_utf16be(name);
        let jol_rec = build_dir_record(lba, data.len() as u32, false, &jol_id);
        jol_root[jol_pos..jol_pos + jol_rec.len()].copy_from_slice(&jol_rec);
        jol_pos += jol_rec.len();
    }

    let mut img = vec![0u8; total_sectors as usize * SECTOR_SIZE];

    // Primary Volume Descriptor (sector 16)
    {
        let pvd = &mut img[PVD_LBA as usize * SECTOR_SIZE..(PVD_LBA as usize + 1) * SECTOR_SIZE];
        pvd[0] = 0x01;
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[6] = 0x01;
        pvd[8..40].fill(b' ');
        pvd[8..13].copy_from_slice(b"LINUX");
        pvd[40..72].fill(b' ');
        let label_bytes = volume_label.as_bytes();
        let l_len = label_bytes.len().min(32);
        pvd[40..40 + l_len].copy_from_slice(&label_bytes[..l_len]);
        write_both_u32(pvd, 80, total_sectors);
        write_both_u16(pvd, 120, 1); // volume set size
        write_both_u16(pvd, 124, 1); // volume sequence number
        write_both_u16(pvd, 128, SECTOR_SIZE as u16);
        write_both_u32(pvd, 132, 10); // path table size
        pvd[140..144].copy_from_slice(&PRI_PT_L_LBA.to_le_bytes());
        pvd[148..152].copy_from_slice(&PRI_PT_M_LBA.to_be_bytes());
        let root_rec = build_dir_record(PRI_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]);
        pvd[156..156 + root_rec.len()].copy_from_slice(&root_rec);
        pvd[881] = 0x01; // file structure version
    }

    // Supplementary Volume Descriptor — Joliet Level 3 (sector 17)
    {
        let svd = &mut img[SVD_LBA as usize * SECTOR_SIZE..(SVD_LBA as usize + 1) * SECTOR_SIZE];
        svd[0] = 0x02;
        svd[1..6].copy_from_slice(b"CD001");
        svd[6] = 0x01;
        // Fill System ID (8..40) and Volume ID (40..72) with UTF-16BE spaces
        for i in (8..72).step_by(2) {
            svd[i] = 0x00;
            svd[i + 1] = b' ';
        }
        let sys_u16 = encode_utf16be("LINUX");
        svd[8..8 + sys_u16.len()].copy_from_slice(&sys_u16);
        let label_u16 = encode_utf16be(volume_label);
        let l_len = label_u16.len().min(32);
        svd[40..40 + l_len].copy_from_slice(&label_u16[..l_len]);
        write_both_u32(svd, 80, total_sectors);
        // Joliet UCS-2 Level 3 escape sequence: %/E
        svd[88..91].copy_from_slice(&[0x25, 0x2F, 0x45]);
        write_both_u16(svd, 120, 1);
        write_both_u16(svd, 124, 1);
        write_both_u16(svd, 128, SECTOR_SIZE as u16);
        write_both_u32(svd, 132, 10);
        svd[140..144].copy_from_slice(&JOL_PT_L_LBA.to_le_bytes());
        svd[148..152].copy_from_slice(&JOL_PT_M_LBA.to_be_bytes());
        let root_rec = build_dir_record(JOL_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]);
        svd[156..156 + root_rec.len()].copy_from_slice(&root_rec);
        svd[881] = 0x01;
    }

    // Volume Descriptor Set Terminator (sector 18)
    {
        let term = &mut img[TERM_LBA as usize * SECTOR_SIZE..(TERM_LBA as usize + 1) * SECTOR_SIZE];
        term[0] = 0xFF;
        term[1..6].copy_from_slice(b"CD001");
        term[6] = 0x01;
    }

    // Copy directories & path tables
    img[PRI_ROOT_LBA as usize * SECTOR_SIZE..(PRI_ROOT_LBA as usize + 1) * SECTOR_SIZE]
        .copy_from_slice(&pri_root);
    img[JOL_ROOT_LBA as usize * SECTOR_SIZE..(JOL_ROOT_LBA as usize + 1) * SECTOR_SIZE]
        .copy_from_slice(&jol_root);

    let pri_pt_l = build_path_table(PRI_ROOT_LBA, false);
    let pri_pt_m = build_path_table(PRI_ROOT_LBA, true);
    let jol_pt_l = build_path_table(JOL_ROOT_LBA, false);
    let jol_pt_m = build_path_table(JOL_ROOT_LBA, true);

    img[PRI_PT_L_LBA as usize * SECTOR_SIZE..PRI_PT_L_LBA as usize * SECTOR_SIZE + pri_pt_l.len()]
        .copy_from_slice(&pri_pt_l);
    img[PRI_PT_M_LBA as usize * SECTOR_SIZE..PRI_PT_M_LBA as usize * SECTOR_SIZE + pri_pt_m.len()]
        .copy_from_slice(&pri_pt_m);
    img[JOL_PT_L_LBA as usize * SECTOR_SIZE..JOL_PT_L_LBA as usize * SECTOR_SIZE + jol_pt_l.len()]
        .copy_from_slice(&jol_pt_l);
    img[JOL_PT_M_LBA as usize * SECTOR_SIZE..JOL_PT_M_LBA as usize * SECTOR_SIZE + jol_pt_m.len()]
        .copy_from_slice(&jol_pt_m);

    // Copy file payloads
    for &(_, data, lba) in &file_extents {
        let start = lba as usize * SECTOR_SIZE;
        img[start..start + data.len()].copy_from_slice(data);
    }

    img
}
