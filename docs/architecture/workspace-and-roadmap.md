# Nexus — Workspace Layout, OS Packaging & Implementation Roadmap

> Part of the [Nexus Architecture Overview](../ARCHITECTURE.md).

---

## 1. Rust Multi-Crate Workspace Layout

```text
nexus/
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
│   └── nexus-offload.wit             # Canonical WASM Component Model interfaces
├── proto/
│   ├── nexus_api.proto               # Control plane gRPC API (nexusctl / future Web UI)
│   ├── nexus_driver.proto            # Out-of-process gRPC driver contract
│   └── nexus_worker.proto            # nexusd <-> nexus-worker tunnel control protocol
├── crates/
│   ├── nexus-core/                   # Shared domain models, TOML schemas, schemars export, validators
│   ├── nexus-vault/                  # Envelope encryption, TPM2 sealing, mTLS CA, OIDC/RBAC
│   ├── nexus-raft/                   # Embedded openraft consensus + SQLite/Redb state machine
│   ├── nexus-telemetry/              # Host CPU/GPU/Disk/NIC probes & spend ledger accounting
│   ├── nexus-offload-router/         # Policy evaluator, circuit breakers, cost-cap enforcer
│   ├── nexus-wasm-host/              # wasmtime component host & capability-scoped HTTP bridge
│   ├── nexus-tunnel/                 # Rust QUIC (quinn) + WireGuard outbound reverse tunnels
│   ├── nexus-provisioner/            # Scale-to-zero cloud VM & serverless lifecycle manager
│   ├── nexus-engine-s3/              # Object Storage Gateway (S3 proxy + NVMe LRU cache)
│   ├── nexus-engine-storage/         # ublk/NBD block tiering & FUSE/virtio-fs file tiering
│   ├── nexus-engine-media/           # RTMP/SRT/HLS origin proxy + transcode dispatcher
│   ├── nexus-engine-edge/            # HTTP Edge reverse proxy + ACME/WAF/edge caching
│   ├── nexus-vmm/                    # Unified VmmDriver (Cloud Hypervisor + QEMU/KVM QMP)
│   ├── nexus-lxc/                    # Native LXC system container driver
│   ├── nexus-container/              # containerd + youki OCI & Compose driver
│   ├── nexus-k8s/                    # One-click K8s cluster orchestrator + CSI/SDN wiring
│   ├── nexus-sdn/                    # Linux Bridge/VLAN/VXLAN/nftables + internal split-DNS
│   └── nexus-daemon/                 # Main `nexusd` binary wiring API, Raft & all subsystems
├── bins/
│   ├── nexusctl/                     # Rich CLI + TOML GitOps applier + live TUI monitor
│   ├── nexus-worker/                 # Standalone static remote agent binary (VPS / GPU / Edge)
│   └── nexus-ffmpeg/                 # Lightweight drop-in ffmpeg CLI offload shim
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
  - `nexus-daemon` — `nexusd` binary, systemd units, and kernel/sysctl tuning.
  - `nexus-cli` — `nexusctl` binary, shell completions, and default `taplo.toml`.
  - `nexus-hypervisor` — Cloud Hypervisor, QEMU/KVM, OVMF firmware, `liblxc`, `containerd`, `youki`.
  - `nexus-storage` — `nexus-ublk`, `nexus-fuse`, ZFS tooling, and Nexus CSI driver.
  - `nexus-media` — `nexus-ffmpeg` shim and media engine helpers.
  - `nexus-worker` — Standalone zero-dependency static Linux binary (`x86_64` & `aarch64`) for any VPS/cloud host.
- **Installation Paths:**
  1. **Turnkey Appliance ISO:** Reproducible `live-build` / `debootstrap` ISO with a streamlined TUI installer (disk/ZFS pool setup, management NIC, initial admin credentials -> reboots ready to serve).
  2. **Stock Debian One-Liner:** Signed APT repository installer for fresh Debian bare-metal servers (Hetzner, OVH, custom hardware).

---

## 3. Phased Implementation Roadmap

### Phase 0: Workspace & Contracts (Foundation)
- Initialize Cargo workspace, `nexus-core` TOML schemas + `schemars` JSON Schema generation (`nexusctl schema sync` + `taplo.toml`), `wit/nexus-offload.wit`, and `proto/*.proto`.
- Build `nexus-vault` (envelope encryption + mTLS CA) and single-node `nexus-raft` state store.
- **Exit Criteria:** `nexusd` starts cleanly, validates TOML manifests (static + semantic), seals/unseals secrets, serves authenticated gRPC/REST calls to `nexusctl`, and provides full live autocomplete/validation in VS Code (Taplo).

### Phase 1: Offload Engine Core + S3 & HTTP Edge Vertical Slice
- Build `nexus-telemetry`, `nexus-offload-router` (policy evaluation + hard budget/egress caps), and `nexus-wasm-host` (load first sample WASM policy & adapter).
- Build `nexus-tunnel` (QUIC outbound reverse tunnel) and standalone `nexus-worker` binary.
- Implement **Engine 1 (`nexus-engine-s3`)** with local NVMe cache + Cloudflare R2/S3 backend + cost-cap fallback.
- Implement **Engine 4 (`nexus-engine-edge`)** routing public HTTPS traffic through a remote VPS running `nexus-worker` back to a local service with zero open ports.
- **Exit Criteria:** An unmodified S3 client and web browser hit local/edge endpoints while `nexusctl status` displays live cache hit rates, cloud spillover, and hard budget cutoff in action.

### Phase 2: Compute Plane & Linux SDN (The Proxmox Core)
- Implement `nexus-sdn` (Linux bridges, VLANs, `nftables`, `hickory-dns` split-DNS for `*.offload.nexus`).
- Implement `nexus-vmm` (Cloud Hypervisor default + QEMU/KVM profile), `nexus-lxc`, and `nexus-container` (`containerd` + `youki` + Compose import).
- Wire local ZFS/LVM-thin storage provisioning.
- **Exit Criteria:** A single TOML file launches a Cloud Hypervisor VM, a QEMU VM, an LXC, and an OCI Compose stack—all automatically resolving `s3.offload.nexus` and exposing services via `nexus-engine-edge`.

### Phase 3: Cloud-Tiered Storage & Video Streaming/Transcoding
- Implement **Engine 2 (`nexus-engine-storage`)**: Rust `ublk` encrypted cloud-tiered block volumes + FUSE/`virtio-fs` tiered filesystems with write-back/write-through policies and offline resilience tests.
- Implement **Engine 3 (`nexus-engine-media`)**: RTMP/HLS proxy + `nexus-ffmpeg` drop-in shim + `nexus-provisioner` scale-to-zero cloud GPU worker bursting.
- **Exit Criteria:** A 500 GiB virtual disk runs smoothly on a 50 GiB local NVMe cache with encrypted cloud tiering; an unmodified Jellyfin/OBS container spills heavy transcodes to an auto-provisioned cloud GPU when local GPU exceeds 80%, then terminates the cloud GPU when idle.

### Phase 4: Multi-Node HA Clustering, Managed K8s & Appliance ISO
- Complete multi-node `openraft` cluster join (`nexusctl cluster join`), WireGuard VXLAN cluster mesh, and HA workload failover/migration.
- Implement `nexus-k8s` (one-click Cloud Hypervisor K8s clusters + Nexus CSI driver + offload DNS/Edge integration).
- Build Debian `.deb` packages and the turnkey Debian appliance installer ISO.
- **Exit Criteria:** 3-node bare-metal cluster installed from ISO running VMs, LXCs, OCI apps, and a managed K8s cluster with shared cluster-wide offload budgets.

### Phase 5: Rich Embedded Web UI (Deferred until Core Proven)
- Embed a modern static SPA (e.g., Svelte 5 + TypeScript) directly inside `nexusd` over the existing REST/WebSocket API: live visual offload routing topology graph, spend/budget meters, VM/LXC consoles (`noVNC`/`xterm.js`), and visual TOML editor.
