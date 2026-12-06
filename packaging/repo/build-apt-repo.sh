#!/usr/bin/env bash
set -euo pipefail

# Builds a static, GPG-signable multi-arch Debian APT repository from dist/deb/*.deb.
# Suitable for zero-server-cost hosting on GitHub Pages, Cloudflare R2, or any S3/HTTP static host.
#
# Usage:
#   ./packaging/repo/build-apt-repo.sh [channel] [suite] [arches...]
#   Example: ./packaging/repo/build-apt-repo.sh stable bookworm amd64 arm64
# Env:
#   KLYRO_GPG_KEY_ID  Optional GPG key fingerprint/ID to sign Release -> InRelease + Release.gpg
#                     and export klyro-archive-keyring.gpg.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CHANNEL="${1:-stable}"
SUITE="${2:-bookworm}"
shift 2 || true
ARCHES=("$@")
if [[ "${#ARCHES[@]}" -eq 0 ]]; then
  ARCHES=(amd64 arm64)
fi

DEB_DIR="${ROOT_DIR}/dist/deb"
REPO_DIR="${ROOT_DIR}/dist/apt-repo"

if ! compgen -G "${DEB_DIR}/*.deb" >/dev/null; then
  echo "error: no .deb files found in ${DEB_DIR}. Run ./packaging/debian/build-deb.sh first." >&2
  exit 1
fi

POOL_DIR="${REPO_DIR}/pool/${CHANNEL}"
SUITE_DIR="${REPO_DIR}/dists/${SUITE}"
mkdir -p "${POOL_DIR}" "${SUITE_DIR}"
cp -f "${DEB_DIR}"/*.deb "${POOL_DIR}/"

PRESENT_ARCHES=()
for ARCH in "${ARCHES[@]}"; do
  BIN_DIR="${SUITE_DIR}/${CHANNEL}/binary-${ARCH}"
  mkdir -p "${BIN_DIR}"
  echo "==> Indexing packages for ${SUITE}/${CHANNEL} (${ARCH})..."
  (
    cd "${REPO_DIR}"
    dpkg-scanpackages --multiversion --arch "${ARCH}" "pool/${CHANNEL}" > "${BIN_DIR}/Packages"
    gzip -9c "${BIN_DIR}/Packages" > "${BIN_DIR}/Packages.gz"
  )
  PRESENT_ARCHES+=("${ARCH}")
done

ARCH_LIST="${PRESENT_ARCHES[*]}"
echo "==> Generating Release metadata (${ARCH_LIST})..."
(
  cd "${SUITE_DIR}"
  apt-ftparchive \
    -o "APT::FTPArchive::Release::Origin=Klyro" \
    -o "APT::FTPArchive::Release::Label=Klyro Appliance" \
    -o "APT::FTPArchive::Release::Suite=${SUITE}" \
    -o "APT::FTPArchive::Release::Codename=${SUITE}" \
    -o "APT::FTPArchive::Release::Architectures=${ARCH_LIST}" \
    -o "APT::FTPArchive::Release::Components=${CHANNEL}" \
    -o "APT::FTPArchive::Release::Description=Klyro Hypervisor & Cloud Offload Engine (${CHANNEL})" \
    release . > Release
)

if [[ -n "${KLYRO_GPG_KEY_ID:-}" ]]; then
  echo "==> Signing Release with GPG key ${KLYRO_GPG_KEY_ID}..."
  GPG_EXTRA=()
  if [[ -n "${KLYRO_GPG_PASSPHRASE:-}" ]]; then
    GPG_EXTRA=(--pinentry-mode loopback --passphrase "${KLYRO_GPG_PASSPHRASE}")
  fi
  gpg --batch --yes "${GPG_EXTRA[@]}" --armor --detach-sign -u "${KLYRO_GPG_KEY_ID}" \
    -o "${SUITE_DIR}/Release.gpg" "${SUITE_DIR}/Release"
  gpg --batch --yes "${GPG_EXTRA[@]}" --clearsign -u "${KLYRO_GPG_KEY_ID}" \
    -o "${SUITE_DIR}/InRelease" "${SUITE_DIR}/Release"
  gpg --export "${KLYRO_GPG_KEY_ID}" > "${REPO_DIR}/klyro-archive-keyring.gpg"
  echo "==> Exported keyring: ${REPO_DIR}/klyro-archive-keyring.gpg"
else
  echo "note: KLYRO_GPG_KEY_ID not set — generated unsigned repo (set GPG_PRIVATE_KEY secret to sign)."
fi

echo "==> Static APT repository ready at ${REPO_DIR}"
