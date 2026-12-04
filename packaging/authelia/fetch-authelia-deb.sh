#!/usr/bin/env bash
set -euo pipefail

# Downloads the official Authelia release tarball and packages it as a clean Debian .deb
# (including authelia.service) in dist/deb/ for ISO & bare-metal bundling.
# Usage: ./packaging/authelia/fetch-authelia-deb.sh [version] [arch]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${1:-4.38.18}"
ARCH="${2:-amd64}"
OUT_DIR="${ROOT_DIR}/dist/deb"
DEB_NAME="authelia_${VERSION}_${ARCH}.deb"
OUT_PATH="${OUT_DIR}/${DEB_NAME}"
URL="https://github.com/authelia/authelia/releases/download/v${VERSION}/authelia-v${VERSION}-linux-${ARCH}.tar.gz"

mkdir -p "${OUT_DIR}"

if [[ -f "${OUT_PATH}" ]]; then
  echo "==> Using cached ${OUT_PATH}"
  exit 0
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

echo "==> Fetching Authelia v${VERSION} (${ARCH}) tarball from GitHub Releases..."
curl -fsSL "${URL}" -o "${STAGE_DIR}/authelia.tar.gz"
tar -xzf "${STAGE_DIR}/authelia.tar.gz" -C "${STAGE_DIR}"

BIN="$(find "${STAGE_DIR}" -maxdepth 2 -type f -name 'authelia*' ! -name '*.tar.gz' ! -name '*.sha256' | head -n 1)"
if [[ -z "${BIN}" ]]; then
  echo "error: authelia binary not found inside archive" >&2
  exit 1
fi

PKG_DIR="${STAGE_DIR}/authelia_${VERSION}_${ARCH}"
mkdir -p "${PKG_DIR}/DEBIAN" "${PKG_DIR}/usr/bin" "${PKG_DIR}/lib/systemd/system"
install -m 0755 "${BIN}" "${PKG_DIR}/usr/bin/authelia"
install -m 0644 "${ROOT_DIR}/packaging/authelia/authelia.service" "${PKG_DIR}/lib/systemd/system/authelia.service"

cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: authelia
Version: ${VERSION}
Section: admin
Priority: optional
Architecture: ${ARCH}
Maintainer: Nexus Maintainers <taco.xr@proton.me>
Depends: ca-certificates
Description: Authelia OIDC & authentication portal bundled for Nexus
EOF

dpkg-deb --build --root-owner-group "${PKG_DIR}" "${OUT_PATH}"
echo "==> Packaged ${OUT_PATH}"
