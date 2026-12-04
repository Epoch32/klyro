#!/usr/bin/env bash
set -euo pipefail

# Turnkey Nexus installer for stock Debian 12/13 bare-metal hosts.
# Usage: sudo ./packaging/debian/install-debian.sh [--deb-dir ./dist/deb]

DEB_DIR="${1:-./dist/deb}"

if [[ "${EUID}" -ne 0 ]]; then
  echo "error: run as root (sudo)" >&2
  exit 1
fi

if [[ ! -f /etc/debian_version ]]; then
  echo "error: this installer targets Debian bare-metal hosts" >&2
  exit 1
fi

echo "==> Installing base hypervisor, container, SDN, and storage packages..."
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends \
  ca-certificates \
  curl \
  iproute2 \
  nftables \
  bridge-utils \
  qemu-system-x86 \
  ovmf \
  lxc \
  containerd \
  zfsutils-linux \
  lvm2 \
  fuse3

if [[ -d "${DEB_DIR}" ]] && compgen -G "${DEB_DIR}/*.deb" > /dev/null; then
  echo "==> Installing Nexus .deb packages from ${DEB_DIR}..."
  apt-get install -y "${DEB_DIR}"/nexus-daemon_*.deb "${DEB_DIR}"/nexus-cli_*.deb
fi

echo "==> Applying Nexus kernel sysctl tuning..."
sysctl --system

echo "==> Enabling nexusd..."
systemctl daemon-reload
systemctl enable --now nexusd.service

echo "==> Nexus installed! Verify with: nexusctl --pki-dir /var/lib/nexus/pki status"
