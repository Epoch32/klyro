#!/usr/bin/env bash
set -euo pipefail

MODE="${1:-deb}"
VERSION="${2:-0.1.0}"

case "${MODE}" in
  deb)
    ./packaging/debian/build-deb.sh "${VERSION}"
    ;;
  repo)
    ./packaging/debian/build-deb.sh "${VERSION}"
    ./packaging/repo/build-apt-repo.sh "${3:-stable}"
    ;;
  iso)
    ./packaging/debian/build-deb.sh "${VERSION}"
    ./packaging/iso/build-iso.sh
    ;;
  shell)
    exec /bin/bash
    ;;
  *)
    echo "usage: klyro-build [deb|repo|iso|shell] [version] [channel]" >&2
    exit 1
    ;;
esac
