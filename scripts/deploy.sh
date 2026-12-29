#!/usr/bin/env bash
set -euo pipefail

# Build and deploy Klyro to a Debian test host in one command.
#
# Usage:
#   ./scripts/deploy.sh <version> [user@host]     Full UI + Debian .deb build & upgrade
#   ./scripts/deploy.sh --ui [user@host]          Fast Web UI-only build & push (no restart)
#
# Env (or gitignored .env.deploy):
#   KLYRO_TEST_HOST   Default SSH target (e.g. debian@my-server)

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ -f "${ROOT_DIR}/.env.deploy" ]]; then
  # shellcheck disable=SC1091
  source "${ROOT_DIR}/.env.deploy"
fi
DEFAULT_HOST="${KLYRO_TEST_HOST:-${NEXUS_TEST_HOST:-}}"
IMAGE="klyro-builder:bookworm"

if [[ $# -lt 1 ]]; then
  echo "Usage:" >&2
  echo "  $0 <version> [user@host]   # e.g. $0 0.1.3 debian@my-server" >&2
  echo "  $0 --ui [user@host]        # fast Web UI-only update" >&2
  echo "  (set KLYRO_TEST_HOST in env or .env.deploy to omit [user@host])" >&2
  exit 1
fi

MODE="$1"
HOST="${2:-${DEFAULT_HOST}}"

if [[ -z "${HOST}" ]]; then
  echo "error: target host required — pass [user@host] or set KLYRO_TEST_HOST in .env.deploy" >&2
  exit 1
fi

# Fast Web UI-only deploy
if [[ "${MODE}" == "--ui" ]]; then
  echo "==> Building Visage Web UI..."
  npm run build --prefix "${ROOT_DIR}/web"
  echo "==> Syncing web/dist to ${HOST}:/usr/share/klyro/web/..."
  rsync -av --delete "${ROOT_DIR}/web/dist/" "${HOST}:/tmp/klyro-web/"
  ssh "${HOST}" 'sudo mkdir -p /usr/share/klyro/web && sudo rsync -a --delete /tmp/klyro-web/ /usr/share/klyro/web/'
  echo "==> Web UI updated on ${HOST} (hard-refresh your browser)."
  exit 0
fi

VERSION="${MODE}"

# Pick docker vs sudo docker automatically
DOCKER=(docker)
if ! docker info >/dev/null 2>&1; then
  DOCKER=(sudo docker)
fi

echo "==> [1/4] Building Visage Web UI..."
npm run build --prefix "${ROOT_DIR}/web"

if ! "${DOCKER[@]}" image inspect "${IMAGE}" >/dev/null 2>&1; then
  echo "==> Building Docker image ${IMAGE} (one-time)..."
  "${DOCKER[@]}" build -f "${ROOT_DIR}/packaging/Containerfile" -t "${IMAGE}" "${ROOT_DIR}/packaging"
fi

echo "==> [2/4] Building Debian packages (v${VERSION})..."
"${DOCKER[@]}" run --rm --entrypoint sh -v "${ROOT_DIR}:/src" "${IMAGE}" -c "rm -f /src/dist/deb/*.deb"
"${DOCKER[@]}" run --rm -v "${ROOT_DIR}:/src" "${IMAGE}" deb "${VERSION}"

DAEMON_DEB="${ROOT_DIR}/dist/deb/klyro-daemon_${VERSION}_amd64.deb"
CLI_DEB="${ROOT_DIR}/dist/deb/klyro-cli_${VERSION}_amd64.deb"

echo "==> [3/4] Replacing packages in ${HOST}:/tmp/ (v${VERSION})..."
ssh "${HOST}" 'rm -f /tmp/klyro-daemon_*_amd64.deb /tmp/klyro-cli_*_amd64.deb'
scp "${DAEMON_DEB}" "${CLI_DEB}" "${HOST}:/tmp/"

echo "==> [4/4] Installing v${VERSION} on ${HOST}..."
ssh -t "${HOST}" "sudo apt-get install -y /tmp/klyro-daemon_${VERSION}_amd64.deb /tmp/klyro-cli_${VERSION}_amd64.deb"

echo "==> Deployed Klyro v${VERSION} to ${HOST}!"
