import { For, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { api, type ApiTokenItem } from "../api";
import { askConfirm } from "../components/ConfirmDialog";
import { auth, isAdmin, refreshCore, secretPaths, tokens } from "../store";
import { createUrlTab } from "../utils/urlTab";
import { ApplianceStackTab } from "./settings/ApplianceStackTab";
import { UpdatesTab } from "./settings/UpdatesTab";

const SAMPLE_MANIFEST = `schema_version = "v1"

[workload.demo_app]
kind = "oci"
image = "nginx:alpine"
network = "sdn.default"
dns_name = "demo.app.nexus"

[workload.demo_app.resources]
vcpus = 1
memory = "512MiB"
`;

export function SettingsPage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("components", [
    "components",
    "updates",
    "vault",
    "manifests",
    "tokens",
    "session"
  ]);
  // API Tokens state
  const newLabel = signal("");
  const newRole = signal("viewer");
  const minted = signal<string | null>(null);

  // Vault Secrets state
  const secretPath = signal("");
  const secretValue = signal("");

  // Manifest GitOps Apply state
  const manifestName = signal("workloads.toml");
  const manifestToml = signal(SAMPLE_MANIFEST);
  const manifestDiagnostics = signal<
    { severity: string; file: string; subject: string; message: string }[]
  >([]);


  async function handleMint(e: Event) {
    e.preventDefault();
    const label = newLabel().trim();
    if (!label) return;
    try {
      const res = await api.createToken(label, newRole());
      minted.set(res.token);
      newLabel.set("");
      const list = await api.listTokens();
      tokens.set(list.tokens);
      toast.success(`Created API token '${label}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create API token");
    }
  }

  async function handleRevoke(id: string) {
    const ok = await askConfirm({
      title: `Revoke API token '${id}'?`,
      description: "Any CLI or automation using this bearer token will immediately lose access.",
      confirmLabel: "Revoke Token",
      danger: true
    });
    if (!ok) return;
    try {
      await api.revokeToken(id);
      const list = await api.listTokens();
      tokens.set(list.tokens);
      toast.info(`Revoked token ${id}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to revoke token");
    }
  }

  async function handlePutSecret(e: Event) {
    e.preventDefault();
    const p = secretPath().trim();
    const v = secretValue();
    if (!p || !v) {
      toast.error("Secret path and value are required");
      return;
    }
    try {
      const res = await api.putSecret(p, v);
      secretPath.set("");
      secretValue.set("");
      const list = await api.listSecrets();
      secretPaths.set(list.paths);
      toast.success(`Sealed ${res.vault_uri} at Raft index #${res.raft_index}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to store secret");
    }
  }

  async function handleDeleteSecret(path: string) {
    const ok = await askConfirm({
      title: `Delete secret 'vault://${path}'?`,
      description:
        "This permanently removes the encrypted secret from the Raft Vault. Cloud providers referencing it will stop authenticating.",
      confirmLabel: "Delete Secret",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteSecret(path);
      const list = await api.listSecrets();
      secretPaths.set(list.paths);
      toast.info(`Deleted vault://${path}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete secret");
    }
  }

  async function handleManifestApply(dryRun: boolean) {
    try {
      const res = await api.applyManifests(
        [{ path: manifestName().trim() || "manifest.toml", toml_content: manifestToml() }],
        dryRun
      );
      manifestDiagnostics.set(res.diagnostics || []);
      if (!res.ok) {
        toast.error("Validation failed — inspect diagnostics below");
      } else if (dryRun) {
        toast.success("Schema & cross-file validation passed (dry run)");
      } else {
        await refreshCore();
        toast.success(`Applied manifest atomically at Raft index #${res.raft_index ?? 0}`);
      }
    } catch (err: any) {
      toast.error(err?.message || "Manifest apply failed");
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Settings</h1>
          <p class="page-subtitle">
            Live OS updates, encrypted Vault secrets, TOML GitOps apply, and API access control.
          </p>
        </div>
      </header>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        items={[
          {
            value: "components",
            label: "Appliance Stack",
            content: () => (
              <ApplianceStackTab />
            )
          },
          {
            value: "updates",
            label: "System Updates",
            content: () => (
              <UpdatesTab />
            )
          },
          {
            value: "vault",
            label: "Vault Secrets",
            content: () => (
              <Show
                when={isAdmin}
                fallback={
                  <section class="panel">
                    <div class="panel-title">Encrypted Vault Secrets</div>
                    <p class="panel-sub">Admin role is required to manage Vault secrets.</p>
                  </section>
                }
              >
                {() => (
                  <section class="panel">
                    <div>
                      <div class="panel-title">Store Encrypted Secret</div>
                      <div class="panel-sub">
                        Sealed with AES-256-GCM envelope encryption and replicated across Raft.
                        Values are never readable back through the UI.
                      </div>
                    </div>
                    <form class="row" onSubmit={(e: Event) => void handlePutSecret(e)}>
                      <input
                        class="input mono"
                        placeholder="providers/cloudflare_r2"
                        bind:value={secretPath}
                      />
                      <input
                        class="input mono"
                        type="password"
                        style="flex: 1"
                        placeholder="Secret value or JSON credential payload"
                        bind:value={secretValue}
                      />
                      <button type="submit" class="btn btn-primary">
                        Seal Secret
                      </button>
                    </form>

                    <table>
                      <thead>
                        <tr>
                          <th>Vault URI</th>
                          <th style="width: 100px" />
                        </tr>
                      </thead>
                      <tbody>
                        <For<string>
                          each={secretPaths}
                          by={(p) => p}
                          fallback={
                            <tr>
                              <td colSpan={2}>
                                <div class="empty">No secrets stored in Nexus Vault yet.</div>
                              </td>
                            </tr>
                          }
                        >
                          {(p) => (
                            <tr>
                              <td class="mono">{`vault://${p}`}</td>
                              <td>
                                <button
                                  type="button"
                                  class="btn btn-danger btn-sm"
                                  onClick={() => void handleDeleteSecret(p)}
                                >
                                  Delete
                                </button>
                              </td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </section>
                )}
              </Show>
            )
          },
          {
            value: "manifests",
            label: "TOML Apply",
            content: () => (
              <Show
                when={isAdmin}
                fallback={
                  <section class="panel">
                    <div class="panel-title">Declarative TOML Apply</div>
                    <p class="panel-sub">Admin role is required to apply manifests to Raft.</p>
                  </section>
                }
              >
                {() => (
                  <section class="panel">
                    <div class="panel-header">
                      <div>
                        <div class="panel-title">Declarative TOML Manifest Apply</div>
                        <div class="panel-sub">
                          Schema-validated with nexus-core before committing atomically to Raft.
                        </div>
                      </div>
                      <input
                        class="input mono"
                        style="min-width: 180px"
                        bind:value={manifestName}
                      />
                    </div>
                    <textarea
                      class="textarea"
                      style="min-height: 240px"
                      value={manifestToml}
                      onInput={(e: Event) =>
                        manifestToml.set((e.target as HTMLTextAreaElement).value)
                      }
                    />
                    <div class="row" style="justify-content: flex-end">
                      <button
                        type="button"
                        class="btn"
                        onClick={() => void handleManifestApply(true)}
                      >
                        Validate (Dry Run)
                      </button>
                      <button
                        type="button"
                        class="btn btn-primary"
                        onClick={() => void handleManifestApply(false)}
                      >
                        Apply to Cluster
                      </button>
                    </div>
                    <Show when={() => manifestDiagnostics().length > 0}>
                      {() => (
                        <div class="terminal">
                          {() =>
                            manifestDiagnostics()
                              .map(
                                (d) =>
                                  `[${d.severity.toUpperCase()}] ${d.file} (${d.subject}): ${d.message}`
                              )
                              .join("\n")
                          }
                        </div>
                      )}
                    </Show>
                  </section>
                )}
              </Show>
            )
          },
          {
            value: "tokens",
            label: "API Tokens",
            content: () => (
              <Show
                when={isAdmin}
                fallback={
                  <section class="panel">
                    <div class="panel-title">Scoped API Tokens</div>
                    <p class="panel-sub">
                      Administrator permissions are required to mint or revoke API tokens.
                    </p>
                  </section>
                }
              >
                {() => (
                  <section class="panel">
                    <div class="panel-title">Mint Scoped API Token</div>
                    <form class="row" onSubmit={(e: Event) => void handleMint(e)}>
                      <input
                        class="input"
                        placeholder="Token label (e.g. terraform-ci)"
                        bind:value={newLabel}
                      />
                      <select class="select" bind:value={newRole}>
                        <option value="viewer">viewer</option>
                        <option value="operator">operator</option>
                        <option value="admin">admin</option>
                      </select>
                      <button type="submit" class="btn btn-primary">
                        Create Token
                      </button>
                    </form>

                    <Show when={() => minted() !== null}>
                      {() => (
                        <div
                          class="panel-header"
                          style="padding: 12px 16px; border-radius: 12px; background: var(--sage-soft); border: 1px solid rgba(158, 209, 178, 0.32)"
                        >
                          <span class="mono" style="color: var(--sage)">
                            {() => minted() ?? ""}
                          </span>
                          <button
                            type="button"
                            class="btn btn-sm"
                            onClick={() => minted.set(null)}
                          >
                            Dismiss
                          </button>
                        </div>
                      )}
                    </Show>

                    <table>
                      <thead>
                        <tr>
                          <th>Label</th>
                          <th>Role</th>
                          <th>ID</th>
                          <th style="width: 100px" />
                        </tr>
                      </thead>
                      <tbody>
                        <For<ApiTokenItem>
                          each={tokens}
                          by={(t) => t.id}
                          fallback={
                            <tr>
                              <td colSpan={4}>
                                <div class="empty">No API tokens created yet.</div>
                              </td>
                            </tr>
                          }
                        >
                          {(t) => (
                            <tr>
                              <td>{t.label}</td>
                              <td>
                                <span class="badge badge-accent">{t.role}</span>
                              </td>
                              <td class="mono">{t.id}</td>
                              <td>
                                <button
                                  type="button"
                                  class="btn btn-danger btn-sm"
                                  onClick={() => void handleRevoke(t.id)}
                                >
                                  Revoke
                                </button>
                              </td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </section>
                )}
              </Show>
            )
          },
          {
            value: "session",
            label: "Session",
            content: () => (
              <section class="panel">
                <div class="kv-grid">
                  <div class="kv-item">
                    <span class="kv-key">Signed-In User</span>
                    <span class="kv-val mono">{() => auth()?.user?.username ?? "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">RBAC Role</span>
                    <span class="kv-val mono">{() => auth()?.user?.role ?? "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Auth Method</span>
                    <span class="kv-val mono">{() => auth()?.user?.auth_method ?? "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">OIDC Groups</span>
                    <span class="kv-val mono">
                      {() => (auth()?.user?.groups ?? []).join(", ") || "—"}
                    </span>
                  </div>
                </div>
              </section>
            )
          }
        ]}
      />
    </>
  );
}
