# Klyro — Compute, Networking & Remote Worker Architecture

> Part of the [Klyro Architecture Overview](../ARCHITECTURE.md).  
> Schema references: [`schemas/workloads.schema.json`](../../schemas/workloads.schema.json) | [`schemas/providers.schema.json`](../../schemas/providers.schema.json)

Klyro unifies four distinct workload classes (**VMs, LXCs, OCI/Docker, and Kubernetes**) onto one coherent Linux SDN and remote-tunnel plane so every workload can seamlessly consume local resources and transparent cloud offloads.

---

## 1. Unified Compute Plane

All compute backends implement a shared Rust `WorkloadDriver` trait (`create`, `start`, `stop`, `snapshot`, `migrate`, `metrics`, `console`, `attach_offload_hooks`), allowing consistent TOML declarations, CLI management, RBAC, and telemetry across every runtime.

### 1.1 Dual-VMM Virtual Machines (`klyro-vmm`)
- **Default Profile — Cloud Hypervisor (`cloud_hypervisor`):**
  - Pure Rust VMM built on `rust-vmm` + KVM.
  - Sub-second boot times, minimal RAM overhead, native `virtio-blk` (backed by ZFS or `ublk` cloud-tiered disks), `virtio-fs` (cloud-tiered POSIX mounts), `virtio-net`, and VFIO PCIe/GPU passthrough.
  - Ideal for modern Linux server VMs, cloud-init appliances, and Managed Kubernetes worker nodes.
- **Compatibility Profile — QEMU/KVM (`qemu`):**
  - Managed cleanly by `klyrod` over QMP.
  - Selectable per VM for Windows desktops, legacy BIOS/emulated hardware, SPICE/noVNC display consoles, complex USB/GPU passthrough, and mature live migration.

### 1.2 Native LXC System Containers (`klyro-lxc`)
- Full unprivileged Linux system containers (`liblxc` + cgroups v2) with systemd/init support and fast ZFS rootfs cloning—matching Proxmox CT ergonomics while natively injecting Klyro SDN DNS and offload hooks (e.g., `klyro-ffmpeg` shim and FUSE tiered mounts).

### 1.3 Native OCI / Docker & Compose (`klyro-container`)
- Built directly on **`containerd`** with the Rust **`youki`** OCI runtime as the default low-level runtime—eliminating the need to spin up a VM just to run containers.
- Supports direct `docker-compose.yml` import translated into Klyro TOML workloads, plus an optional Docker-compatible socket proxy for existing tooling.

### 1.4 One-Click Managed Kubernetes (`klyro-k8s`)
- Provisions isolated, production-ready Kubernetes clusters inside lightweight **Cloud Hypervisor VMs**.
- **Pre-wired automatically:**
  - **Klyro CSI Driver:** Exposes local ZFS volumes and cloud-tiered `ublk`/FUSE volumes as native Kubernetes StorageClasses (RWO & RWX).
  - **Klyro SDN & Edge Integration:** Maps Kubernetes LoadBalancer/Ingress resources cleanly into local Linux SDN and `klyro-engine-edge`.
  - **Offload DNS Injection:** Configures CoreDNS forwarding so every pod resolves `*.offload.klyro` transparently.
- Running K8s inside microVMs enables multiple independent clusters per host, clean rolling Kubernetes version upgrades, and instant teardown without ever destabilizing the bare-metal host OS.

---

## 2. Local Networking & Linux SDN (`klyro-sdn`)

- **Single-Node & LAN Networking:** Standard Linux bridges (`br0`, `nxbr-*`), 802.1Q VLAN tagging, and `nftables` stateful firewalling/NAT managed via Rust `rtnetlink`.
- **Multi-Node Cluster Mesh:** Encrypted VXLAN overlays routed over kernel WireGuard tunnels between cluster nodes, giving VMs, LXCs, OCI containers, and K8s nodes a flat L2/L3 fabric across physical hosts.
- **Internal Split-DNS (`hickory-dns`):** Embedded DNS responder bound to bridge gateways providing:
  - Automatic workload discovery (`<name>.vm.klyro`, `<name>.lxc.klyro`, `<name>.oci.klyro`, `<name>.k8s.klyro`).
  - Offload gateway resolution (`s3.offload.klyro`, `stream.offload.klyro`, `edge.offload.klyro`) pointing to local anycast/gateway listeners.

---

## 3. Outbound Tunnels & Remote Worker Lifecycle (`klyro-tunnel` & `klyro-provisioner`)

### 3.1 Built-in Rust Outbound Reverse Tunnels (`klyro-tunnel`)
Home and edge servers frequently sit behind residential NAT, CGNAT, or dynamic IPs. Klyro solves this natively:
- **QUIC Multiplexed Streams (`quinn`):** Used for L7/stream forwarding (HTTP Edge ingress, live video streams, remote `ffmpeg` transcode streams, serverless webhook callbacks) with zero head-of-line blocking and seamless IP roaming.
- **WireGuard L3 Overlay (kernel netlink / `boringtun` fallback):** Used for transparent IP-level routing between cluster nodes and remote compute workers.
- **Zero Open Inbound Ports:** `klyrod` initiates mutually-authenticated outbound tunnels to remote edge VPSes and relay/rendezvous points.

### 3.2 Hybrid Remote Worker Model
1. **BYO Static Remote Server (`klyro-worker`):**
   - A single, zero-dependency static Rust binary (x86_64 & aarch64) deployable on *any* VPS, dedicated server, or remote GPU box.
   - Authenticates via short-lived mTLS token, establishes an encrypted tunnel back to `klyrod`, and advertises its capabilities (`http_edge`, `media_transcode_cpu`, `media_transcode_gpu`, `compute_burst`).
2. **Ephemeral Scale-to-Zero Provisioning (`klyro-provisioner`):**
   - Invokes Tier 2 WASM or Tier 3 gRPC `cloud-provisioner` plugins (e.g., Hetzner, RunPod, AWS EC2 Spot, Fly Machines, Modal) when routing policies trigger cloud spillover.
   - Bootstraps `klyro-worker` automatically via cloud-init/container entrypoint, routes work until load subsides, and terminates instances after `idle_shutdown_seconds`.
   - **Dead-Man's Switch Watchdog:** Every ephemeral `klyro-worker` self-terminates if it loses control-plane heartbeats for a configurable grace period, preventing orphaned cloud billing if the local home server loses power or internet.
