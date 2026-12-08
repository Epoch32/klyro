export type StackGroup = "compute" | "network" | "storage" | "identity" | "monitoring";

export interface ServiceMeta {
  group: StackGroup;
  summary: string;
  isDaemon?: boolean;
}

export const SERVICE_META: Record<string, ServiceMeta> = {
  "cloud-hypervisor": {
    group: "compute",
    summary: "Lightweight microVMs with EDK2 UEFI"
  },
  qemu: {
    group: "compute",
    summary: "Full KVM virtual machines and ISO installs"
  },
  virtiofsd: {
    group: "compute",
    summary: "Shared host folders for Cloud Hypervisor VMs"
  },
  lxc: {
    group: "compute",
    summary: "Unprivileged Linux system containers"
  },
  containerd: {
    group: "compute",
    summary: "OCI container runtime (with youki)",
    isDaemon: true
  },
  ffmpeg: {
    group: "compute",
    summary: "Media transcoding and stream offload"
  },
  caddy: {
    group: "network",
    summary: "Automatic HTTPS reverse proxy and TLS",
    isDaemon: true
  },
  dnsmasq: {
    group: "network",
    summary: "Internal DNS and bridge DHCP server"
  },
  nftables: {
    group: "network",
    summary: "Host firewall, port forwarding, and workload isolation"
  },
  "avahi-daemon": {
    group: "network",
    summary: "Local .local mDNS host discovery",
    isDaemon: true
  },
  wireguard: {
    group: "network",
    summary: "WireGuard VPN server, exit gateways, and QR configs"
  },
  tailscale: {
    group: "network",
    summary: "Tailscale and Headscale mesh VPN client",
    isDaemon: true
  },
  cloudflared: {
    group: "network",
    summary: "Cloudflare Tunnel client for zero-port HTTPS access",
    isDaemon: true
  },
  tcpdump: {
    group: "network",
    summary: "Live .pcap packet capture for diagnostics"
  },
  conntrack: {
    group: "network",
    summary: "CLI to drop active connections from Diagnostics"
  },
  zfs: {
    group: "storage",
    summary: "OpenZFS pools, snapshots, and replication"
  },
  mergerfs: {
    group: "storage",
    summary: "Union drive pooling across multiple disks"
  },
  snapraid: {
    group: "storage",
    summary: "Snapshot RAID parity and bit-rot scrubbing"
  },
  samba: {
    group: "storage",
    summary: "Windows/macOS SMB network file shares",
    isDaemon: true
  },
  nfs: {
    group: "storage",
    summary: "Linux/Unix NFS network file exports",
    isDaemon: true
  },
  targetcli: {
    group: "storage",
    summary: "iSCSI SAN block storage targets",
    isDaemon: true
  },
  rsync: {
    group: "storage",
    summary: "Incremental folder and SSH backup replication"
  },
  rclone: {
    group: "storage",
    summary: "Cloud storage mounts and remote sync"
  },
  "disk-tools": {
    group: "storage",
    summary: "NVMe SMART health and drive diagnostics (nvme-cli, smartmontools)"
  },
  cryptsetup: {
    group: "storage",
    summary: "LUKS disk encryption and XFS/Btrfs/exFAT formatting"
  },
  authelia: {
    group: "identity",
    summary: "OIDC login portal, 2FA, and passkeys",
    isDaemon: true
  },
  lldap: {
    group: "identity",
    summary: "Lightweight LDAP user and group directory",
    isDaemon: true
  },
  nut: {
    group: "monitoring",
    summary: "UPS battery monitoring and graceful poweroff (NUT)"
  },
  "lm-sensors": {
    group: "monitoring",
    summary: "CPU, motherboard, and fan hardware sensors"
  }
};
