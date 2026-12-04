# Live System Updates & Lifecycle

Nexus uses a **Hybrid Signed APT + Pre-Upgrade Root Snapshot** update model—giving Proxmox-style non-rebooting control-plane updates alongside TrueNAS/ZFS-style atomic rollback safety, on both the turnkey appliance ISO and stock Debian installs.

## Architecture

1. **Static GPG-Signed APT Repository (`packaging/repo/build-apt-repo.sh`)**
   - Publishes `nexus-daemon`, `nexus-cli`, `nexus-worker`, and `nexus-media` `.deb` packages into a static Deb822 APT repository (`dists/bookworm/{stable,testing,nightly}`) with `InRelease` + `Release.gpg` + `nexus-archive-keyring.gpg`.
   - Zero-server-cost hosting on **GitHub Pages**, **Cloudflare R2**, or any S3/HTTP static host (or a private LAN mirror for air-gapped homelabs).
   - Configured via `/etc/apt/sources.list.d/nexus.sources` (marked in `DEBIAN/conffiles` so channel/mirror customizations survive upgrades).

2. **Zero-Disruption Daemon Restarts (`KillMode=process`)**
   - `nexusd.service` sets `KillMode=process`, and `nexus-daemon`'s `DEBIAN/postinst` runs `systemctl try-restart nexusd.service` on upgrade.
   - Running VMs (Cloud Hypervisor / QEMU), LXCs, and OCI containers keep running uninterrupted across `nexusd` upgrades.
   - `nexusctl update apply --nexus-only` upgrades only `nexus-*` packages and never requires a host reboot.

3. **Pre-Upgrade ZFS / LVM-Thin Root Snapshots (`crates/nexus-updater`)**
   - Automatically detects the root filesystem from `/proc/mounts` (`zfs` dataset or `/dev/mapper/<vg>-<lv>`).
   - Before applying upgrades, takes a timestamped snapshot (`nexus-pre-upgrade-<unix_ts>`).
   - `nexusctl update snapshots` lists available recovery points; `nexusctl update rollback <snapshot-id>` rolls back via `zfs rollback -r` or `lvconvert --merge`.

4. **Raft Quorum Safety Guardrails**
   - Single-node hosts upgrade freely.
   - On 2-node HA clusters, rebooting updates are blocked unless `--force` is passed (preventing majority loss).
   - On 3+ node HA clusters, rebooting updates on the active Raft leader are blocked until followers are upgraded first (or `--force` is passed).

## Operator Workflow

```bash
# Check available Nexus & Debian security updates
nexusctl update check

# Switch release channel or point at a custom R2 / LAN mirror
nexusctl update channel testing --repo-url https://updates.example.com/nexus

# Preview pending upgrades without modifying the host
nexusctl update apply --dry-run

# Upgrade Nexus daemon & CLI only (no reboot, VMs stay live)
nexusctl update apply --nexus-only

# Full OS + Nexus upgrade (takes ZFS/LVM snapshot automatically)
nexusctl update apply

# Inspect or roll back pre-upgrade snapshots
nexusctl update snapshots
nexusctl update rollback nexus-pre-upgrade-1764800000
```

## Publishing a Release Repo (Docker)

```bash
# Build .deb packages and static APT repo under dist/apt-repo/
docker run --rm -v "$PWD:/src" nexus-builder repo 0.2.0 stable

# With GPG signing (mount your GPG keyring or run in CI):
NEXUS_GPG_KEY_ID=<KEY_ID> ./packaging/repo/build-apt-repo.sh stable
```
