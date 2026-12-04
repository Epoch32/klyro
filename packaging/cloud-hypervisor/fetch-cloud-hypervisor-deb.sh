#!/usr/bin/env bash
set -euo pipefail

# Downloads official Cloud Hypervisor static binaries + rust-hypervisor-firmware
# and builds a clean Debian package in dist/deb/ for ISO & server bundling.
#
# Usage: ./packaging/cloud-hypervisor/fetch-cloud-hypervisor-deb.sh [ch_version] [fw_version] [arch]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CH_VERSION="${1:-44.0}"
FW_VERSION="${2:-0.4.2}"
ARCH="${3:-amd64}"
OUT_DIR="${ROOT_DIR}/dist/deb"
DEB_NAME="cloud-hypervisor_${CH_VERSION}_${ARCH}.deb"
OUT_PATH="${OUT_DIR}/${DEB_NAME}"

mkdir -p "${OUT_DIR}"

if [[ -f "${OUT_PATH}" ]]; then
  echo "==> Using cached ${OUT_PATH}"
  exit 0
fi

if [[ "${ARCH}" == "amd64" ]]; then
  CH_BIN_NAME="cloud-hypervisor-static"
  CH_REMOTE_NAME="ch-remote-static"
  FW_ASSET="CLOUDHV.fd"
elif [[ "${ARCH}" == "arm64" ]]; then
  CH_BIN_NAME="cloud-hypervisor-static-aarch64"
  CH_REMOTE_NAME="ch-remote-static-aarch64"
  FW_ASSET="CLOUDHV_EFI.fd"
else
  echo "error: unsupported arch '${ARCH}' for cloud-hypervisor" >&2
  exit 1
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

PKG_DIR="${STAGE_DIR}/cloud-hypervisor_${CH_VERSION}_${ARCH}"
mkdir -p "${PKG_DIR}/DEBIAN" "${PKG_DIR}/usr/bin" "${PKG_DIR}/usr/share/cloud-hypervisor"

CH_BASE="https://github.com/cloud-hypervisor/cloud-hypervisor/releases/download/v${CH_VERSION}"
FW_URL="https://github.com/cloud-hypervisor/edk2/releases/latest/download/${FW_ASSET}"

echo "==> Fetching Cloud Hypervisor v${CH_VERSION} (${ARCH})..."
curl -fsSL "${CH_BASE}/${CH_BIN_NAME}" -o "${PKG_DIR}/usr/bin/cloud-hypervisor"
curl -fsSL "${CH_BASE}/${CH_REMOTE_NAME}" -o "${PKG_DIR}/usr/bin/ch-remote"
chmod 0755 "${PKG_DIR}/usr/bin/cloud-hypervisor" "${PKG_DIR}/usr/bin/ch-remote"

echo "==> Fetching Cloud Hypervisor EDK2 UEFI firmware (${FW_ASSET})..."
curl -fsSL "${FW_URL}" -o "${PKG_DIR}/usr/share/cloud-hypervisor/CLOUDHV.fd"
chmod 0644 "${PKG_DIR}/usr/share/cloud-hypervisor/CLOUDHV.fd"

cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: cloud-hypervisor
Version: ${CH_VERSION}
Section: admin
Priority: optional
Architecture: ${ARCH}
Maintainer: Nexus Maintainers <taco.xr@proton.me>
Description: Cloud Hypervisor static VMM, ch-remote CLI, and rust-hypervisor-firmware
EOF

dpkg-deb --build --root-owner-group "${PKG_DIR}" "${OUT_PATH}"
echo "==> Packaged ${OUT_PATH}"
