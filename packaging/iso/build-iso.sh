#!/usr/bin/env bash
set -euo pipefail

# Builds a turnkey Nexus Debian Stable appliance installer ISO using `live-build`.
# Requires a Debian build host with: apt-get install live-build debootstrap xorriso squashfs-tools

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIST="${NEXUS_DEBIAN_DIST:-bookworm}"
ARCH="${NEXUS_ISO_ARCH:-amd64}"
DEB_DIR="${ROOT_DIR}/dist/deb"
WORK_DIR="${ROOT_DIR}/dist/iso-build"
OUT_ISO="${ROOT_DIR}/dist/nexus-appliance-${DIST}-${ARCH}.iso"

if ! command -v lb >/dev/null 2>&1; then
  echo "error: 'live-build' (lb) is required on a Debian build host" >&2
  exit 1
fi

if [[ ! -d "${DEB_DIR}" ]] || ! compgen -G "${DEB_DIR}/nexus-daemon_*.deb" > /dev/null; then
  echo "error: run ./packaging/debian/build-deb.sh first so .deb packages exist in ${DEB_DIR}" >&2
  exit 1
fi

rm -rf "${WORK_DIR}"
mkdir -p "${WORK_DIR}"
cd "${WORK_DIR}"

lb config \
  --distribution "${DIST}" \
  --architectures "${ARCH}" \
  --archive-areas "main contrib non-free-firmware" \
  --binary-images iso-hybrid \
  --bootappend-live "boot=live components hostname=nexus" \
  --debian-installer live \
  --debian-installer-gui true \
  --iso-application "Nexus Appliance" \
  --iso-volume "NEXUS_APPLIANCE"

mkdir -p config/package-lists config/packages.chroot config/includes.chroot/etc/sysctl.d config/includes.chroot/lib/systemd/system config/includes.installer

cat > config/package-lists/nexus-base.list.chroot <<'EOF'
linux-image-amd64
ca-certificates
curl
openssl
caddy
avahi-daemon
libnss-mdns
iproute2
nftables
bridge-utils
qemu-system-x86
qemu-utils
ovmf
lxc
containerd
lvm2
fuse3
openssh-server
EOF

# Bundle official Authelia .deb (set NEXUS_BUNDLE_AUTHELIA=0 to disable)
if [[ "${NEXUS_BUNDLE_AUTHELIA:-1}" == "1" ]]; then
  "${ROOT_DIR}/packaging/authelia/fetch-authelia-deb.sh" "${NEXUS_AUTHELIA_VERSION:-4.38.18}" "${ARCH}"
  cp "${DEB_DIR}"/authelia_*.deb config/packages.chroot/
  cp "${ROOT_DIR}/packaging/authelia/authelia.service" config/includes.chroot/lib/systemd/system/authelia.service
fi

# Bundle Cloud Hypervisor static VMM + firmware .deb (set NEXUS_BUNDLE_CLOUD_HYPERVISOR=0 to disable)
if [[ "${NEXUS_BUNDLE_CLOUD_HYPERVISOR:-1}" == "1" ]]; then
  "${ROOT_DIR}/packaging/cloud-hypervisor/fetch-cloud-hypervisor-deb.sh" \
    "${NEXUS_CH_VERSION:-44.0}" "${NEXUS_CH_FW_VERSION:-0.4.2}" "${ARCH}"
  cp "${DEB_DIR}"/cloud-hypervisor_*.deb config/packages.chroot/
fi

cp "${DEB_DIR}"/nexus-*.deb config/packages.chroot/
cp "${ROOT_DIR}/packaging/debian/sysctl/99-nexus.conf" config/includes.chroot/etc/sysctl.d/
cp "${ROOT_DIR}/packaging/iso/preseed.cfg" config/includes.installer/preseed.cfg

lb build

mv live-image-*.hybrid.iso "${OUT_ISO}"
echo "==> Turnkey Nexus Appliance ISO ready: ${OUT_ISO}"
