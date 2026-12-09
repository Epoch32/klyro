#!/usr/bin/env bash
set -euo pipefail

# Cuts a tagged Klyro release using dependency-graph change detection and
# Conventional Commits (`feat` -> minor, `BREAKING CHANGE`/`!:` -> major, else patch):
# only crates, binaries, and .deb deliverables affected since the previous v* tag
# have their versions incremented.
#
# Usage:
#   ./scripts/release.sh                       # auto-detect patch/minor/major per changed crate
#   ./scripts/release.sh patch|minor|major     # force bump level on changed crates/packages
#   ./scripts/release.sh 0.44.0                # set umbrella tag v0.44.0, auto-bump changed crates
#   ./scripts/release.sh --dry-run [--since v0.43.2] [auto|patch|minor|major|<semver>]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

DRY_RUN=0
SINCE=""
BUMP="auto"
EXPLICIT_VER=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run|-n)
      DRY_RUN=1
      shift
      ;;
    --since)
      SINCE="${2:-}"
      shift 2
      ;;
    --bump)
      BUMP="${2:-auto}"
      shift 2
      ;;
    auto|patch|minor|major)
      BUMP="$1"
      shift
      ;;
    -h|--help)
      sed -n '4,14p' "$0"
      exit 0
      ;;
    *)
      VER_CANDIDATE="${1#v}"
      if [[ ! "${VER_CANDIDATE}" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.]+)?$ ]]; then
        echo "error: unknown argument or invalid SemVer '$1'" >&2
        exit 1
      fi
      EXPLICIT_VER="${VER_CANDIDATE}"
      shift
      ;;
  esac
done

PLAN_ARGS=(plan --bump "${BUMP}")
if [[ -n "${SINCE}" ]]; then
  PLAN_ARGS+=(--since "${SINCE}")
fi
if [[ -n "${EXPLICIT_VER}" ]]; then
  PLAN_ARGS+=(--release-version "${EXPLICIT_VER}")
fi

if [[ "${DRY_RUN}" -eq 1 ]]; then
  TARGET="HEAD"
  if [[ -n "$(git status --porcelain)" ]]; then
    TARGET="WORKTREE"
  fi
  python3 "${ROOT_DIR}/scripts/release-versions.py" "${PLAN_ARGS[@]}" --target "${TARGET}"
  exit 0
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "error: working tree is not clean — commit or stash changes first" >&2
  exit 1
fi

PLAN_JSON="$(python3 "${ROOT_DIR}/scripts/release-versions.py" "${PLAN_ARGS[@]}" --json)"
HAS_CHANGES="$(python3 -c 'import json,sys; print("1" if json.loads(sys.stdin.read())["has_changes"] else "0")' <<<"${PLAN_JSON}")"
VERSION="$(python3 -c 'import json,sys; print(json.loads(sys.stdin.read())["release_version"]["new"])' <<<"${PLAN_JSON}")"
TAG="v${VERSION}"

if [[ "${HAS_CHANGES}" != "1" ]]; then
  echo "error: no crate or deliverable changes detected since previous tag" >&2
  exit 1
fi

if git rev-parse "${TAG}" >/dev/null 2>&1; then
  echo "error: tag ${TAG} already exists" >&2
  exit 1
fi

python3 "${ROOT_DIR}/scripts/release-versions.py" "${PLAN_ARGS[@]}"

echo ""
echo "==> Running pre-release verification..."
npm --prefix web run typecheck
npm --prefix web run build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

echo "==> Applying per-crate version bumps for ${TAG}..."
APPLY_ARGS=("${PLAN_ARGS[@]/plan/apply}")
python3 "${ROOT_DIR}/scripts/release-versions.py" "${APPLY_ARGS[@]}" >/dev/null
cargo metadata --format-version 1 >/dev/null

git add Cargo.toml Cargo.lock crates/*/Cargo.toml bins/*/Cargo.toml web/package.json
git commit -m "chore(release): ${TAG}"
git tag -a "${TAG}" -m "Klyro ${TAG}"

echo ""
echo "==> Created release commit and tag ${TAG}!"
echo "Push to GitHub to trigger automated multi-arch .deb & APT release builds:"
echo "  git push origin main ${TAG}"
