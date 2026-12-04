# Nexus — Extensibility & Schema Architecture

> Part of the [Nexus Architecture Overview](../ARCHITECTURE.md).  
> Schemas: [`schemas/`](../../schemas/) | WIT Contract: [`wit/nexus-offload.wit`](../../wit/nexus-offload.wit) | Editor Config: [`taplo.toml`](../../taplo.toml)

Nexus separates **declarative configuration** from **custom provider/routing logic** across three extension tiers while preserving a strict Rust-first schema pipeline for effortless IDE authoring.

---

## 1. Tiered Extensibility Model

| Tier | Mechanism | Best For | Isolation / Overhead |
| :--- | :--- | :--- | :--- |
| **Tier 1: Declarative TOML** | Zero-code manifests (`providers.toml`, `offloads.toml`, `workloads/*.toml`) | Standard S3-compatible storage, `nexus-worker` nodes, HTTP Edge routes, standard spillover/tiering policies | Native Rust engine speed; zero plugin runtime |
| **Tier 2: WASM / WASI Components** | Sandboxed `.wasm` modules implementing [`wit/nexus-offload.wit`](../../wit/nexus-offload.wit) inside `wasmtime` | Custom cloud APIs (RunPod, Modal, Cloudflare Stream, Hetzner), custom request signing, custom routing/cost heuristics | Memory/CPU-fuel sandboxed; hot-reloadable; domain-allowlisted HTTP only |
| **Tier 3: Out-of-Process gRPC / OCI Drivers** | Unix domain socket (`/run/nexus/drivers/<name>.sock`) Protobuf/gRPC sidecars | Heavy native SDKs, raw Linux syscalls, proprietary GPU/storage tooling | OS process / OCI container boundary; escape hatch for non-WASM ecosystems |

---

## 2. WASM Component Model (`wit/nexus-offload.wit`)

Tier 2 plugins implement one or more interfaces defined in [`wit/nexus-offload.wit`](../../wit/nexus-offload.wit):
- **`plugin-meta`:** Exposes plugin metadata and `config-schema() -> string` (returns a JSON Schema describing the plugin's custom TOML configuration keys).
- **`policy-plugin`:** Custom routing and budget decision logic receiving `request-context` and `metric-snapshot`.
- **`serverless-adapter`:** Translates offload operations into cloud/serverless HTTP invocations and estimates cost (`estimate-cost-usd`).
- **`cloud-provisioner`:** Spawns, health-checks, and terminates ephemeral `nexus-worker` instances for scale-to-zero cloud bursting.

### Plugin Security Boundary
WASM components **never** receive raw credentials or master vault keys. Instead, manifests pass opaque handles (e.g., `vault://providers/runpod`), and `nexusd`'s `wasi:http` host implementation injects authentication headers only on requests matching the plugin's manifest-declared outbound domain allowlist.

---

## 3. Schema Strategy & IDE Tooling

TOML is Nexus's primary human-authored configuration format (with JSON and YAML accepted at the gRPC/REST API and `nexusctl` CLI for Docker/Kubernetes interoperability).

### 3.1 Rust-First Single Source of Truth (`serde` + `schemars`)
1. Every manifest struct lives once in `crates/nexus-core/src/schema/` annotated with:
   - `#[derive(Serialize, Deserialize, JsonSchema)]`
   - `#[serde(deny_unknown_fields)]` (on strict core blocks so typos produce immediate red squiggles)
   - Rust doc comments (`///`) that flow directly into JSON Schema `description` fields for IDE hover docs.
2. Domain values use strongly-typed Rust newtypes with regex-constrained JSON Schemas:
   - `ByteSize` — e.g. `"250GiB"`, `"60GiB"`, `"4MiB"`
   - `Duration` — e.g. `"300s"`, `"5m"`, `"24h"`
   - `VaultUri` — e.g. `"vault://providers/cloudflare_r2"`
   - `DriverUri` — e.g. `"wasm://drivers/runpod-provisioner.wasm"`, `"grpc:///run/nexus/drivers/custom.sock"`
   - `PolicyExpr` — e.g. `"local.gpu.util > 80% || local.gpu.sessions >= 3"`
3. Generating schemas directly from Rust guarantees **zero drift** between runtime TOML parsing, OpenAPI/REST docs, `nexusctl validate`, and editor autocomplete.

### 3.2 Dynamic Plugin Schema Merging (`nexusctl schema sync`)
Because third-party WASM and gRPC providers introduce provider-specific TOML options (such as `gpu_class` or `zone_id`):
1. Each installed plugin exports its config JSON Schema via `plugin-meta::config-schema` (or gRPC `GetConfigSchema`).
2. Running **`nexusctl schema sync`** (automatically triggered on plugin install/upgrade) merges the core Nexus schemas with all installed plugin schemas into `.nexus/schemas/`.
3. Editors automatically gain live autocomplete and type checking for third-party plugin configuration blocks.

### 3.3 VS Code & Multi-Editor Integration (Taplo)
VS Code supports JSON Schemas for TOML natively via the **Even Better TOML** extension (`tamasfe.even-better-toml`, backed by **Taplo**). Zed, Neovim, Helix, and JetBrains IDEs use the exact same schemas.

Schemas attach in three ways:
1. **Workspace-wide (`taplo.toml`):** Included at repository root ([`taplo.toml`](../../taplo.toml)) mapping `**/providers.toml`, `**/offloads.toml`, and `**/workloads/*.toml` automatically.
2. **Per-file directive (zero workspace setup):**
   ```toml
   #:schema ./schemas/offloads.schema.json
   ```
3. **Public SchemaStore:** Once released, registering `*.nexus.toml` on `schemastore.org` provides automatic zero-config IDE support globally.

### 3.4 Two-Layer Validation

| Layer | Execution Point | What It Catches |
| :--- | :--- | :--- |
| **Layer 1: Static Structural Schema** (JSON Schema via Taplo) | Live in VS Code / IDE as you type | Unknown keys, wrong types, invalid enum variants, missing required fields, bad `ByteSize`/`Duration`/`VaultUri` formats, inline hover docs |
| **Layer 2: Semantic Cross-File Validator** (`nexusctl validate` / `nexusd`) | CLI, GitOps pre-commit, and API apply | Broken cross-file refs (`provider.cloudflare_r2` missing), invalid `spillover_when` expressions, missing Vault secrets, port/DNS/IP collisions, budget sanity checks |

> **Future Enhancement:** Expose the Rust semantic validator as a lightweight `nexusctl lsp` subcommand for live cross-file squiggles and `PolicyExpr` autocomplete inside VS Code.
