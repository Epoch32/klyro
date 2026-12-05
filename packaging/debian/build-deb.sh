#!/usr/bin/env bash
set -euo pipefail

# Builds reproducible Debian .deb packages from release Rust binaries.
# Usage: ./packaging/debian/build-deb.sh [version] [arch]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${1:-0.1.0}"
ARCH="${2:-$(dpkg --print-architecture 2>/dev/null || echo amd64)}"
OUT_DIR="${ROOT_DIR}/dist/deb"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

mkdir -p "${OUT_DIR}"

echo "==> Building release binaries..."
cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" \
  --bin nexusd --bin nexusctl --bin nexus-worker --bin nexus-ffmpeg --bin nexus-setup

build_pkg() {
  local name="$1"
  local desc="$2"
  local deps="$3"
  local recommends="${4:-}"
  local pkg_dir="${STAGE_DIR}/${name}_${VERSION}_${ARCH}"

  mkdir -p "${pkg_dir}/DEBIAN"
  cat > "${pkg_dir}/DEBIAN/control" <<EOF
Package: ${name}
Version: ${VERSION}
Section: admin
Priority: optional
Architecture: ${ARCH}
Maintainer: Nexus Maintainers <taco.xr@proton.me>
Depends: ${deps}
EOF
  if [[ -n "${recommends}" ]]; then
    echo "Recommends: ${recommends}" >> "${pkg_dir}/DEBIAN/control"
  fi
  echo "Description: ${desc}" >> "${pkg_dir}/DEBIAN/control"
}

# 1. nexus-daemon
PKG="${STAGE_DIR}/nexus-daemon_${VERSION}_${ARCH}"
build_pkg "nexus-daemon" \
  "Nexus control-plane, offload daemon, and first-boot TUI wizard" \
  "ca-certificates, curl, iproute2, nftables" \
  "dnsmasq-base, caddy, avahi-daemon, libnss-mdns, bridge-utils, qemu-system-x86, qemu-utils, ovmf, lxc, containerd, lvm2, fuse3"
install -Dm755 "${ROOT_DIR}/target/release/nexusd" "${PKG}/usr/bin/nexusd"
install -Dm755 "${ROOT_DIR}/target/release/nexus-setup" "${PKG}/usr/bin/nexus-setup"
install -Dm755 "${ROOT_DIR}/packaging/debian/scripts/nexus-issue-banner.sh" "${PKG}/usr/local/libexec/nexus/nexus-issue-banner.sh"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/nexusd.service" "${PKG}/lib/systemd/system/nexusd.service"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/nexus-firstboot.service" "${PKG}/lib/systemd/system/nexus-firstboot.service"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/nexus-issue-banner.service" "${PKG}/lib/systemd/system/nexus-issue-banner.service"
install -Dm644 "${ROOT_DIR}/packaging/debian/sysctl/99-nexus.conf" "${PKG}/etc/sysctl.d/99-nexus.conf"
install -Dm644 "${ROOT_DIR}/packaging/debian/apt/nexus.sources" "${PKG}/etc/apt/sources.list.d/nexus.sources"
if [[ -f "${ROOT_DIR}/dist/apt-repo/nexus-archive-keyring.gpg" ]]; then
  install -Dm644 "${ROOT_DIR}/dist/apt-repo/nexus-archive-keyring.gpg" "${PKG}/usr/share/keyrings/nexus-archive-keyring.gpg"
fi
if [[ -d "${ROOT_DIR}/web/dist" ]]; then
  mkdir -p "${PKG}/usr/share/nexus/web"
  cp -a "${ROOT_DIR}/web/dist/." "${PKG}/usr/share/nexus/web/"
fi
cat > "${PKG}/DEBIAN/conffiles" <<EOF
/etc/apt/sources.list.d/nexus.sources
/etc/sysctl.d/99-nexus.conf
EOF
cat > "${PKG}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
  # Restart nexusd cleanly on package upgrade (KillMode=process keeps running VMs/LXCs untouched).
  if [ "$1" = "configure" ] && [ -n "$2" ]; then
    systemctl try-restart nexusd.service >/dev/null 2>&1 || true
  fi
fi
EOF
chmod 0755 "${PKG}/DEBIAN/postinst"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/nexus-daemon_${VERSION}_${ARCH}.deb"

# 2. nexus-cli
PKG="${STAGE_DIR}/nexus-cli_${VERSION}_${ARCH}"
build_pkg "nexus-cli" "Nexus CLI, manifest validator, and schema sync tool" "ca-certificates"
install -Dm755 "${ROOT_DIR}/target/release/nexusctl" "${PKG}/usr/bin/nexusctl"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/nexus-cli_${VERSION}_${ARCH}.deb"

# 3. nexus-worker
PKG="${STAGE_DIR}/nexus-worker_${VERSION}_${ARCH}"
build_pkg "nexus-worker" "Standalone Nexus remote Edge/GPU offload worker agent" "ca-certificates"
install -Dm755 "${ROOT_DIR}/target/release/nexus-worker" "${PKG}/usr/bin/nexus-worker"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/nexus-worker.service" "${PKG}/lib/systemd/system/nexus-worker.service"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/nexus-worker_${VERSION}_${ARCH}.deb"

# 4. nexus-media
PKG="${STAGE_DIR}/nexus-media_${VERSION}_${ARCH}"
build_pkg "nexus-media" "Nexus drop-in ffmpeg cloud-GPU offload shim" "ffmpeg"
install -Dm755 "${ROOT_DIR}/target/release/nexus-ffmpeg" "${PKG}/usr/local/libexec/nexus/nexus-ffmpeg"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/nexus-media_${VERSION}_${ARCH}.deb"

echo "==> Built packages in ${OUT_DIR}:"
ls -lh "${OUT_DIR}"/*.deb
