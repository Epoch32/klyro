# Klyro — Control Plane, Clustering & Zero-Trust Security

> Part of the [Klyro Architecture Overview](../ARCHITECTURE.md).

---

## 1. Control Plane & Embedded Raft Clustering (`klyro-raft`)

Unlike Proxmox VE's Corosync + `pmxcfs` FUSE stack, **`klyrod`** is a self-contained Rust control-plane daemon with zero external database dependencies.

### State & Consensus Architecture
- **Consensus Engine:** Embedded **`openraft`** running inside `klyrod`.
- **Storage Backend:** Embedded transactional KV/SQL engine (**`redb`** or WAL-mode **SQLite**) storing cluster-wide desired state:
  - Workload specifications (VMs, LXCs, OCI stacks, K8s clusters)
  - SDN IPAM allocations, VLANs, and internal DNS records
  - Offload provider definitions, routing policies, and the **cluster-wide spend & egress ledger**
  - RBAC roles, OIDC configs, encrypted secrets blobs, and mTLS CA state
- **Real-Time Data Plane:** High-frequency host telemetry (1s metrics), console streams, and log tails flow directly over authenticated node-to-node gRPC/QUIC streams rather than bloating the Raft log.

### Seamless 1-to-N Node Scaling
- **Single-Node Mode:** Starts immediately as a 1-node Raft leader on boot—zero clustering overhead or external services required.
- **Multi-Node HA Mode:** Running `klyroctl cluster join <token> <seed-ip>`:
  1. Exchanges short-lived mTLS bootstrap credentials.
  2. Joins the node to the WireGuard cluster mesh and Raft group (3/5/7 voters + unlimited non-voting learners).
  3. Enables HA workload failover, live VM migration, and cluster-wide budget enforcement across all nodes.

---

## 2. Zero-Trust Security Architecture (`klyro-vault`)

Because Klyro manages bare-metal virtualization, holds third-party cloud API keys, and tiers user data onto external cloud infrastructure, security is enforced by default across every layer.

### 2.1 Key Hierarchy & Embedded Secrets Vault
```text
TPM2 Hardware Seal / Shamir Recovery Shares
  └── Cluster Master Key (in-memory only while unsealed)
        └── Cluster KEK (Key Encryption Key, rotated periodically)
              ├── Per-Secret DEKs (Cloud API keys, OIDC secrets, ACME keys)
              └── Per-Volume DEKs (ublk block volumes, FUSE filesystems, S3 encrypted buckets)
```
- **Auto-Unseal:** Supports **TPM2** hardware auto-unseal on trusted boot so unattended homelab/server reboots resume cleanly, paired with offline Shamir recovery shares for disaster recovery.
- **Client-Side Storage Encryption:** Every chunk written by `klyro-engine-storage` (`ublk` / FUSE) is compressed (`zstd`) and encrypted locally with **`AES-256-GCM`** or **`XChaCha20-Poly1305`** (with chunk-index/volume AAD to prevent block-reordering attacks) *before* transmission. Cloud storage providers never see plaintext data or directory names.

### 2.2 Post-Quantum Readiness & Crypto-Agility
- **Data at Rest (Quantum & Lattice-Independent):** All Vault secrets and cloud-tiered storage chunks use 256-bit symmetric AEAD (`AES-256-GCM` / `XChaCha20-Poly1305`) tagged with an explicit `cipher` identifier for zero-downtime rotation.
- **Transport Confidentiality:** `klyrod`, `klyroctl`, and `klyro-worker` mTLS channels use `rustls` with hybrid post-quantum key exchange (**X25519 + ML-KEM-768**), and WireGuard cluster/worker tunnels layer a **256-bit Pre-Shared Key (PSK)** for pure symmetric confidentiality.
- **Non-Lattice Root & Plugin Trust:** Embedded PKI issues short-lived mTLS X.509 certificates (auto-rotated every 24h), while offline root trust anchors, cluster bootstrap bundles, and WASM offload plugins adopt **SLH-DSA (SPHINCS+, NIST FIPS 205)** hash-based signatures—relying solely on standard hash functions with zero algebraic or lattice assumptions.

### 2.3 Authentication & Fine-Grained RBAC
- **Identity Providers:** Klyro Native Auth (built-in Argon2id local accounts by default), scoped API tokens, and optional **OIDC/SSO** (Authentik, Keycloak, Pocket ID, GitHub, Google).
- **Scoped Authorization:** Permissions are scoped per namespace/project across workload types, storage pools, cloud providers, and **offload spend limits** (e.g., allowing a project team to deploy OCI stacks with a $10/mo S3 offload cap without viewing global cloud credentials or touching bare-metal networking).

### 2.4 Plugin & Offload Sandboxing
- **WASM Components (`wasmtime`):** Enforced per-invocation memory caps and CPU fuel limits; zero filesystem access; outbound HTTP restricted to manifest-declared host allowlists with host-injected credentials from `klyro-vault`.
- **Unprivileged Compute:** LXCs default to unprivileged user namespaces; Cloud Hypervisor & QEMU processes run under strict seccomp/cgroupv2 isolation.

---

## 3. Key Technical Risks & Mitigations

| Risk | Mitigation |
| :--- | :--- |
| **Runaway cloud spend / retry loops** | Hard circuit-breaker spend ledger in `klyro-offload-router` evaluated *before* dispatch; default `on_budget_exceeded = "fallback_local"` and mandatory `idle_shutdown_seconds` on all auto-provisioned pools. |
| **Orphaned cloud VMs after local power/WAN loss** | Every ephemeral `klyro-worker` runs a **dead-man's switch watchdog** (self-terminates after missed heartbeats) plus provider-side TTL tags reconciled automatically when `klyrod` boots. |
| **WAN outage stalling tiered block/file storage** | Default `write_back` mode backed by local NVMe WAL journal + pinned-local dataset option; cold-read misses follow bounded timeout/retry semantics (`ublk` recovery mode) instead of hanging host I/O. |
| **WASM plugin crashes or secret exfiltration** | `wasmtime` memory/fuel caps isolate crashes cleanly; host-injected credential middleware restricted to explicit outbound domain allowlists ensures plugins never read raw API keys. |
| **Scope creep across 15+ subsystems** | Strict vertical-slice phasing (see [Workspace & Roadmap](workspace-and-roadmap.md)); Web UI deferred until Phase 5 after core Rust engines are battle-tested via CLI & TOML GitOps. |

---

## Native Auth, Forward-Auth & Optional OIDC + RBAC (`crates/klyro-auth`)

For Web UI and REST API authentication, `klyrod` ships **Klyro Native Auth** built directly into `crates/klyro-auth` with zero external identity daemons required:

- **Built-in Argon2id Local User Store:** `NativeUserStore` persists users and Argon2id password hashes in `/var/lib/klyro/auth/users.json`, manageable via **Settings → Users** in the Web UI or `klyroctl auth` (`status`, `list`, `create-user`, `reset-password`, `delete-user`).
- **Built-in Forward-Auth (`GET /auth/verify`):** Published Caddy routes forward auth checks to `127.0.0.1:8080/auth/verify`, which validates the `klyro_session` cookie and copies `Remote-User`, `Remote-Groups`, and `Remote-Email` headers (redirecting HTML requests to `/` or returning `401` otherwise).
- **Cluster-Shared Stateless Sessions:** `klyrod` signs `HttpOnly`, `SameSite=Lax` (`Secure` on HTTPS) `klyro_session` cookies with an HMAC-SHA256 subkey derived from the cluster `MasterKey`—so sessions stay valid seamlessly across Raft leader failovers.
- **Scoped API Tokens:** Admins can mint `kl_<id>_<secret>` bearer tokens (`POST /v1/tokens`) bound to `viewer`, `operator`, or `admin` roles (only SHA-256 digests are stored and compared in constant time).
- **Optional External OIDC 1.0 + PKCE (S256):** Point `KLYRO_OIDC_ISSUER` at an external IdP (such as Authentik, Keycloak, or Pocket ID) to enable `GET /auth/login` → `/auth/callback` with CSRF `state`, PKCE `code_verifier`, and `/userinfo`, mapping `groups` claims to `klyro-admins` → `Admin`, `klyro-operators` → `Operator`, and `klyro-viewers` → `Viewer` across all `/v1/*` endpoints.
