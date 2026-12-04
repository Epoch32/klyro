import { For, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { Download, Play, RotateCw, ShieldCheck } from "lucide-react";
import {
  api,
  type ApiTokenItem,
  type HostServiceInfo,
  type PendingPackage,
  type SnapshotItem
} from "../api";
import {
  auth,
  host,
  installHostComponent,
  isAdmin,
  missingComponents,
  refreshCore,
  refreshHost,
  runApplyUpdates,
  runCheckUpdates,
  runRollback,
  secretPaths,
  snapshots,
  tokens,
  updateBusy,
  updateInfo
} from "../store";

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
  // Update channel state
  const channel = signal("stable");
  const mirrorUrl = signal("");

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

  // HTTPS + Authelia SSO bootstrap state
  const ssoDomain = signal("");
  const ssoUser = signal("admin");
  const ssoEmail = signal("");
  const ssoPassword = signal("");
  const ssoBusy = signal(false);

  async function handleServiceAction(name: string, action: "start" | "restart") {
    try {
      const res = await api.controlService(name, action);
      toast.success(res.message);
      await refreshHost();
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} ${name}`);
    }
  }

  async function handleBootstrapSso(e: Event) {
    e.preventDefault();
    const dom = (ssoDomain().trim() || host()?.hostname || "").trim();
    if (!dom || ssoPassword().length < 8) {
      toast.error("Enter a hostname/domain and an admin password (8+ characters)");
      return;
    }
    ssoBusy.set(true);
    try {
      const res = await api.bootstrapSso({
        domain: dom,
        admin_username: ssoUser().trim() || "admin",
        admin_email: ssoEmail().trim(),
        admin_password: ssoPassword()
      });
      ssoPassword.set("");
      toast.success(res.message);
      await refreshHost();
    } catch (err: any) {
      toast.error(err?.message || "Failed to configure HTTPS & Authelia SSO");
    } finally {
      ssoBusy.set(false);
    }
  }

  async function handleSaveChannel(e: Event) {
    e.preventDefault();
    try {
      const res = await api.setUpdateChannel(channel(), mirrorUrl().trim());
      toast.success(`Update channel set to '${res.channel}' (${res.repo_url})`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to switch update channel");
    }
  }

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
        defaultValue="components"
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        items={[
          {
            value: "components",
            label: "Appliance Stack",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="table-shell">
                  <div class="table-bar">
                    <div>
                      <div class="panel-title">Host Runtime &amp; Appliance Software</div>
                      <div class="panel-sub">
                        Cloud Hypervisor, QEMU/KVM, LXC, containerd, Caddy, Authelia, and Avahi mDNS.
                      </div>
                    </div>
                    <div class="row">
                      <button
                        type="button"
                        class="btn btn-sm"
                        onClick={() => void refreshHost()}
                      >
                        Re-scan
                      </button>
                      <Show when={() => isAdmin() && missingComponents().length > 0}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-primary btn-sm"
                            onClick={() => void installHostComponent("all")}
                          >
                            <Download size={13} />
                            <span>Install All Missing</span>
                          </button>
                        )}
                      </Show>
                    </div>
                  </div>
                  <table>
                    <thead>
                      <tr>
                        <th>Component</th>
                        <th>Status</th>
                        <th>Detail</th>
                        <th style="width: 140px" />
                      </tr>
                    </thead>
                    <tbody>
                      <For<HostServiceInfo>
                        each={() => host()?.services ?? []}
                        by={(s) => s.name}
                      >
                        {(s) => {
                          const ready = s.state === "active" || s.state === "available";
                          const isSystemdSvc =
                            s.name === "authelia" ||
                            s.name === "caddy" ||
                            s.name === "avahi-daemon" ||
                            s.name === "containerd";
                          return (
                            <tr>
                              <td>
                                <div style="font-weight: 700">{s.label}</div>
                                <div class="panel-sub mono">{s.name}</div>
                              </td>
                              <td>
                                <span
                                  class={
                                    ready
                                      ? "badge badge-sage"
                                      : s.state === "inactive"
                                        ? "badge badge-peach"
                                        : "badge badge-rose"
                                  }
                                >
                                  <span
                                    class={
                                      ready
                                        ? "dot dot-sage"
                                        : s.state === "inactive"
                                          ? "dot dot-peach"
                                          : "dot dot-rose"
                                    }
                                  />
                                  <span>{s.state}</span>
                                </span>
                              </td>
                              <td class="mono">{s.detail}</td>
                              <td>
                                {s.installable &&
                                (s.state === "missing" ||
                                  (!isSystemdSvc && s.state === "inactive")) &&
                                isAdmin() ? (
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    onClick={() => void installHostComponent(s.name)}
                                  >
                                    <Download size={12} />
                                    <span>{s.state === "missing" ? "Install" : "Install FW"}</span>
                                  </button>
                                ) : isSystemdSvc && s.state === "inactive" && isAdmin() ? (
                                  <button
                                    type="button"
                                    class="btn btn-primary btn-sm"
                                    onClick={() => void handleServiceAction(s.name, "start")}
                                  >
                                    <Play size={12} />
                                    <span>Start</span>
                                  </button>
                                ) : isSystemdSvc && s.state === "active" && isAdmin() ? (
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-sm"
                                    onClick={() => void handleServiceAction(s.name, "restart")}
                                  >
                                    <RotateCw size={12} />
                                    <span>Restart</span>
                                  </button>
                                ) : null}
                              </td>
                            </tr>
                          );
                        }}
                      </For>
                    </tbody>
                  </table>
                </section>

                <Show when={isAdmin}>
                  {() => (
                    <section class="panel">
                      <div class="panel-header">
                        <div class="row" style="gap: 8px">
                          <ShieldCheck size={16} color="#b4a7e8" />
                          <div>
                            <div class="panel-title">HTTPS Reverse Proxy &amp; Authelia SSO</div>
                            <div class="panel-sub">
                              Automatically writes Caddyfile (internal TLS for .local or Let’s Encrypt
                              for public FQDNs), Authelia OIDC + PKCE config, and starts both services.
                            </div>
                          </div>
                        </div>
                      </div>

                      <form class="dialog-form" onSubmit={(e: Event) => void handleBootstrapSso(e)}>
                        <div class="field-row">
                          <div class="field">
                            <label class="field-label">Hostname or Public Domain</label>
                            <input
                              class="input mono"
                              placeholder={() => `${host()?.hostname ?? "nexus"}.local`}
                              value={ssoDomain}
                              onInput={(e: Event) =>
                                ssoDomain.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                          <div class="field">
                            <label class="field-label">Admin Username</label>
                            <input
                              class="input mono"
                              placeholder="admin"
                              value={ssoUser}
                              onInput={(e: Event) =>
                                ssoUser.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                        </div>
                        <div class="field-row">
                          <div class="field">
                            <label class="field-label">Admin Email (optional)</label>
                            <input
                              class="input mono"
                              placeholder="admin@example.com"
                              value={ssoEmail}
                              onInput={(e: Event) =>
                                ssoEmail.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                          <div class="field">
                            <label class="field-label">Admin Password (8+ chars)</label>
                            <input
                              class="input"
                              type="password"
                              placeholder="Hashed with Argon2id on host"
                              value={ssoPassword}
                              onInput={(e: Event) =>
                                ssoPassword.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                        </div>
                        <div class="row" style="justify-content: flex-end">
                          <button type="submit" class="btn btn-primary" disabled={ssoBusy}>
                            {() =>
                              ssoBusy() ? "Configuring & Starting…" : "Configure & Start HTTPS + SSO"
                            }
                          </button>
                        </div>
                      </form>
                    </section>
                  )}
                </Show>
              </div>
            )
          },
          {
            value: "updates",
            label: "System Updates",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="panel">
                  <div class="panel-header">
                    <div>
                      <div class="panel-title">Signed APT Repository</div>
                      <div class="panel-sub mono">
                        {() =>
                          updateInfo()
                            ? `${updateInfo()!.channel} · ${updateInfo()!.repo_url} · snapshots: ${updateInfo()!.snapshot_backend}`
                            : "Check for pending Nexus daemon and Debian security packages."
                        }
                      </div>
                    </div>
                    <div class="row">
                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={updateBusy}
                        onClick={() => void runCheckUpdates()}
                      >
                        Check Updates
                      </button>
                      <Show when={isAdmin}>
                        {() => (
                          <>
                            <button
                              type="button"
                              class="btn"
                              disabled={updateBusy}
                              onClick={() => void runApplyUpdates(true)}
                            >
                              Upgrade Nexus Only
                            </button>
                            <button
                              type="button"
                              class="btn"
                              disabled={updateBusy}
                              onClick={() => void runApplyUpdates(false)}
                            >
                              Full OS Upgrade
                            </button>
                          </>
                        )}
                      </Show>
                    </div>
                  </div>

                  <Show when={isAdmin}>
                    {() => (
                      <form class="row" onSubmit={(e: Event) => void handleSaveChannel(e)}>
                        <select class="select" style="min-width: 150px" bind:value={channel}>
                          <option value="stable">stable</option>
                          <option value="testing">testing</option>
                          <option value="nightly">nightly</option>
                        </select>
                        <input
                          class="input mono"
                          style="flex: 1"
                          placeholder="Optional custom APT mirror URL (e.g. https://updates.example.com/apt)"
                          bind:value={mirrorUrl}
                        />
                        <button type="submit" class="btn btn-sm">
                          Switch Channel
                        </button>
                      </form>
                    )}
                  </Show>

                  <table>
                    <thead>
                      <tr>
                        <th>Package</th>
                        <th>Type</th>
                        <th>Current</th>
                        <th>Candidate</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For<PendingPackage>
                        each={() => updateInfo()?.pending ?? []}
                        by={(p) => p.name}
                        fallback={
                          <tr>
                            <td colSpan={4}>
                              <div class="empty">
                                {() =>
                                  updateInfo()
                                    ? "All packages are up to date."
                                    : "Click Check Updates to inspect pending packages."
                                }
                              </div>
                            </td>
                          </tr>
                        }
                      >
                        {(p) => (
                          <tr>
                            <td class="mono">{p.name}</td>
                            <td>
                              <span
                                class={
                                  p.is_nexus_package
                                    ? "badge badge-accent"
                                    : p.requires_reboot
                                      ? "badge badge-peach"
                                      : "badge badge-muted"
                                }
                              >
                                {p.is_nexus_package ? "nexus" : p.requires_reboot ? "reboot" : "os"}
                              </span>
                            </td>
                            <td class="mono">{p.current_version}</td>
                            <td class="mono">{p.candidate_version}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </section>

                <section class="panel">
                  <div class="panel-header">
                    <div class="panel-title">Pre-Upgrade Root Snapshots</div>
                    <span class="panel-sub mono">zfs / lvm-thin</span>
                  </div>
                  <For<SnapshotItem>
                    each={snapshots}
                    by={(s) => s.id}
                    fallback={<div class="empty">No pre-upgrade snapshots recorded yet.</div>}
                  >
                    {(s) => (
                      <div
                        class="panel-header"
                        style="padding: 10px 0; border-bottom: 1px solid var(--border)"
                      >
                        <div>
                          <div class="mono">{s.id}</div>
                          <div class="panel-sub">{`${s.backend} · ${s.created}`}</div>
                        </div>
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-danger btn-sm"
                              onClick={() => void runRollback(s.id)}
                            >
                              Rollback
                            </button>
                          )}
                        </Show>
                      </div>
                    )}
                  </For>
                </section>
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
