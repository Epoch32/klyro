pub mod files;
pub mod iscsi;
pub mod mergerfs;
pub mod replication;
pub mod shares;
pub mod zfs;

/// Maps NAS/storage component identifiers to `(apt_packages, systemd_units_to_enable)`
/// for 1-click installation from the Storage & NAS UI.
pub fn nas_component_spec(name: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match name {
        "zfs" => Some((&["zfsutils-linux"], &[])),
        "mergerfs" => Some((&["mergerfs"], &[])),
        "snapraid" => Some((&["snapraid"], &[])),
        "samba" => Some((&["samba", "samba-common-bin"], &["smbd"])),
        "nfs" => Some((&["nfs-kernel-server"], &["nfs-server"])),
        "rsync" => Some((&["rsync", "openssh-client"], &[])),
        "targetcli" => Some((&["targetcli-fb"], &["rtslib-fb-targetctl"])),
        _ => None,
    }
}
