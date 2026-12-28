#!/usr/bin/env bash
set -euo pipefail

# Builds reproducible Debian .deb packages from release Rust binaries.
# Usage:
#   ./packaging/debian/build-deb.sh [auto|<version>] [arch] [--packages klyro-daemon,klyro-cli,...]
#   (env KLYRO_DEB_PACKAGES also filters which .deb packages to build)

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION_ARG="auto"
ARCH=""
PACKAGES_CSV="${KLYRO_DEB_PACKAGES:-klyro-daemon,klyro-cli,klyro-worker,klyro-media,klyro-car,klyro-games,klyro-party}"

POSITIONAL=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --packages)
      PACKAGES_CSV="${2:-}"
      shift 2
      ;;
    -h|--help)
      sed -n '4,7p' "$0"
      exit 0
      ;;
    *)
      POSITIONAL+=("$1")
      shift
      ;;
  esac
done

if [[ ${#POSITIONAL[@]} -ge 1 && -n "${POSITIONAL[0]}" ]]; then
  VERSION_ARG="${POSITIONAL[0]}"
fi
if [[ ${#POSITIONAL[@]} -ge 2 && -n "${POSITIONAL[1]}" ]]; then
  ARCH="${POSITIONAL[1]}"
fi
if [[ -z "${ARCH}" ]]; then
  ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
fi

if [[ "${VERSION_ARG}" == "auto" ]]; then
  eval "$(python3 "${ROOT_DIR}/scripts/release-versions.py" deb-versions --format shell)"
else
  VERSION_OVERRIDE="${VERSION_ARG#v}"
  KLYRO_DAEMON_VERSION="${VERSION_OVERRIDE}"
  KLYRO_CLI_VERSION="${VERSION_OVERRIDE}"
  KLYRO_WORKER_VERSION="${VERSION_OVERRIDE}"
  KLYRO_MEDIA_VERSION="${VERSION_OVERRIDE}"
  KLYRO_CAR_VERSION="${VERSION_OVERRIDE}"
fi

want_pkg() {
  local target="$1"
  [[ ",${PACKAGES_CSV}," == *",${target},"* ]]
}

BINS=()
if want_pkg "klyro-daemon"; then
  BINS+=(--bin klyrod --bin klyro-setup)
fi
if want_pkg "klyro-cli"; then
  BINS+=(--bin klyroctl)
fi
if want_pkg "klyro-worker"; then
  BINS+=(--bin klyro-worker)
fi
if want_pkg "klyro-media"; then
  BINS+=(--bin klyro-ffmpeg)
fi
if want_pkg "klyro-car"; then
  BINS+=(--bin klyro-car)
fi

if [[ ${#BINS[@]} -eq 0 ]]; then
  echo "error: no valid packages selected in '${PACKAGES_CSV}'" >&2
  exit 1
fi

OUT_DIR="${ROOT_DIR}/dist/deb"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

mkdir -p "${OUT_DIR}"

echo "==> Building release binaries (${PACKAGES_CSV})..."
cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" "${BINS[@]}"

build_pkg() {
  local name="$1"
  local pkg_version="$2"
  local desc="$3"
  local deps="$4"
  local recommends="${5:-}"
  local pkg_dir="${STAGE_DIR}/${name}_${pkg_version}_${ARCH}"

  mkdir -p "${pkg_dir}/DEBIAN"
  cat > "${pkg_dir}/DEBIAN/control" <<EOF
Package: ${name}
Version: ${pkg_version}
Section: admin
Priority: optional
Architecture: ${ARCH}
Maintainer: Klyro Maintainers <taco.xr@proton.me>
Depends: ${deps}
EOF
  if [[ -n "${recommends}" ]]; then
    echo "Recommends: ${recommends}" >> "${pkg_dir}/DEBIAN/control"
  fi
  echo "Description: ${desc}" >> "${pkg_dir}/DEBIAN/control"
}

# 1. klyro-daemon
if want_pkg "klyro-daemon"; then
  PKG_VER="${KLYRO_DAEMON_VERSION}"
  PKG="${STAGE_DIR}/klyro-daemon_${PKG_VER}_${ARCH}"
  QEMU_PKG="qemu-system-x86"
  if [[ "${ARCH}" == "arm64" ]]; then
    QEMU_PKG="qemu-system-arm"
  fi
  build_pkg "klyro-daemon" "${PKG_VER}" \
    "Klyro control-plane, offload daemon, and first-boot TUI wizard" \
    "ca-certificates, curl, iproute2, nftables, dnsmasq-base, caddy, avahi-daemon, libnss-mdns, bridge-utils, ${QEMU_PKG}, qemu-utils, ovmf, lxc, containerd, lvm2, fuse3, logrotate" \
    "restic, nut-client"
  install -Dm755 "${ROOT_DIR}/target/release/klyrod" "${PKG}/usr/bin/klyrod"
  install -Dm755 "${ROOT_DIR}/target/release/klyro-setup" "${PKG}/usr/bin/klyro-setup"
  install -Dm755 "${ROOT_DIR}/packaging/debian/scripts/klyro-issue-banner.sh" "${PKG}/usr/local/libexec/klyro/klyro-issue-banner.sh"
  install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-workloads.slice" "${PKG}/lib/systemd/system/klyro-workloads.slice"
  install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyrod.service" "${PKG}/lib/systemd/system/klyrod.service"
  install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-dnsmasq.service" "${PKG}/lib/systemd/system/klyro-dnsmasq.service"
  install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-firstboot.service" "${PKG}/lib/systemd/system/klyro-firstboot.service"
  install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-issue-banner.service" "${PKG}/lib/systemd/system/klyro-issue-banner.service"
  install -Dm644 "${ROOT_DIR}/packaging/debian/sysctl/99-klyro.conf" "${PKG}/etc/sysctl.d/99-klyro.conf"
  install -Dm644 "${ROOT_DIR}/packaging/debian/tmpfiles.d/klyro.conf" "${PKG}/usr/lib/tmpfiles.d/klyro.conf"
  install -Dm644 "${ROOT_DIR}/packaging/debian/logrotate/klyro" "${PKG}/etc/logrotate.d/klyro"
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
/etc/logrotate.d/klyro
/etc/sysctl.d/99-klyro.conf
EOF
  cat > "${PKG}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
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
  systemd-tmpfiles --create /usr/lib/tmpfiles.d/klyro.conf >/dev/null 2>&1 || true
  if command -v systemd-creds >/dev/null 2>&1; then
    systemd-creds setup >/dev/null 2>&1 || true
  fi
  systemctl daemon-reload >/dev/null 2>&1 || true
  if [ "$1" = "configure" ]; then
    systemctl enable klyrod.service >/dev/null 2>&1 || true
    # Restart klyrod FIRST so any pre-upgrade klyrod holding ports 80/443 releases them before Caddy starts.
    if systemctl is-active --quiet klyrod.service; then
      systemctl try-restart klyrod.service >/dev/null 2>&1 || true
    else
      systemctl start klyrod.service >/dev/null 2>&1 || true
    fi
  fi
  if command -v caddy >/dev/null 2>&1; then
    if [ ! -f /etc/caddy/Caddyfile ] || { grep -Eq '^[[:space:]]*root[[:space:]].*/usr/share/caddy' /etc/caddy/Caddyfile && ! grep -Eq '^[[:space:]]*reverse_proxy' /etc/caddy/Caddyfile && ! grep -q 'Managed by Klyro' /etc/caddy/Caddyfile; }; then
      if [ -f /etc/caddy/Caddyfile ] && [ ! -f /etc/caddy/Caddyfile.stock.bak ]; then
        cp -a /etc/caddy/Caddyfile /etc/caddy/Caddyfile.stock.bak
      fi
      mkdir -p /etc/caddy/conf.d
      HOST_DOMAIN="$(hostname -s 2>/dev/null || echo klyro).local"
      cat > /etc/caddy/Caddyfile <<CADDYEOF
# Managed by Klyro
${HOST_DOMAIN} {
    tls internal

    encode zstd gzip

    header {
        Strict-Transport-Security "max-age=31536000; includeSubDomains"
        X-Content-Type-Options "nosniff"
        X-Frame-Options "SAMEORIGIN"
        Referrer-Policy "strict-origin-when-cross-origin"
    }

    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1
    }
}

:80 {
    encode zstd gzip
    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1
    }
}

import /etc/caddy/conf.d/*.caddy
CADDYEOF
    fi
    systemctl reset-failed caddy.service >/dev/null 2>&1 || true
    systemctl enable --now caddy.service >/dev/null 2>&1 || true
    systemctl reload-or-restart caddy.service >/dev/null 2>&1 || true
  fi
fi
EOF
  chmod 0755 "${PKG}/DEBIAN/postinst"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-daemon_${PKG_VER}_${ARCH}.deb"
fi

# 2. klyro-cli
if want_pkg "klyro-cli"; then
  PKG_VER="${KLYRO_CLI_VERSION}"
  PKG="${STAGE_DIR}/klyro-cli_${PKG_VER}_${ARCH}"
  build_pkg "klyro-cli" "${PKG_VER}" "Klyro CLI, manifest validator, and schema sync tool" "ca-certificates"
  install -Dm755 "${ROOT_DIR}/target/release/klyroctl" "${PKG}/usr/bin/klyroctl"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-cli_${PKG_VER}_${ARCH}.deb"
fi

# 3. klyro-worker
if want_pkg "klyro-worker"; then
  PKG_VER="${KLYRO_WORKER_VERSION}"
  PKG="${STAGE_DIR}/klyro-worker_${PKG_VER}_${ARCH}"
  build_pkg "klyro-worker" "${PKG_VER}" "Standalone Klyro remote Edge/GPU offload worker agent" "ca-certificates"
  install -Dm755 "${ROOT_DIR}/target/release/klyro-worker" "${PKG}/usr/bin/klyro-worker"
  install -Dm644 "${ROOT_DIR}/packaging/debian/systemd/klyro-worker.service" "${PKG}/lib/systemd/system/klyro-worker.service"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-worker_${PKG_VER}_${ARCH}.deb"
fi

# 4. klyro-media
if want_pkg "klyro-media"; then
  PKG_VER="${KLYRO_MEDIA_VERSION}"
  PKG="${STAGE_DIR}/klyro-media_${PKG_VER}_${ARCH}"
  build_pkg "klyro-media" "${PKG_VER}" "Klyro drop-in ffmpeg cloud-GPU offload shim" "ffmpeg"
  install -Dm755 "${ROOT_DIR}/target/release/klyro-ffmpeg" "${PKG}/usr/local/libexec/klyro/klyro-ffmpeg"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-media_${PKG_VER}_${ARCH}.deb"
fi

# 5. klyro-car
if want_pkg "klyro-car"; then
  PKG_VER="${KLYRO_CAR_VERSION}"
  PKG="${STAGE_DIR}/klyro-car_${PKG_VER}_${ARCH}"
  build_pkg "klyro-car" "${PKG_VER}" "Klyro Pi 5 Car Companion with Bluetooth presence auto-lock & touch UI" "ca-certificates, bluez"
  install -Dm755 "${ROOT_DIR}/target/release/klyro-car" "${PKG}/usr/bin/klyro-car"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-car_${PKG_VER}_${ARCH}.deb"
fi

# 6. klyro-games (optional feature pack)
if want_pkg "klyro-games"; then
  PKG_VER="${KLYRO_DAEMON_VERSION}"
  PKG="${STAGE_DIR}/klyro-games_${PKG_VER}_${ARCH}"
  build_pkg "klyro-games" "${PKG_VER}" "Klyro Game Servers feature pack (SteamCMD & dedicated server runtime)" "klyro-daemon, curl"
  mkdir -p "${PKG}/etc/klyro/packs"
  touch "${PKG}/etc/klyro/packs/games.enabled"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-games_${PKG_VER}_${ARCH}.deb"
fi

# 7. klyro-party (optional feature pack)
if want_pkg "klyro-party"; then
  PKG_VER="${KLYRO_DAEMON_VERSION}"
  PKG="${STAGE_DIR}/klyro-party_${PKG_VER}_${ARCH}"
  build_pkg "klyro-party" "${PKG_VER}" "Klyro Watch Party & TV Wallboard feature pack (FFmpeg media transcoding)" "klyro-daemon, klyro-media, ffmpeg"
  mkdir -p "${PKG}/etc/klyro/packs"
  touch "${PKG}/etc/klyro/packs/party.enabled"
  dpkg-deb --build --root-owner-group "${PKG}" "${OUT_DIR}/klyro-party_${PKG_VER}_${ARCH}.deb"
fi

echo "==> Built packages in ${OUT_DIR}:"
ls -lh "${OUT_DIR}"/*.deb
