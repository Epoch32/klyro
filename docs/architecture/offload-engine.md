# Klyro — Offload Engine Architecture

> Part of the [Klyro Architecture Overview](../ARCHITECTURE.md).  
> Schema reference: [`schemas/offloads.schema.json`](../../schemas/offloads.schema.json) | Example: [`examples/offloads.toml`](../../examples/offloads.toml)

The **Offload Engine** is Klyro's defining differentiator: it lets local VMs, LXCs, OCI containers, and Kubernetes pods transparently spill storage, media transcoding, edge ingress, and compute to server-based and serverless cloud providers without relying applications ever knowing the difference.

---

## 1. The Transparency Contract

Every workload attached to a Klyro SDN network automatically receives:
1. **Internal Split-DNS Resolution:** The host's embedded DNS responder (`hickory-dns`) resolves `*.offload.klyro` (e.g., `s3.offload.klyro`, `stream.offload.klyro`, `edge.offload.klyro`) to a local gateway address on the virtual bridge.
2. **Protocol-Native Local Gateways:** Relying applications speak standard protocols they already support—S3 HTTP, POSIX filesystems, block devices, RTMP/SRT/HLS, HTTP reverse proxies, or the `ffmpeg` CLI.
3. **Zero Cloud Coupling:** Workloads never hold cloud API keys, never manage cloud SDKs, and stay completely insulated when Klyro dynamically shifts traffic between local hardware, a VPS running `klyro-worker`, or a serverless API.

---

## 2. Telemetry + Cost-Capped Smart Routing Engine

The `klyro-offload-router` crate evaluates every incoming request or session against a compiled, lock-free routing table backed by real-time host telemetry and a Raft-replicated spend ledger.

### Telemetry Signals
- **Host Telemetry (1s tick):** CPU utilization, RAM pressure, local GPU utilization/VRAM/active hardware encoder sessions (NVENC/VAAPI/QSV), local NVMe cache watermark, and WAN uplink/downlink throughput.
- **Backend Health & Latency:** Active probe RTT, error-rate circuit breakers, remote worker queue depth, and cold-start latency estimates for scale-to-zero / serverless backends.
- **Distributed Spend & Egress Ledger:** Real-time estimated spend per provider and per offload route (`requests`, `compute_seconds`, `storage_gb_month`, `egress_gb`) replicated via Raft so multi-node clusters enforce one unified monthly budget.

### Routing Policy Modes
| Mode | Behavior |
| :--- | :--- |
| `pin` | Always route to a single fixed backend (`local` or a named cloud provider). |
| `failover` | Route to ordered backends; fail over automatically when health probes or circuit breakers trip. |
| `spillover` | Execute locally until a `spillover_when` predicate trips (e.g., `local.gpu.util > 80% \|\| local.gpu.sessions >= 3`), then route excess work to cloud/serverless backends. |
| `tier` | Serve hot data from a local NVMe/ZFS pool and transparently page/evict cold data to cloud object storage. |
| `lowest_latency` | Dynamically select the healthiest backend with minimum RTT (accounting for cold-start penalty). |
| `lowest_cost` | Dynamically select the cheapest eligible backend meeting SLA constraints. |

### Hard Cost & Egress Guardrails (`on_budget_exceeded`)
Every route can define `monthly_budget_usd` and `max_egress_gb_month`. When a cap is reached, the router enforces the configured action *before* dispatching to paid cloud targets:
- `fallback_local` *(default)* — Stop routing to paid cloud backends and absorb load locally (queueing or degrading bitrate/speed).
- `throttle` — Rate-limit new offload requests while preserving in-flight streams and dirty cache flushes.
- `reject` — Return a standard protocol error (`503 Service Unavailable` / S3 `SlowDown`) rather than incurring surprise cloud charges.
- `alert_only` — Emit webhook/audit alerts and continue routing.

### Request Lifecycle Sequence

```mermaid
sequenceDiagram
    participant App as Local App (e.g. Jellyfin / OBS)
    participant GW as Local Offload Gateway (Media / S3 / Edge)
    participant Router as Policy & Cost-Cap Router
    participant Local as Local GPU / NVMe
    participant Prov as Ephemeral Provisioner
    participant Cloud as Remote klyro-worker / Serverless

    App->>GW: Request (RTMP Stream / ffmpeg Transcode / S3 Put)
    GW->>Router: Evaluate(route_id, payload_meta, telemetry, budget_ledger)
    alt Local capacity available OR cloud budget exceeded
        Router-->>GW: Target = Local
        GW->>Local: Execute locally
        Local-->>GW: Result / Stream
    else Local threshold exceeded AND within monthly budget cap
        Router-->>GW: Target = Cloud Worker (Spillover)
        opt No warm worker available (Scale-to-Zero)
            GW->>Prov: Wake / Provision worker (within max_spend)
            Prov->>Cloud: Boot ephemeral GPU VM / Invoke Serverless
            Cloud-->>GW: Establish outbound QUIC/WireGuard tunnel
        end
        GW->>Cloud: Stream workload over encrypted tunnel
        Cloud-->>GW: Return segments / result
        GW->>Router: Record usage metrics (compute_s, egress_bytes)
    end
    GW-->>App: Standard protocol response (App unaware of offload)
```

---

## 3. Built-in v1 Rust Offload Engines

### 3.1 Object Storage Gateway (`klyro-engine-s3`)
- **Interface:** Rust S3-compatible HTTP/HTTPS server (`axum`/`hyper`) listening on `s3.offload.klyro`.
- **Hot NVMe LRU Cache:** Serves frequent reads at local 10GbE+ line speed with zero cloud egress charges.
- **Multi-Backend Routing & Tiering:** Route buckets or key prefixes across local pools and cloud object stores (e.g., `*.mp4` to Cloudflare R2, `backups/*` to Backblaze B2, `tmp/*` pinned local).
- **Write Policies:** Configurable per route:
  - `write_through` — Cloud-durable before returning `200 OK`.
  - `write_back` — Instant local NVMe journal commit with asynchronous background cloud upload (offline-resilient).
- **Client-Side Encryption:** Optional per bucket (enabled by default for private data; toggleable off for buckets fronted by public CDNs/edge caches).

### 3.2 Block & File Storage Tiering (`klyro-engine-storage`)
- **Local Foundation:** Built on top of proven **ZFS** datasets/zvols or **LVM-thin** volumes for local integrity, snapshots, and raw NVMe throughput.
- **Block Tiering (`ublk` + NBD):**
  - Uses Linux's `ublk` (`io_uring`-based userspace block driver, kernel >= 6.0) with NBD as fallback.
  - Exposes virtual block devices (`virtio-blk` for VMs, RWO PVCs via Klyro CSI for K8s) whose logical size can exceed local NVMe capacity (e.g., 10 TiB logical disk backed by a 1 TiB local NVMe cache).
  - Splits volumes into fixed/content-addressed chunks (default 4 MiB), compresses with `zstd`, encrypts client-side (`XChaCha20-Poly1305` / `AES-256-GCM`), and tracks chunk locations in an embedded local WAL metadata store.
  - Evicts cold chunks transparently to S3/R2/B2 and faults them back on demand; streams incremental snapshots directly to cloud object storage for off-site disaster recovery.
- **File Tiering (FUSE + `virtio-fs`):**
  - Presents a standard POSIX directory for LXCs, OCI bind mounts, K8s RWX volumes, and VM `virtio-fs` shares.
  - Supports per-volume `write_back` (works seamlessly through WAN outages via local WAL) and `write_through` policies.

### 3.3 Video Streaming & Transcoding (`klyro-engine-media`)
- **Protocol Proxy (`stream.offload.klyro`):**
  - **Ingest:** Native Rust RTMP, SRT, and WHIP (WebRTC) endpoints for OBS, live cameras, and streaming apps.
  - **Origin & Playback:** Adaptive HLS/DASH/VOD HTTP origin with on-the-fly transcoding and segment caching, directly composable with Engine 1 (S3/R2) and Engine 4 (HTTP Edge).
- **Drop-in `ffmpeg` CLI Shim (`klyro-ffmpeg`):**
  - A tiny static Rust binary auto-injected into LXCs, OCI containers, or VMs via `offload_hooks.ffmpeg_shim`.
  - Existing self-hosted media apps (Jellyfin, Immich, Nextcloud, Tdarr) invoke `ffmpeg` normally.
  - `klyro-ffmpeg` inspects arguments and queries `klyrod`:
    - When local GPU (NVENC/VAAPI/QSV) has headroom -> `exec`s real local `ffmpeg` directly with zero proxy overhead.
    - When local GPU exceeds threshold -> transparently streams input chunks (or passes signed cloud object URLs if the media already resides in Engine 1/2) over the encrypted tunnel to a remote `klyro-worker` GPU node or serverless transcoder and returns the encoded stream/file identically.

### 3.4 HTTP Edge / Ingress Offload (`klyro-engine-edge`)
- **Zero Port-Forwarding & IP Privacy:** Exposes local workloads from behind residential NAT/CGNAT without opening inbound firewall ports or leaking a home IP.
- **Edge Offloading:** Remote `klyro-worker` edge nodes (e.g., a low-cost VPS) or serverless edge adapters terminate ACME/Let's Encrypt TLS, enforce WAF/rate limits, cache static assets and HLS video segments directly at the edge, and forward only dynamic origin misses over persistent outbound **QUIC/WireGuard reverse tunnels** to the target local VM, LXC, OCI container, or K8s Service.
