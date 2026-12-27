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

if [[ -z "${NO_COLOR:-}" && ( -n "${FORCE_COLOR:-}" || -t 1 ) ]]; then
  C_RESET=$'\033[0m'
  C_BOLD=$'\033[1m'
  C_DIM=$'\033[2m'
  C_RED=$'\033[31m'
  C_GREEN=$'\033[32m'
  C_CYAN=$'\033[36m'
else
  C_RESET=""
  C_BOLD=""
  C_DIM=""
  C_RED=""
  C_GREEN=""
  C_CYAN=""
fi

die() {
  echo "${C_RED}${C_BOLD}✗ error:${C_RESET} $*" >&2
  exit 1
}

run_step() {
  local idx="$1" total="$2" label="$3"
  shift 3
  local start_ts end_ts elapsed
  start_ts="$(date +%s)"
  echo ""
  echo "${C_DIM}[${idx}/${total}]${C_RESET} ${C_CYAN}▸${C_RESET} ${C_BOLD}${label}${C_RESET}"
  if "$@"; then
    end_ts="$(date +%s)"
    elapsed=$((end_ts - start_ts))
    echo "${C_GREEN}  ✓ ${label}${C_RESET} ${C_DIM}(${elapsed}s)${C_RESET}"
  else
    die "${label} failed"
  fi
}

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
      echo "${C_BOLD}Klyro Release Tool${C_RESET}"
      sed -n '4,14p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      VER_CANDIDATE="${1#v}"
      if [[ ! "${VER_CANDIDATE}" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.]+)?$ ]]; then
        die "unknown argument or invalid SemVer '$1'"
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
  echo ""
  echo "${C_DIM}Dry run only — no files modified.${C_RESET}"
  exit 0
fi

if [[ -n "$(git status --porcelain)" ]]; then
  die "working tree is not clean — commit or stash changes first"
fi

PLAN_JSON="$(python3 "${ROOT_DIR}/scripts/release-versions.py" "${PLAN_ARGS[@]}" --json)"
HAS_CHANGES="$(python3 -c 'import json,sys; print("1" if json.loads(sys.stdin.read())["has_changes"] else "0")' <<<"${PLAN_JSON}")"
VERSION="$(python3 -c 'import json,sys; print(json.loads(sys.stdin.read())["release_version"]["new"])' <<<"${PLAN_JSON}")"
TAG="v${VERSION}"

if [[ "${HAS_CHANGES}" != "1" ]]; then
  die "no crate or deliverable changes detected since previous tag"
fi

if git rev-parse "${TAG}" >/dev/null 2>&1; then
  die "tag ${TAG} already exists"
fi

python3 "${ROOT_DIR}/scripts/release-versions.py" "${PLAN_ARGS[@]}"

TOTAL_STEPS=6
run_step 1 "${TOTAL_STEPS}" "Web UI typecheck" npm --prefix web run typecheck
run_step 2 "${TOTAL_STEPS}" "Web UI production build" npm --prefix web run build
run_step 3 "${TOTAL_STEPS}" "Rust clippy (workspace)" cargo clippy --workspace --all-targets -- -D warnings
run_step 4 "${TOTAL_STEPS}" "Rust tests (workspace)" cargo test --workspace

APPLY_ARGS=("${PLAN_ARGS[@]/plan/apply}")
apply_bumps() {
  python3 "${ROOT_DIR}/scripts/release-versions.py" "${APPLY_ARGS[@]}" >/dev/null
  cargo metadata --format-version 1 >/dev/null
}
run_step 5 "${TOTAL_STEPS}" "Apply version bumps for ${TAG}" apply_bumps

commit_and_tag() {
  git add Cargo.toml Cargo.lock crates/*/Cargo.toml bins/*/Cargo.toml web/package.json
  git commit -m "chore(release): ${TAG}"
  git tag -a "${TAG}" -m "Klyro ${TAG}"
}
run_step 6 "${TOTAL_STEPS}" "Commit and tag ${TAG}" commit_and_tag

COMMIT_SHA="$(git rev-parse --short HEAD)"
echo ""
echo "${C_DIM}╭─ ${C_RESET}${C_GREEN}${C_BOLD}Release ${TAG} ready${C_RESET}${C_DIM} ───────────────────────────────────────╮${C_RESET}"
echo "${C_DIM}│${C_RESET}  Commit  ${C_CYAN}${COMMIT_SHA}${C_RESET}  ·  Tag  ${C_BOLD}${TAG}${C_RESET}"
echo "${C_DIM}│${C_RESET}  Push to trigger multi-arch .deb & APT release builds:"
echo "${C_DIM}│${C_RESET}    ${C_BOLD}git push origin main ${TAG}${C_RESET}"
echo "${C_DIM}╰──────────────────────────────────────────────────────────────╯${C_RESET}"
