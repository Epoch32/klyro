# Nexus — Architecture Overview

> **Status:** Draft v1.0  
> **Target Platform:** Linux (Debian-based Turnkey Appliance ISO + Stock Debian Package Installer)  
> **Core Implementation Language:** Rust (Multi-Crate Workspace)

**Nexus** is a Rust-powered Proxmox VE alternative that unifies **VMs, LXCs, Docker/OCI containers, and Kubernetes** on a single cohesive platform—with **transparent, policy-driven cloud offloading** as its defining architectural primitive.

Local workloads interact with standard local endpoints, mounts, or binaries (`s3.offload.nexus`, `/mnt/tiered`, `rtmp://stream.offload.nexus`, `ffmpeg`, local virtual IPs) and never know whether execution stays local, caches on NVMe, spills over to a remote VPS running `nexus-worker`, or routes to serverless cloud infrastructure.

---

## Documentation Index

| Document | Scope |
| :--- | :--- |
| [Offload Engine](architecture/offload-engine.md) | Transparency model, Telemetry + Cost-Capped Smart Router, and the 4 built-in v1 engines (S3, Block/File Tiering, Video Streaming + `ffmpeg` shim, HTTP Edge) |
| [Extensibility & Schemas](architecture/extensibility-and-schemas.md) | Tiered extensibility (TOML, WASM/WIT, gRPC/OCI drivers), Rust-first JSON Schema strategy, `nexusctl schema sync`, and VS Code/Taplo setup |
| [Compute & Networking](architecture/compute-and-networking.md) | Dual-VMM (Cloud Hypervisor + QEMU/KVM), Native LXC, `containerd`+`youki` OCI/Compose, One-click Managed K8s, Linux SDN + Split-DNS, and QUIC/WireGuard Tunnels |
| [Clustering & Security](architecture/clustering-and-security.md) | Embedded `openraft` + SQLite/Redb control plane, Zero-Trust key hierarchy, client-side storage encryption, mTLS CA, RBAC + OIDC/SSO, and risk mitigations |
| [Live Updates & Lifecycle](architecture/updates-and-lifecycle.md) | Signed static APT repo (GitHub Pages / R2), `KillMode=process` zero-disruption daemon upgrades, ZFS/LVM pre-upgrade snapshots, and Raft quorum guardrails |
| [Workspace & Roadmap](architecture/workspace-and-roadmap.md) | Rust multi-crate Cargo layout, core crate choices, Debian appliance packaging & ISO strategy, and phased implementation roadmap (Phases 0–5) |

### Canonical Contracts & Schemas
- **TOML JSON Schemas:** [`schemas/common.schema.json`](../schemas/common.schema.json), [`schemas/providers.schema.json`](../schemas/providers.schema.json), [`schemas/offloads.schema.json`](../schemas/offloads.schema.json), [`schemas/workloads.schema.json`](../schemas/workloads.schema.json)
- **WASM Component Interface:** [`wit/nexus-offload.wit`](../wit/nexus-offload.wit)
- **Editor Binding:** [`taplo.toml`](../taplo.toml)
- **Validated Examples:** [`examples/providers.toml`](../examples/providers.toml), [`examples/offloads.toml`](../examples/offloads.toml), [`examples/workloads/media-stack.toml`](../examples/workloads/media-stack.toml)

---

## Locked Design Decision Matrix

| Architectural Area | Locked Decision |
| :--- | :--- |
| **OS & Packaging** | Turnkey Debian-based appliance (installer ISO + one-liner `.deb` install on stock Debian) |
| **Offloading Paradigm** | Hybrid: **Protocol Gateways** + **Transparent Compute Bursting** (with optional Native Task API) |
| **Extensibility Runtime** | Tiered: **Declarative TOML manifests** (zero code) + **WASM/WASI Components (WIT)** (sandboxed) + **gRPC/OCI drivers** (escape hatch) |
| **Config & Manifest Format** | **TOML** primary (JSON/YAML accepted at API & CLI layer for Docker/K8s interop) |
| **Routing Policy Engine** | **Telemetry + Cost-Capped Smart Routing** (static, failover, load spillover, latency-aware, hard monthly budget & egress caps) |
| **Built-in v1 Offload Engines** | 1. Object Storage Gateway (S3)<br>2. Block & File Storage Tiering (`ublk`/NBD + FUSE/`virtio-fs`)<br>3. Video Streaming & Transcoding (Protocol Proxy + drop-in `ffmpeg` shim)<br>4. HTTP Edge / Ingress Offload |
| **VM Hypervisor** | **Dual VMM**: **Cloud Hypervisor** (Rust) by default + **QEMU/KVM** compatibility/desktop/full-passthrough profile |
| **LXC, Docker & K8s** | Native **LXCs** + Native **OCI/Compose** (`containerd` + Rust `youki`) + One-click **Managed K8s clusters** in lightweight Cloud Hypervisor VMs |
| **Networking & Cloud Tunnels** | Native Linux SDN (Bridges/VLAN/VXLAN + internal split-DNS) + built-in Rust **WireGuard/QUIC outbound reverse tunnels** |
| **Storage & Cloud Tiering** | **ZFS / LVM-thin** locally + Rust **`ublk` (io_uring)/NBD** (block tiering) & **FUSE/`virtio-fs`** (file tiering) with per-volume write-back/write-through policies |
| **Remote Worker Lifecycle** | Hybrid: single-binary **`nexus-worker`** agent (any VPS/GPU box) + native **auto-provisioning & scale-to-zero** for cloud APIs & serverless |
| **Control Plane & Clustering** | **Embedded Raft (`openraft` + SQLite/Redb)** inside `nexusd` — zero external DB deps, seamless 1-to-N node HA |
| **Security & Auth** | **Zero-Trust by Default**: client-side envelope encryption, embedded secrets vault (+ TPM2), mTLS PKI, RBAC + OIDC/SSO |
| **Management UX** | **`nexusctl` CLI + Declarative TOML/GitOps + gRPC/REST/WebSocket API** first (Web UI deferred until core Rust engines are proven) |

---

## High-Level System Architecture

```mermaid
flowchart TB
    subgraph UX["Management & Automation Layer"]
        CLI["nexusctl CLI"]
        GITOPS["Declarative TOML / GitOps Sync"]
        API["gRPC + REST/OpenAPI + WebSocket API"]
        CLI --> API
        GITOPS --> API
    end

    subgraph CP["nexusd — Control Plane & Cluster State"]
        RAFT["Embedded Raft Consensus (openraft + SQLite/Redb)"]
        VAULT["Secrets Vault + mTLS CA (TPM2 Auto-Unseal)"]
        RBAC["Auth / RBAC / OIDC"]
        ROUTER["Offload Policy & Cost-Cap Router"]
        TELEM["Telemetry Collector (CPU/GPU/Disk/RTT/Spend)"]
        PROV["Cloud & Serverless Provisioner (Scale-to-Zero)"]
        API --> RBAC
        RBAC --> RAFT
        TELEM --> ROUTER
        RAFT --> ROUTER
        VAULT --> PROV
        ROUTER --> PROV
    end

    subgraph EXT["Tiered Extension Runtime"]
        TOML_P["Declarative TOML Providers"]
        WASM_P["WASM / WASI Components (wasmtime)"]
        GRPC_P["Out-of-Process gRPC / OCI Drivers"]
        ROUTER --> TOML_P
        ROUTER --> WASM_P
        ROUTER --> GRPC_P
    end

    subgraph ENGINES["Built-in v1 Rust Offload Engines"]
        E_S3["Object Storage Gateway (S3 + NVMe Cache)"]
        E_STOR["Block & File Tiering (ublk/NBD + FUSE/virtio-fs)"]
        E_MEDIA["Video Streaming & Transcode (RTMP/HLS + ffmpeg Shim)"]
        E_EDGE["HTTP Edge / Ingress Proxy"]
        ROUTER --> E_S3
        ROUTER --> E_STOR
        ROUTER --> E_MEDIA
        ROUTER --> E_EDGE
    end

    subgraph COMPUTE["Local Compute Plane"]
        VMM["Dual VMM Engine (Cloud Hypervisor + QEMU/KVM)"]
        LXC["Native LXC System Containers"]
        OCI["Native OCI / Compose (containerd + youki)"]
        K8S["One-Click K8s Clusters (in Cloud Hypervisor VMs)"]
        RAFT --> VMM
        RAFT --> LXC
        RAFT --> OCI
        RAFT --> K8S
    end

    subgraph NETSTOR["Host Infrastructure Plane"]
        SDN["Linux SDN (Bridge/VLAN/VXLAN + Split-DNS *.offload.nexus)"]
        TUN["Rust WireGuard / QUIC Outbound Reverse Tunnels"]
        ZFS["Local Storage (ZFS / LVM-thin / NVMe Cache)"]
        COMPUTE --> SDN
        SDN --> ENGINES
        E_STOR --> ZFS
        E_S3 --> ZFS
        ENGINES --> TUN
    end

    subgraph CLOUD["External Cloud & Remote Targets"]
        WORKER["nexus-worker Agent (Any VPS / Dedicated / Ephemeral Cloud GPU)"]
        OBJ["Cloud Object Storage (R2 / B2 / AWS S3)"]
        SLESS["Serverless Providers (Cloudflare / Lambda / Modal / RunPod)"]
        TUN <--> WORKER
        E_S3 --> OBJ
        E_STOR --> OBJ
        ENGINES --> SLESS
        PROV --> WORKER
        PROV --> SLESS
    end
```
