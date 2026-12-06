# Klyro — Workspace Layout, OS Packaging & Implementation Roadmap

> Part of the [Klyro Architecture Overview](../ARCHITECTURE.md).

---

## 1. Rust Multi-Crate Workspace Layout

```text
klyro/
├── Cargo.toml                        # Workspace manifest & shared dependency pinning
├── taplo.toml                        # VS Code / Taplo automatic schema bindings
├── docs/
│   ├── ARCHITECTURE.md               # High-level overview & decision index
│   └── architecture/                 # Specialized architecture documents
├── schemas/
│   ├── common.schema.json            # Shared JSON Schema definitions
│   ├── providers.schema.json         # Schema for providers.toml
│   ├── offloads.schema.json          # Schema for offloads.toml
│   └── workloads.schema.json         # Schema for workloads/*.toml
├── examples/
│   ├── providers.toml                # Validated example providers manifest
│   ├── offloads.toml                 # Validated example offload routes manifest
│   └── workloads/
│       └── media-stack.toml          # Validated example OCI + K8s workload manifest
├── wit/
│   └── klyro-offload.wit             # Canonical WASM Component Model interfaces
├── proto/
│   ├── klyro_api.proto               # Control plane gRPC API (klyroctl / future Web UI)
│   ├── klyro_driver.proto            # Out-of-process gRPC driver contract
│   └── klyro_worker.proto            # klyrod <-> klyro-worker tunnel control protocol
├── crates/
│   ├── klyro-core/                   # Shared domain models, TOML schemas, schemars export, validators
│   ├── klyro-vault/                  # Envelope encryption, TPM2 sealing, mTLS CA, OIDC/RBAC
│   ├── klyro-raft/                   # Embedded openraft consensus + SQLite/Redb state machine
│   ├── klyro-telemetry/              # Host CPU/GPU/Disk/NIC probes & spend ledger accounting
│   ├── klyro-offload-router/         # Policy evaluator, circuit breakers, cost-cap enforcer
│   ├── klyro-wasm-host/              # wasmtime component host & capability-scoped HTTP bridge
│   ├── klyro-tunnel/                 # Rust QUIC (quinn) + WireGuard outbound reverse tunnels
│   ├── klyro-provisioner/            # Scale-to-zero cloud VM & serverless lifecycle manager
│   ├── klyro-engine-s3/              # Object Storage Gateway (S3 proxy + NVMe LRU cache)
│   ├── klyro-engine-storage/         # ublk/NBD block tiering & FUSE/virtio-fs file tiering
│   ├── klyro-engine-media/           # RTMP/SRT/HLS origin proxy + transcode dispatcher
│   ├── klyro-engine-edge/            # HTTP Edge reverse proxy + ACME/WAF/edge caching
│   ├── klyro-vmm/                    # Unified VmmDriver (Cloud Hypervisor + QEMU/KVM QMP)
│   ├── klyro-lxc/                    # Native LXC system container driver
│   ├── klyro-container/              # containerd + youki OCI & Compose driver
│   ├── klyro-k8s/                    # One-click K8s cluster orchestrator + CSI/SDN wiring
│   ├── klyro-sdn/                    # Linux Bridge/VLAN/VXLAN/nftables + internal split-DNS
│   └── klyro-daemon/                 # Main `klyrod` binary wiring API, Raft & all subsystems
├── bins/
│   ├── klyroctl/                     # Rich CLI + TOML GitOps applier + live TUI monitor
│   ├── klyro-worker/                 # Standalone static remote agent binary (VPS / GPU / Edge)
│   └── klyro-ffmpeg/                 # Lightweight drop-in ffmpeg CLI offload shim
└── packaging/
    ├── debian/                       # .deb packaging specs & systemd service units
    └── iso/                          # Turnkey Debian appliance ISO build scripts
```

### Target Rust Crate Stack
- **Async / Networking / API:** `tokio`, `axum`, `hyper`, `tonic` (gRPC), `quinn` (QUIC), `hickory-dns` (internal split-DNS), `rtnetlink`.
- **Consensus & Storage:** `openraft`, `redb` / `sqlx` (SQLite), `libublk` (`ublk` io_uring block driver), `fuser` (FUSE), `zstd`.
- **Extensibility & Schemas:** `wasmtime` (Component Model), `serde`, `toml`, `schemars` (JSON Schema generation).
- **Security:** `rustls`, `rcgen` (embedded CA), `aes-gcm` / `chacha20poly1305`, `argon2`, `tss-esapi` (TPM2), `openidconnect`.
- **CLI & TUI:** `clap`, `ratatui` (live terminal dashboard for offload routing & spend monitoring prior to Web UI).

---

## 2. OS Packaging & Distribution (Debian Appliance)

- **Base OS:** Minimal Debian Stable (kernel >= 6.6 for mature `ublk`, `io_uring`, cgroups v2, ZFS, and KVM support).
- **`.deb` Package Topology:**
  - `klyro-daemon` — `klyrod` binary, systemd units, and kernel/sysctl tuning.
  - `klyro-cli` — `klyroctl` binary, shell completions, and default `taplo.toml`.
  - `klyro-hypervisor` — Cloud Hypervisor, QEMU/KVM, OVMF firmware, `liblxc`, `containerd`, `youki`.
  - `klyro-storage` — `klyro-ublk`, `klyro-fuse`, ZFS tooling, and Klyro CSI driver.
  - `klyro-media` — `klyro-ffmpeg` shim and media engine helpers.
  - `klyro-worker` — Standalone zero-dependency static Linux binary (`x86_64` & `aarch64`) for any VPS/cloud host.
- **Installation Paths:**
  1. **Turnkey Appliance ISO:** Reproducible `live-build` / `debootstrap` ISO with a streamlined TUI installer (disk/ZFS pool setup, management NIC, initial admin credentials -> reboots ready to serve).
  2. **Stock Debian One-Liner:** Signed APT repository installer for fresh Debian bare-metal servers (Hetzner, OVH, custom hardware).

---

## 3. Phased Implementation Roadmap

### Phase 0: Workspace & Contracts (Foundation)
- Initialize Cargo workspace, `klyro-core` TOML schemas + `schemars` JSON Schema generation (`klyroctl schema sync` + `taplo.toml`), `wit/klyro-offload.wit`, and `proto/*.proto`.
- Build `klyro-vault` (envelope encryption + mTLS CA) and single-node `klyro-raft` state store.
- **Exit Criteria:** `klyrod` starts cleanly, validates TOML manifests (static + semantic), seals/unseals secrets, serves authenticated gRPC/REST calls to `klyroctl`, and provides full live autocomplete/validation in VS Code (Taplo).

### Phase 1: Offload Engine Core + S3 & HTTP Edge Vertical Slice
- Build `klyro-telemetry`, `klyro-offload-router` (policy evaluation + hard budget/egress caps), and `klyro-wasm-host` (load first sample WASM policy & adapter).
- Build `klyro-tunnel` (QUIC outbound reverse tunnel) and standalone `klyro-worker` binary.
- Implement **Engine 1 (`klyro-engine-s3`)** with local NVMe cache + Cloudflare R2/S3 backend + cost-cap fallback.
- Implement **Engine 4 (`klyro-engine-edge`)** routing public HTTPS traffic through a remote VPS running `klyro-worker` back to a local service with zero open ports.
- **Exit Criteria:** An unmodified S3 client and web browser hit local/edge endpoints while `klyroctl status` displays live cache hit rates, cloud spillover, and hard budget cutoff in action.

### Phase 2: Compute Plane & Linux SDN (The Proxmox Core)
- Implement `klyro-sdn` (Linux bridges, VLANs, `nftables`, `hickory-dns` split-DNS for `*.offload.klyro`).
- Implement `klyro-vmm` (Cloud Hypervisor default + QEMU/KVM profile), `klyro-lxc`, and `klyro-container` (`containerd` + `youki` + Compose import).
- Wire local ZFS/LVM-thin storage provisioning.
- **Exit Criteria:** A single TOML file launches a Cloud Hypervisor VM, a QEMU VM, an LXC, and an OCI Compose stack—all automatically resolving `s3.offload.klyro` and exposing services via `klyro-engine-edge`.

### Phase 3: Cloud-Tiered Storage & Video Streaming/Transcoding
- Implement **Engine 2 (`klyro-engine-storage`)**: Rust `ublk` encrypted cloud-tiered block volumes + FUSE/`virtio-fs` tiered filesystems with write-back/write-through policies and offline resilience tests.
- Implement **Engine 3 (`klyro-engine-media`)**: RTMP/HLS proxy + `klyro-ffmpeg` drop-in shim + `klyro-provisioner` scale-to-zero cloud GPU worker bursting.
- **Exit Criteria:** A 500 GiB virtual disk runs smoothly on a 50 GiB local NVMe cache with encrypted cloud tiering; an unmodified Jellyfin/OBS container spills heavy transcodes to an auto-provisioned cloud GPU when local GPU exceeds 80%, then terminates the cloud GPU when idle.

### Phase 4: Multi-Node HA Clustering, Managed K8s & Appliance ISO
- Complete multi-node `openraft` cluster join (`klyroctl cluster join`), WireGuard VXLAN cluster mesh, and HA workload failover/migration.
- Implement `klyro-k8s` (one-click Cloud Hypervisor K8s clusters + Klyro CSI driver + offload DNS/Edge integration).
- Build Debian `.deb` packages and the turnkey Debian appliance installer ISO.
- **Exit Criteria:** 3-node bare-metal cluster installed from ISO running VMs, LXCs, OCI apps, and a managed K8s cluster with shared cluster-wide offload budgets.

### Phase 5: Rich Embedded Web UI (Deferred until Core Proven)
- Embed a modern static SPA (e.g., Svelte 5 + TypeScript) directly inside `klyrod` over the existing REST/WebSocket API: live visual offload routing topology graph, spend/budget meters, VM/LXC consoles (`noVNC`/`xterm.js`), and visual TOML editor.
