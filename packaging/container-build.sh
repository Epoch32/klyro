#!/usr/bin/env bash
set -euo pipefail

MODE="${1:-deb}"
VERSION="${2:-0.1.0}"

case "${MODE}" in
  deb)
    ./packaging/debian/build-deb.sh "${VERSION}"
    ;;
  iso)
    ./packaging/debian/build-deb.sh "${VERSION}"
    ./packaging/iso/build-iso.sh
    ;;
  shell)
    exec /bin/bash
    ;;
  *)
    echo "usage: nexus-build [deb|iso|shell] [version]" >&2
    exit 1
    ;;
esac
