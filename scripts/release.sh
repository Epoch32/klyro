#!/usr/bin/env bash
set -euo pipefail

# Cuts a tagged Klyro release cleanly: verifies checks, bumps Cargo.toml & web/package.json,
# commits `chore(release): v<version>`, and creates annotated tag `v<version>`.
#
# Usage: ./scripts/release.sh <version>   # e.g. ./scripts/release.sh 0.40.0

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <version>  (e.g. $0 0.40.0)" >&2
  exit 1
fi

VERSION="${1#v}"
TAG="v${VERSION}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

if [[ ! "${VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.]+)?$ ]]; then
  echo "error: version must be SemVer (e.g. 0.40.0 or 0.40.0-rc.1)" >&2
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "error: working tree is not clean — commit or stash changes first" >&2
  exit 1
fi

if git rev-parse "${TAG}" >/dev/null 2>&1; then
  echo "error: tag ${TAG} already exists" >&2
  exit 1
fi

echo "==> Running pre-release verification..."
npm --prefix web run typecheck
npm --prefix web run build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

echo "==> Bumping version to ${VERSION}..."
sed -i -E "s/^version = \"[^\"]+\"/version = \"${VERSION}\"/" Cargo.toml
node -e "
const fs = require('fs');
const p = 'web/package.json';
const pkg = JSON.parse(fs.readFileSync(p, 'utf8'));
pkg.version = '${VERSION}';
fs.writeFileSync(p, JSON.stringify(pkg, null, 2) + '\n');
"
cargo metadata --format-version 1 >/dev/null

git add Cargo.toml Cargo.lock web/package.json
git commit -m "chore(release): ${TAG}"
git tag -a "${TAG}" -m "Klyro ${TAG}"

echo ""
echo "==> Created release commit and tag ${TAG}!"
echo "Push to GitHub to trigger automated multi-arch .deb & APT release builds:"
echo "  git push origin main ${TAG}"
