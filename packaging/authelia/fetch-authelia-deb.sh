#!/usr/bin/env bash
set -euo pipefail

# Downloads the official Authelia Debian package into dist/deb/ for ISO bundling.
# Usage: ./packaging/authelia/fetch-authelia-deb.sh [version] [arch]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${1:-4.38.18}"
ARCH="${2:-amd64}"
OUT_DIR="${ROOT_DIR}/dist/deb"
DEB_NAME="authelia_${VERSION}_${ARCH}.deb"
OUT_PATH="${OUT_DIR}/${DEB_NAME}"
URL="https://github.com/authelia/authelia/releases/download/v${VERSION}/authelia-v${VERSION}-linux-${ARCH}.deb"

mkdir -p "${OUT_DIR}"

if [[ -f "${OUT_PATH}" ]]; then
  echo "==> Using cached ${OUT_PATH}"
  exit 0
fi

echo "==> Fetching Authelia v${VERSION} (${ARCH}) from GitHub Releases..."
curl -fsSL "${URL}" -o "${OUT_PATH}.tmp"
mv "${OUT_PATH}.tmp" "${OUT_PATH}"
echo "==> Downloaded ${OUT_PATH}"
