import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { KeyRound, LogOut, Plus, Trash2 } from "lucide-react";
import { api, type ApiTokenItem } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { auth, isAdmin, logoutUser, tokens } from "../../store";

function roleBadgeClass(role?: string): string {
  if (role === "admin") return "badge badge-accent";
  if (role === "operator") return "badge badge-sage";
  return "badge badge-muted";
}

export function AccessTokensTab() {
  const createOpen = signal(false);
  const newLabel = signal("");
  const newRole = signal("viewer");
  const minted = signal<string | null>(null);
  const mintedLabel = signal("");
  const tokenBusy = signal(false);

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
      mintedLabel.set(label);
      newLabel.set("");
      newRole.set("viewer");
      createOpen.set(false);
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

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Current Session */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Current Session</div>
            <div class="panel-sub">Active control-plane identity and assigned permissions.</div>
          </div>
          <button type="button" class="btn btn-sm" onClick={() => void logoutUser()}>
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
            <span class="kv-val">
              <span class={() => roleBadgeClass(auth()?.user?.role)}>
                {() => auth()?.user?.role ?? "viewer"}
              </span>
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Auth Method</span>
            <span class="kv-val mono">{() => auth()?.user?.auth_method ?? "—"}</span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Groups</span>
            <span class="kv-val">
              <Show
                when={() => (auth()?.user?.groups ?? []).length > 0}
                fallback={<span class="panel-sub">—</span>}
              >
                {() => (
                  <div class="row" style="gap: 4px; flex-wrap: wrap">
                    {(auth()?.user?.groups ?? []).map((g) => (
                      <span class={g === "nexus-admins" ? "badge badge-accent" : "badge badge-muted"}>
                        {g}
                      </span>
                    ))}
                  </div>
                )}
              </Show>
            </span>
          </div>
        </div>
      </section>

      {/* One-time minted token reveal */}
      <Show when={() => minted() !== null}>
        {() => (
          <section
            class="panel"
            style="border-color: rgba(158, 209, 178, 0.4); background: var(--sage-soft)"
          >
            <div class="panel-header">
              <div style="min-width: 0">
                <div style="font-size: 13px; font-weight: 700; color: var(--sage)">
                  {() => `Token '${mintedLabel()}' created — copy it now`}
                </div>
                <div class="panel-sub">
                  For security, this bearer token will not be displayed again.
                </div>
              </div>
              <button type="button" class="btn btn-sm" onClick={() => minted.set(null)}>
                Dismiss
              </button>
            </div>
            <div class="mono" style="word-break: break-all">
              <CopyChip value={minted() ?? ""} />
            </div>
          </section>
        )}
      </Show>

      {/* API Tokens Table */}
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
                    Bearer tokens for nexusctl, Terraform, and CI automation.
                  </div>
                </div>
              </div>
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => createOpen.set(true)}
              >
                <Plus size={12} />
                <span>Create Token</span>
              </button>
            </div>

            <table>
              <thead>
                <tr>
                  <th>Token</th>
                  <th style="width: 140px">Role</th>
                  <th style="width: 80px; text-align: right">Action</th>
                </tr>
              </thead>
              <tbody>
                <For<ApiTokenItem>
                  each={tokens}
                  by={(t) => `${t.id}:${t.label}:${t.role}`}
                  fallback={
                    <tr>
                      <td colSpan={3}>
                        <div class="empty">
                          No API tokens created yet. Click Create Token to mint a scoped bearer
                          token.
                        </div>
                      </td>
                    </tr>
                  }
                >
                  {(t) => (
                    <tr>
                      <td>
                        <div style="font-weight: 700">{t.label}</div>
                        <div class="mono panel-sub">{t.id}</div>
                      </td>
                      <td>
                        <span class={roleBadgeClass(t.role)}>{t.role}</span>
                      </td>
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

      <Modal open={createOpen} onOpenChange={(v) => createOpen.set(v)} size="sm">
        {() => (
          <>
            <div>
              <div class="panel-title">Create Scoped API Token</div>
              <div class="panel-sub">
                Grant programmatic access to nexusctl or automation with a least-privilege role.
              </div>
            </div>
            <form class="dialog-form" onSubmit={(e: Event) => void handleMint(e)}>
              <div class="field">
                <label class="field-label">Token Label</label>
                <input
                  class="input"
                  placeholder="ci-deploy"
                  value={newLabel}
                  onInput={(e: Event) => newLabel.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">RBAC Role</label>
                <select
                  class="input"
                  value={newRole}
                  onChange={(e: Event) => newRole.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="viewer">Viewer (read-only)</option>
                  <option value="operator">Operator (workloads &amp; storage)</option>
                  <option value="admin">Admin (full control plane)</option>
                </select>
              </div>
              <div class="dialog-actions">
                <button type="button" class="btn" onClick={() => createOpen.set(false)}>
                  Cancel
                </button>
                <button type="submit" class="btn btn-primary" disabled={tokenBusy}>
                  {() => (tokenBusy() ? "Creating…" : "Create Token")}
                </button>
              </div>
            </form>
          </>
        )}
      </Modal>
    </div>
  );
}
