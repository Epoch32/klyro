#!/usr/bin/env bash
set -euo pipefail

# Turnkey Nexus installer for stock Debian 12/13 bare-metal hosts.
# Installs the full appliance stack: Caddy, Authelia, Avahi, Cloud Hypervisor,
# QEMU/KVM, LXC, containerd, SDN networking, and Nexus packages.
#
# Usage: sudo ./packaging/debian/install-debian.sh [deb-dir]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DEB_DIR="${1:-${ROOT_DIR}/dist/deb}"
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"

if [[ "${EUID}" -ne 0 ]]; then
  echo "error: run as root (sudo)" >&2
  exit 1
fi

if [[ ! -f /etc/debian_version ]]; then
  echo "error: this installer targets Debian bare-metal hosts" >&2
  exit 1
fi

echo "==> Installing base hypervisor, container, reverse-proxy, mDNS, and storage packages..."
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends \
  ca-certificates \
  curl \
  openssl \
  caddy \
  avahi-daemon \
  libnss-mdns \
  iproute2 \
  nftables \
  bridge-utils \
  qemu-system-x86 \
  qemu-utils \
  ovmf \
  lxc \
  containerd \
  lvm2 \
  fuse3

echo "==> Installing Cloud Hypervisor + rust-hypervisor-firmware..."
if compgen -G "${DEB_DIR}/cloud-hypervisor_*.deb" > /dev/null; then
  apt-get install -y "${DEB_DIR}"/cloud-hypervisor_*.deb
elif [[ -x "${ROOT_DIR}/packaging/cloud-hypervisor/fetch-cloud-hypervisor-deb.sh" ]]; then
  "${ROOT_DIR}/packaging/cloud-hypervisor/fetch-cloud-hypervisor-deb.sh" "${NEXUS_CH_VERSION:-44.0}" "${NEXUS_CH_FW_VERSION:-0.4.2}" "${ARCH}"
  apt-get install -y "${ROOT_DIR}/dist/deb"/cloud-hypervisor_*.deb
fi

echo "==> Installing Authelia OIDC identity provider..."
if compgen -G "${DEB_DIR}/authelia_*.deb" > /dev/null; then
  apt-get install -y "${DEB_DIR}"/authelia_*.deb
elif [[ -x "${ROOT_DIR}/packaging/authelia/fetch-authelia-deb.sh" ]]; then
  "${ROOT_DIR}/packaging/authelia/fetch-authelia-deb.sh" "${NEXUS_AUTHELIA_VERSION:-4.38.18}" "${ARCH}"
  apt-get install -y "${ROOT_DIR}/dist/deb"/authelia_*.deb
fi
if [[ -f "${ROOT_DIR}/packaging/authelia/authelia.service" && ! -f /lib/systemd/system/authelia.service ]]; then
  install -Dm644 "${ROOT_DIR}/packaging/authelia/authelia.service" /lib/systemd/system/authelia.service
fi

if [[ -d "${DEB_DIR}" ]] && compgen -G "${DEB_DIR}/nexus-daemon_*.deb" > /dev/null; then
  echo "==> Installing Nexus .deb packages from ${DEB_DIR}..."
  apt-get install -y "${DEB_DIR}"/nexus-daemon_*.deb "${DEB_DIR}"/nexus-cli_*.deb
fi

echo "==> Applying Nexus kernel sysctl tuning..."
sysctl --system

echo "==> Enabling core services (avahi-daemon, containerd, nexusd)..."
systemctl daemon-reload
systemctl enable --now avahi-daemon.service containerd.service nexusd.service

echo "==> Nexus appliance stack installed!"
echo "    Run 'sudo nexus-setup' to configure hostname, Caddy HTTPS, and Authelia SSO."
