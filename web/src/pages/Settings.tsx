import { For, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { KeyRound, LogOut, Shield, Trash2 } from "lucide-react";
import { api, type ApiTokenItem } from "../api";
import { askConfirm } from "../components/ConfirmDialog";
import { CopyChip } from "../components/CopyChip";
import { auth, isAdmin, logoutUser, refreshCore, secretPaths, tokens } from "../store";
import { createUrlTab } from "../utils/urlTab";
import { ApplianceStackTab } from "./settings/ApplianceStackTab";
import { AutheliaTab } from "./settings/AutheliaTab";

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
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("appliance", [
    "appliance",
    "sso",
    "access",
    "vault",
    "manifests"
  ]);

  // API Tokens state
  const newLabel = signal("");
  const newRole = signal("viewer");
  const minted = signal<string | null>(null);
  const tokenBusy = signal(false);

  // Vault Secrets state
  const secretPath = signal("");
  const secretValue = signal("");
  const secretBusy = signal(false);

  // Manifest GitOps Apply state
  const manifestName = signal("workloads.toml");
  const manifestToml = signal(SAMPLE_MANIFEST);
  const manifestBusy = signal(false);
  const manifestDiagnostics = signal<
    { severity: string; file: string; subject: string; message: string }[]
  >([]);

  async function handleMint(e: Event) {
    e.preventDefault();
    const label = newLabel().trim();
    if (!label) {
      toast.error("Enter a label for the API token");
      return;
    }
    tokenBusy.set(true);
    try {
      const res = await api.createToken(label, newRole());
      minted.set(res.token);
      newLabel.set("");
      const list = await api.listTokens();
      tokens.set(list.tokens);
      toast.success(`Created API token '${label}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create API token");
    } finally {
      tokenBusy.set(false);
    }
  }

  async function handleRevoke(t: ApiTokenItem) {
    const ok = await askConfirm({
      title: `Revoke API token '${t.label}'?`,
      description: "Any CLI or automation using this bearer token will immediately lose access.",
      confirmLabel: "Revoke Token",
      danger: true
    });
    if (!ok) return;
    try {
      await api.revokeToken(t.id);
      const list = await api.listTokens();
      tokens.set(list.tokens);
      toast.info(`Revoked token '${t.label}'`);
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
    secretBusy.set(true);
    try {
      const res = await api.putSecret(p, v);
      secretPath.set("");
      secretValue.set("");
      const list = await api.listSecrets();
      secretPaths.set(list.paths);
      toast.success(`Sealed ${res.vault_uri} at Raft index #${res.raft_index}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to store secret");
    } finally {
      secretBusy.set(false);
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
    manifestBusy.set(true);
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
    } finally {
      manifestBusy.set(false);
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Settings</h1>
          <p class="page-subtitle">
            Control-plane runtimes, HTTPS &amp; SSO bootstrap, API access, encrypted Vault secrets, and GitOps manifests.
          </p>
        </div>
      </header>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "appliance",
            label: "Appliance Stack",
            content: () => <ApplianceStackTab />
          },
          {
            value: "sso",
            label: "Identity & SSO",
            content: () => <AutheliaTab />
          },
          {
            value: "access",
            label: "Access & Tokens",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="panel">
                  <div class="panel-header">
                    <div>
                      <div class="panel-title">Current Session</div>
                      <div class="panel-sub">Active control-plane identity and RBAC permissions.</div>
                    </div>
                    <button
                      type="button"
                      class="btn btn-sm"
                      onClick={() => void logoutUser()}
                    >
                      <LogOut size={13} />
                      <span>Sign Out</span>
                    </button>
                  </div>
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
                    <section class="table-shell">
                      <div class="table-bar">
                        <div class="row" style="gap: 8px">
                          <KeyRound size={15} color="#b4a7e8" />
                          <div>
                            <div class="panel-title">Scoped API Tokens</div>
                            <div class="panel-sub">
                              Bearer tokens for `nexusctl`, Terraform, and automation pipelines.
                            </div>
                          </div>
                        </div>
                        <form class="row" style="gap: 8px" onSubmit={(e: Event) => void handleMint(e)}>
                          <input
                            class="input"
                            style="width: 210px"
                            placeholder="Token label (e.g. ci-deploy)"
                            value={newLabel}
                            onInput={(e: Event) =>
                              newLabel.set((e.target as HTMLInputElement).value)
                            }
                          />
                          <select
                            class="input"
                            style="width: 120px"
                            value={newRole}
                            onChange={(e: Event) =>
                              newRole.set((e.target as HTMLSelectElement).value)
                            }
                          >
                            <option value="viewer">viewer</option>
                            <option value="operator">operator</option>
                            <option value="admin">admin</option>
                          </select>
                          <button type="submit" class="btn btn-primary btn-sm" disabled={tokenBusy}>
                            Create Token
                          </button>
                        </form>
                      </div>

                      <Show when={() => minted() !== null}>
                        {() => (
                          <div
                            class="panel-header"
                            style="margin: 14px 18px; padding: 12px 16px; border-radius: 10px; background: var(--sage-soft); border: 1px solid rgba(158, 209, 178, 0.32)"
                          >
                            <div style="min-width: 0">
                              <div style="font-size: 12px; font-weight: 700; color: var(--sage)">
                                Copy this token now — it will not be shown again
                              </div>
                              <div class="mono" style="margin-top: 4px; word-break: break-all">
                                <CopyChip value={minted() ?? ""} />
                              </div>
                            </div>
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
                            <th>Token ID</th>
                            <th style="width: 90px; text-align: right">Action</th>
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
                                <td style="font-weight: 700">{t.label}</td>
                                <td>
                                  <span class="badge badge-accent">{t.role}</span>
                                </td>
                                <td class="mono panel-sub">{t.id}</td>
                                <td style="text-align: right">
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-icon"
                                    style="color: var(--rose)"
                                    title={`Revoke ${t.label}`}
                                    onClick={() => void handleRevoke(t)}
                                  >
                                    <Trash2 size={14} />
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
              </div>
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
                  <div style="display: flex; flex-direction: column; gap: 18px">
                    <section class="panel">
                      <div class="panel-header">
                        <div class="row" style="gap: 8px">
                          <Shield size={15} color="#b4a7e8" />
                          <div>
                            <div class="panel-title">Seal Encrypted Secret</div>
                            <div class="panel-sub">
                              Envelope-encrypted with AES-256-GCM and replicated across Raft. Values
                              are write-only through the UI.
                            </div>
                          </div>
                        </div>
                      </div>
                      <form class="row" style="gap: 10px" onSubmit={(e: Event) => void handlePutSecret(e)}>
                        <input
                          class="input mono"
                          style="width: 280px"
                          placeholder="providers/cloudflare_r2"
                          value={secretPath}
                          onInput={(e: Event) =>
                            secretPath.set((e.target as HTMLInputElement).value)
                          }
                        />
                        <input
                          class="input mono"
                          type="password"
                          style="flex: 1; min-width: 240px"
                          placeholder="Secret value or JSON credential payload"
                          value={secretValue}
                          onInput={(e: Event) =>
                            secretValue.set((e.target as HTMLInputElement).value)
                          }
                        />
                        <button type="submit" class="btn btn-primary" disabled={secretBusy}>
                          Seal Secret
                        </button>
                      </form>
                    </section>

                    <section class="table-shell">
                      <div class="table-bar">
                        <span class="panel-title">Stored Vault Keys</span>
                        <span class="panel-sub mono">{() => `${secretPaths().length} secret(s)`}</span>
                      </div>
                      <table>
                        <thead>
                          <tr>
                            <th>Vault URI</th>
                            <th style="width: 90px; text-align: right">Action</th>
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
                                <td class="mono">
                                  <CopyChip value={`vault://${p}`} />
                                </td>
                                <td style="text-align: right">
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-icon"
                                    style="color: var(--rose)"
                                    title={`Delete vault://${p}`}
                                    onClick={() => void handleDeleteSecret(p)}
                                  >
                                    <Trash2 size={14} />
                                  </button>
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </section>
                  </div>
                )}
              </Show>
            )
          },
          {
            value: "manifests",
            label: "Manifests",
            content: () => (
              <Show
                when={isAdmin}
                fallback={
                  <section class="panel">
                    <div class="panel-title">Declarative TOML Manifests</div>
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
                          Schema-validated with `nexus-core` before committing atomically to Raft.
                        </div>
                      </div>
                      <input
                        class="input mono"
                        style="width: 220px"
                        value={manifestName}
                        onInput={(e: Event) =>
                          manifestName.set((e.target as HTMLInputElement).value)
                        }
                      />
                    </div>
                    <textarea
                      class="textarea mono"
                      style="min-height: 260px"
                      value={manifestToml}
                      onInput={(e: Event) =>
                        manifestToml.set((e.target as HTMLTextAreaElement).value)
                      }
                    />
                    <div class="row" style="justify-content: flex-end">
                      <button
                        type="button"
                        class="btn"
                        disabled={manifestBusy}
                        onClick={() => void handleManifestApply(true)}
                      >
                        Validate (Dry Run)
                      </button>
                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={manifestBusy}
                        onClick={() => void handleManifestApply(false)}
                      >
                        Apply to Cluster
                      </button>
                    </div>
                    <Show when={() => manifestDiagnostics().length > 0}>
                      {() => (
                        <pre class="log-viewer mono">
                          {() =>
                            manifestDiagnostics()
                              .map(
                                (d) =>
                                  `[${d.severity.toUpperCase()}] ${d.file} (${d.subject}): ${d.message}`
                              )
                              .join("\n")
                          }
                        </pre>
                      )}
                    </Show>
                  </section>
                )}
              </Show>
            )
          }
        ]}
      />
    </>
  );
}
