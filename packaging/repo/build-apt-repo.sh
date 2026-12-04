#!/usr/bin/env bash
set -euo pipefail

# Builds a static, GPG-signable Debian APT repository from dist/deb/*.deb.
# Suitable for zero-server-cost hosting on GitHub Pages, Cloudflare R2, or any S3/HTTP static host.
#
# Usage:
#   ./packaging/repo/build-apt-repo.sh [channel] [suite] [arch]
# Env:
#   NEXUS_GPG_KEY_ID  Optional GPG key fingerprint/ID to sign Release -> InRelease + Release.gpg
#                     and export nexus-archive-keyring.gpg.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CHANNEL="${1:-stable}"
SUITE="${2:-bookworm}"
ARCH="${3:-amd64}"
DEB_DIR="${ROOT_DIR}/dist/deb"
REPO_DIR="${ROOT_DIR}/dist/apt-repo"

if ! compgen -G "${DEB_DIR}/*.deb" >/dev/null; then
  echo "error: no .deb files found in ${DEB_DIR}. Run ./packaging/debian/build-deb.sh first." >&2
  exit 1
fi

POOL_DIR="${REPO_DIR}/pool/${CHANNEL}"
BIN_DIR="${REPO_DIR}/dists/${SUITE}/${CHANNEL}/binary-${ARCH}"
SUITE_DIR="${REPO_DIR}/dists/${SUITE}"

mkdir -p "${POOL_DIR}" "${BIN_DIR}"
cp -f "${DEB_DIR}"/*.deb "${POOL_DIR}/"

echo "==> Indexing packages for ${SUITE}/${CHANNEL} (${ARCH})..."
(
  cd "${REPO_DIR}"
  dpkg-scanpackages --multiversion --arch "${ARCH}" "pool/${CHANNEL}" > "${BIN_DIR}/Packages"
  gzip -9c "${BIN_DIR}/Packages" > "${BIN_DIR}/Packages.gz"
)

echo "==> Generating Release metadata..."
(
  cd "${SUITE_DIR}"
  apt-ftparchive \
    -o "APT::FTPArchive::Release::Origin=Nexus" \
    -o "APT::FTPArchive::Release::Label=Nexus Appliance" \
    -o "APT::FTPArchive::Release::Suite=${SUITE}" \
    -o "APT::FTPArchive::Release::Codename=${SUITE}" \
    -o "APT::FTPArchive::Release::Architectures=${ARCH}" \
    -o "APT::FTPArchive::Release::Components=${CHANNEL}" \
    -o "APT::FTPArchive::Release::Description=Nexus Hypervisor & Cloud Offload Engine (${CHANNEL})" \
    release . > Release
)

if [[ -n "${NEXUS_GPG_KEY_ID:-}" ]]; then
  echo "==> Signing Release with GPG key ${NEXUS_GPG_KEY_ID}..."
  gpg --batch --yes --armor --detach-sign -u "${NEXUS_GPG_KEY_ID}" \
    -o "${SUITE_DIR}/Release.gpg" "${SUITE_DIR}/Release"
  gpg --batch --yes --clearsign -u "${NEXUS_GPG_KEY_ID}" \
    -o "${SUITE_DIR}/InRelease" "${SUITE_DIR}/Release"
  gpg --export "${NEXUS_GPG_KEY_ID}" > "${REPO_DIR}/nexus-archive-keyring.gpg"
  echo "==> Exported keyring: ${REPO_DIR}/nexus-archive-keyring.gpg"
else
  echo "note: NEXUS_GPG_KEY_ID not set — generated unsigned repo (set NEXUS_GPG_KEY_ID to sign for production)."
fi

echo "==> Static APT repository ready at ${REPO_DIR}"
echo "    Deploy ${REPO_DIR} to GitHub Pages, Cloudflare R2, or an S3 bucket."
