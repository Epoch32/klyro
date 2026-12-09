#!/usr/bin/env bash
set -euo pipefail

# One-line Klyro installer & upgrader for Debian 12/13 (amd64 & arm64).
# Pulls signed-checksum .deb packages directly from GitHub Releases (Epoch32/klyro).
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/Epoch32/klyro/main/packaging/debian/install.sh | sudo bash
#   VERSION=0.40.0 curl -fsSL ... | sudo -E bash

REPO="${KLYRO_REPO:-Epoch32/klyro}"
VERSION="${VERSION:-}"

if [[ "${EUID}" -ne 0 ]]; then
  echo "error: run this installer as root (e.g. pipe to 'sudo bash')" >&2
  exit 1
fi

if [[ ! -f /etc/debian_version ]]; then
  echo "error: Klyro targets Debian-based Linux hosts" >&2
  exit 1
fi

ARCH="$(dpkg --print-architecture)"
if [[ "${ARCH}" != "amd64" && "${ARCH}" != "arm64" ]]; then
  echo "error: unsupported architecture '${ARCH}' (expected amd64 or arm64)" >&2
  exit 1
fi

if ! command -v curl >/dev/null 2>&1; then
  apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ca-certificates curl
fi

if [[ -z "${VERSION}" ]]; then
  echo "==> Resolving latest Klyro release from github.com/${REPO}..."
  TAG="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
    | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  if [[ -z "${TAG}" ]]; then
    echo "error: could not resolve latest release tag from https://github.com/${REPO}/releases" >&2
    exit 1
  fi
  VERSION="${TAG#v}"
else
  VERSION="${VERSION#v}"
  TAG="v${VERSION}"
fi

BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

DAEMON_DEB="klyro-daemon_${VERSION}_${ARCH}.deb"
CLI_DEB="klyro-cli_${VERSION}_${ARCH}.deb"
HAS_SUMS=0
if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"; then
  HAS_SUMS=1
  RESOLVED_DAEMON="$(awk '{print $2}' "${TMP_DIR}/SHA256SUMS.txt" | grep -E "^klyro-daemon_.*_${ARCH}\.deb$" | head -n 1 || true)"
  RESOLVED_CLI="$(awk '{print $2}' "${TMP_DIR}/SHA256SUMS.txt" | grep -E "^klyro-cli_.*_${ARCH}\.deb$" | head -n 1 || true)"
  if [[ -n "${RESOLVED_DAEMON}" ]]; then DAEMON_DEB="${RESOLVED_DAEMON}"; fi
  if [[ -n "${RESOLVED_CLI}" ]]; then CLI_DEB="${RESOLVED_CLI}"; fi
fi

echo "==> Downloading Klyro ${TAG} (${ARCH})..."
curl -fL --progress-bar "${BASE_URL}/${DAEMON_DEB}" -o "${TMP_DIR}/${DAEMON_DEB}"
curl -fL --progress-bar "${BASE_URL}/${CLI_DEB}" -o "${TMP_DIR}/${CLI_DEB}"

if [[ "${HAS_SUMS}" -eq 1 ]]; then
  echo "==> Verifying SHA256 checksums..."
  (
    cd "${TMP_DIR}"
    grep -E " (${DAEMON_DEB}|${CLI_DEB})$" SHA256SUMS.txt | sha256sum -c -
  )
fi

echo "==> Installing ${DAEMON_DEB} and ${CLI_DEB}..."
mkdir -p /usr/share/keyrings
curl -fsSL --connect-timeout 3 --max-time 6 \
  "https://epoch32.github.io/klyro/apt/klyro-archive-keyring.gpg" \
  -o /usr/share/keyrings/klyro-archive-keyring.gpg 2>/dev/null || rm -f /usr/share/keyrings/klyro-archive-keyring.gpg
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y "${TMP_DIR}/${DAEMON_DEB}" "${TMP_DIR}/${CLI_DEB}"

echo "==> Enabling klyrod.service..."
systemctl daemon-reload
systemctl enable --now klyrod.service

HOST_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
echo ""
echo "Klyro ${TAG} is installed and running!"
echo "  Local UI (loopback): http://127.0.0.1:8080"
echo "  SSH tunnel (remote): ssh -L 8080:127.0.0.1:8080 root@${HOST_IP:-<host-ip>}"
echo "  Next: open http://localhost:8080 -> Settings -> Appliance Stack -> Install All & Configure HTTPS + SSO"
echo "  Optional TUI setup:  sudo klyro-setup"
echo "  Check status:        systemctl status klyrod"
