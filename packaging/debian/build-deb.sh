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
  --bin klyrod --bin klyroctl --bin klyro-worker --bin klyro-ffmpeg --bin klyro-setup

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
Maintainer: Klyro Maintainers <taco.xr@proton.me>
Depends: ${deps}
EOF
  if [[ -n "${recommends}" ]]; then
    echo "Recommends: ${recommends}" >> "${pkg_dir}/DEBIAN/control"
  fi
  local legacy_name="${name/klyro-/nexus-}"
  if [[ "${legacy_name}" != "${name}" ]]; then
    echo "Replaces: ${legacy_name}" >> "${pkg_dir}/DEBIAN/control"
    echo "Breaks: ${legacy_name}" >> "${pkg_dir}/DEBIAN/control"
  fi
  echo "Description: ${desc}" >> "${pkg_dir}/DEBIAN/control"
}

# 1. klyro-daemon
PKG="${STAGE_DIR}/klyro-daemon_${VERSION}_${ARCH}"
QEMU_PKG="qemu-system-x86"
if [[ "${ARCH}" == "arm64" ]]; then
  QEMU_PKG="qemu-system-arm"
fi
build_pkg "klyro-daemon" \
  "Klyro control-plane, offload daemon, and first-boot TUI wizard" \
  "ca-certificates, curl, iproute2, nftables" \
  "dnsmasq-base, caddy, avahi-daemon, libnss-mdns, bridge-utils, ${QEMU_PKG}, qemu-utils, ovmf, lxc, containerd, lvm2, fuse3"
install -Dm755 "${ROOT_DIR}/target/release/klyrod" "${PKG}/usr/bin/klyrod"
install -Dm755 "${ROOT_DIR}/target/release/klyro-setup" "${PKG}/usr/bin/klyro-setup"
install -Dm755 "${ROOT_DIR}/packaging/debian/scripts/klyro-issue-banner.sh" "${PKG}/usr/local/libexec/klyro/klyro-issue-banner.sh"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyrod.service" "${PKG}/lib/systemd/system/klyrod.service"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-firstboot.service" "${PKG}/lib/systemd/system/klyro-firstboot.service"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-issue-banner.service" "${PKG}/lib/systemd/system/klyro-issue-banner.service"
install -Dm644 "${ROOT_DIR}/packaging/debian/sysctl/99-klyro.conf" "${PKG}/etc/sysctl.d/99-klyro.conf"
install -Dm644 "${ROOT_DIR}/packaging/debian/apt/klyro.sources" "${PKG}/etc/apt/sources.list.d/klyro.sources"
if [[ -f "${ROOT_DIR}/dist/apt-repo/klyro-archive-keyring.gpg" ]]; then
  install -Dm644 "${ROOT_DIR}/dist/apt-repo/klyro-archive-keyring.gpg" "${PKG}/usr/share/keyrings/klyro-archive-keyring.gpg"
fi
if [[ -d "${ROOT_DIR}/web/dist" ]]; then
  mkdir -p "${PKG}/usr/share/klyro/web"
  cp -a "${ROOT_DIR}/web/dist/." "${PKG}/usr/share/klyro/web/"
fi
cat > "${PKG}/DEBIAN/conffiles" <<EOF
/etc/apt/sources.list.d/klyro.sources
/etc/sysctl.d/99-klyro.conf
EOF
cat > "${PKG}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
# One-time instant migration from legacy nexus-daemon -> klyro-daemon
if [ -d /var/lib/nexus ] && [ ! -e /var/lib/klyro/raft.redb ] && [ ! -e /var/lib/klyro/state.redb ]; then
  if [ -d /run/systemd/system ]; then
    systemctl stop nexusd.service >/dev/null 2>&1 || true
    systemctl disable nexusd.service >/dev/null 2>&1 || true
  fi
  if [ ! -e /var/lib/klyro ]; then
    mv /var/lib/nexus /var/lib/klyro
  else
    mv /var/lib/nexus/* /var/lib/klyro/ 2>/dev/null || true
    rmdir /var/lib/nexus 2>/dev/null || true
  fi
fi
if [ -d /etc/nexus ] && [ ! -d /etc/klyro ]; then
  mkdir -p /etc/klyro
  cp -a /etc/nexus/. /etc/klyro/ 2>/dev/null || true
  if [ -f /etc/klyro/nexusd.env ] && [ ! -f /etc/klyro/klyrod.env ]; then
    mv /etc/klyro/nexusd.env /etc/klyro/klyrod.env
  fi
  for f in /etc/klyro/oidc.env /etc/klyro/klyrod.env; do
    if [ -f "$f" ]; then
      sed -i 's/^NEXUS_/KLYRO_/g' "$f"
    fi
  done
fi
# Clean up legacy nexus.sources so apt update doesn't 404 on old URL
rm -f /etc/apt/sources.list.d/nexus.sources
# Ensure klyro.sources doesn't break apt update if GPG archive keyring isn't published yet
if [ ! -f /usr/share/keyrings/klyro-archive-keyring.gpg ]; then
  if command -v curl >/dev/null 2>&1; then
    mkdir -p /usr/share/keyrings
    curl -fsSL --connect-timeout 3 --max-time 5 \
      https://epoch32.github.io/klyro/apt/klyro-archive-keyring.gpg \
      -o /usr/share/keyrings/klyro-archive-keyring.gpg 2>/dev/null || rm -f /usr/share/keyrings/klyro-archive-keyring.gpg
  fi
fi
if [ -f /etc/apt/sources.list.d/klyro.sources ]; then
  sed -i '/^Enabled:/d' /etc/apt/sources.list.d/klyro.sources
  if [ ! -s /usr/share/keyrings/klyro-archive-keyring.gpg ]; then
    echo "Enabled: no" >> /etc/apt/sources.list.d/klyro.sources
  fi
fi
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
  if [ "$1" = "configure" ]; then
    systemctl enable klyrod.service >/dev/null 2>&1 || true
    # Restart klyrod cleanly on upgrade (KillMode=process keeps running VMs/LXCs untouched).
    if systemctl is-active --quiet klyrod.service; then
      systemctl try-restart klyrod.service >/dev/null 2>&1 || true
    else
      systemctl start klyrod.service >/dev/null 2>&1 || true
    fi
  fi
fi
EOF
chmod 0755 "${PKG}/DEBIAN/postinst"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-daemon_${VERSION}_${ARCH}.deb"

# 2. klyro-cli
PKG="${STAGE_DIR}/klyro-cli_${VERSION}_${ARCH}"
build_pkg "klyro-cli" "Klyro CLI, manifest validator, and schema sync tool" "ca-certificates"
install -Dm755 "${ROOT_DIR}/target/release/klyroctl" "${PKG}/usr/bin/klyroctl"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-cli_${VERSION}_${ARCH}.deb"

# 3. klyro-worker
PKG="${STAGE_DIR}/klyro-worker_${VERSION}_${ARCH}"
build_pkg "klyro-worker" "Standalone Klyro remote Edge/GPU offload worker agent" "ca-certificates"
install -Dm755 "${ROOT_DIR}/target/release/klyro-worker" "${PKG}/usr/bin/klyro-worker"
install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-worker.service" "${PKG}/lib/systemd/system/klyro-worker.service"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-worker_${VERSION}_${ARCH}.deb"

# 4. klyro-media
PKG="${STAGE_DIR}/klyro-media_${VERSION}_${ARCH}"
build_pkg "klyro-media" "Klyro drop-in ffmpeg cloud-GPU offload shim" "ffmpeg"
install -Dm755 "${ROOT_DIR}/target/release/klyro-ffmpeg" "${PKG}/usr/local/libexec/klyro/klyro-ffmpeg"
dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-media_${VERSION}_${ARCH}.deb"

echo "==> Built packages in ${OUT_DIR}:"
ls -lh "${OUT_DIR}"/*.deb
