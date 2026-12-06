# Live System Updates & Lifecycle

Klyro uses a **Hybrid Signed APT + Pre-Upgrade Root Snapshot** update model—giving Proxmox-style non-rebooting control-plane updates alongside TrueNAS/ZFS-style atomic rollback safety, on both the turnkey appliance ISO and stock Debian installs.

## Architecture

1. **Static GPG-Signed APT Repository (`packaging/repo/build-apt-repo.sh`)**
   - Publishes `klyro-daemon`, `klyro-cli`, `klyro-worker`, and `klyro-media` `.deb` packages into a static Deb822 APT repository (`dists/bookworm/{stable,testing,nightly}`) with `InRelease` + `Release.gpg` + `klyro-archive-keyring.gpg`.
   - Zero-server-cost hosting on **GitHub Pages**, **Cloudflare R2**, or any S3/HTTP static host (or a private LAN mirror for air-gapped homelabs).
   - Configured via `/etc/apt/sources.list.d/klyro.sources` (marked in `DEBIAN/conffiles` so channel/mirror customizations survive upgrades).

2. **Zero-Disruption Daemon Restarts (`KillMode=process`)**
   - `klyrod.service` sets `KillMode=process`, and `klyro-daemon`'s `DEBIAN/postinst` runs `systemctl try-restart klyrod.service` on upgrade.
   - Running VMs (Cloud Hypervisor / QEMU), LXCs, and OCI containers keep running uninterrupted across `klyrod` upgrades.
   - `klyroctl update apply --klyro-only` upgrades only `klyro-*` packages and never requires a host reboot.

3. **Pre-Upgrade ZFS / LVM-Thin Root Snapshots (`crates/klyro-updater`)**
   - Automatically detects the root filesystem from `/proc/mounts` (`zfs` dataset or `/dev/mapper/<vg>-<lv>`).
   - Before applying upgrades, takes a timestamped snapshot (`klyro-pre-upgrade-<unix_ts>`).
   - `klyroctl update snapshots` lists available recovery points; `klyroctl update rollback <snapshot-id>` rolls back via `zfs rollback -r` or `lvconvert --merge`.

4. **Raft Quorum Safety Guardrails**
   - Single-node hosts upgrade freely.
   - On 2-node HA clusters, rebooting updates are blocked unless `--force` is passed (preventing majority loss).
   - On 3+ node HA clusters, rebooting updates on the active Raft leader are blocked until followers are upgraded first (or `--force` is passed).

## Operator Workflow

```bash
# Check available Klyro & Debian security updates
klyroctl update check

# Switch release channel or point at a custom R2 / LAN mirror
klyroctl update channel testing --repo-url https://updates.example.com/klyro

# Preview pending upgrades without modifying the host
klyroctl update apply --dry-run

# Upgrade Klyro daemon & CLI only (no reboot, VMs stay live)
klyroctl update apply --klyro-only

# Full OS + Klyro upgrade (takes ZFS/LVM snapshot automatically)
klyroctl update apply

# Inspect or roll back pre-upgrade snapshots
klyroctl update snapshots
klyroctl update rollback klyro-pre-upgrade-1764800000
```

## Publishing a Release Repo (Docker)

```bash
# Build .deb packages and static APT repo under dist/apt-repo/
docker run --rm -v "$PWD:/src" klyro-builder repo 0.2.0 stable

# With GPG signing (mount your GPG keyring or run in CI):
KLYRO_GPG_KEY_ID=<KEY_ID> ./packaging/repo/build-apt-repo.sh stable
```
