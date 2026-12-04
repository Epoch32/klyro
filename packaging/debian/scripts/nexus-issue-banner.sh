#!/usr/bin/env bash
set -euo pipefail

# Writes a Proxmox-style management banner to /etc/issue showing live node endpoints.
IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
IP="${IP:-127.0.0.1}"
HOST="$(hostname 2>/dev/null || echo nexus)"
if [[ "${HOST}" == *.* ]]; then
  DOMAIN="${HOST}"
else
  DOMAIN="${HOST}.local"
fi

cat > /etc/issue <<EOF

======================================================================
  NEXUS HYPERVISOR & CLOUD OFFLOAD APPLIANCE  (${HOST})
----------------------------------------------------------------------
  Web UI (HTTPS):    https://${DOMAIN}
  Auth / 2FA:        https://${DOMAIN}/authelia
  gRPC API (mTLS):   https://${IP}:50051
  S3 Gateway:        http://${IP}:9000
  Media Origin:      http://${IP}:8081
  CLI Status:        nexusctl --pki-dir /var/lib/nexus/pki status
  Re-run Setup:      sudo nexus-setup
======================================================================

\n \l

EOF
