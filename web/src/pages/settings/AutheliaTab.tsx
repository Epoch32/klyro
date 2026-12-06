import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Download,
  ExternalLink,
  KeyRound,
  Plus,
  RefreshCw,
  RotateCw,
  ShieldCheck,
  SlidersHorizontal,
  Trash2
} from "lucide-react";
import {
  api,
  type AutheliaOidcClientView,
  type AutheliaSnapshot,
  type LldapGroupView,
  type LldapUserView
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { installHostComponent, isAdmin, taskDrawerOpen } from "../../store";
import { EnableLldapModal, OidcClientModal, UserEditorModal } from "./AutheliaModals";
import { AutheliaPolicyCard } from "./AutheliaPolicyCard";

export function AutheliaTab() {
  const snap = signal<AutheliaSnapshot | null>(null);
  const loading = signal(true);

  const lldapModalOpen = signal(false);
  const userModalOpen = signal(false);
  const editingUser = signal<LldapUserView | null>(null);
  const oidcModalOpen = signal(false);
  const newGroupName = signal("");

  async function refresh() {
    loading.set(true);
    try {
      snap.set(await api.getAuthelia());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load Authelia SSO state");
    } finally {
      loading.set(false);
    }
  }

  async function restartAuthelia() {
    try {
      const res = await api.controlService("authelia", "restart");
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to restart Authelia");
    }
  }

  async function handleAddGroup(e: Event) {
    e.preventDefault();
    const name = newGroupName().trim();
    if (!name) return;
    try {
      await api.createLldapGroup(name);
      newGroupName.set("");
      await refresh();
      toast.success(`Created group '${name}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create group");
    }
  }

  async function handleDeleteGroup(g: LldapGroupView) {
    const ok = await askConfirm({
      title: `Delete group '${g.display_name}'?`,
      description: "Removes this group from LLDAP directory.",
      confirmLabel: "Delete Group",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteLldapGroup(g.id);
      await refresh();
      toast.info(`Deleted group '${g.display_name}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete group");
    }
  }

  async function handleDeleteUser(u: LldapUserView) {
    const ok = await askConfirm({
      title: `Delete SSO user '${u.id}'?`,
      description: "Permanently deletes this account from LLDAP.",
      confirmLabel: "Delete User",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteLldapUser(u.id);
      await refresh();
      toast.info(`Deleted user '${u.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete user");
    }
  }

  async function handleDeleteOidc(c: AutheliaOidcClientView) {
    const ok = await askConfirm({
      title: `Remove OIDC app '${c.client_id}'?`,
      description: "Removes this client from Authelia and reloads the SSO service.",
      confirmLabel: "Remove Client",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteOidcClient(c.client_id);
      await refresh();
      toast.info(`Removed OIDC client '${c.client_id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove OIDC client");
    }
  }

  async function handleClearNotification() {
    try {
      await api.clearAutheliaNotification();
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to clear notification");
    }
  }

  void refresh();

  return (
    <Show
      when={isAdmin}
      fallback={
        <section class="panel">
          <div class="panel-title">Identity &amp; SSO</div>
          <p class="panel-sub">Administrator permissions are required to manage Authelia &amp; LLDAP.</p>
        </section>
      }
    >
      {() => (
        <div style="display: flex; flex-direction: column; gap: 18px">
          {/* Status & Endpoints Summary */}
          <section class="panel">
            <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
              <div class="row" style="gap: 8px">
                <ShieldCheck size={16} color="#b4a7e8" />
                <div>
                  <div class="panel-title">Authelia SSO &amp; LLDAP Directory</div>
                  <div class="panel-sub">
                    Centralized OpenID Connect provider, 2FA/Passkey portal, and transactional LDAP
                    user directory.
                  </div>
                </div>
              </div>
              <div class="row" style="gap: 6px">
                <Show when={() => Boolean(snap()?.portal_url)}>
                  {() => (
                    <a
                      href={snap()!.portal_url}
                      target="_blank"
                      rel="noopener noreferrer"
                      class="btn btn-sm"
                    >
                      <ExternalLink size={12} />
                      <span>Open SSO Portal</span>
                    </a>
                  )}
                </Show>
                <button type="button" class="btn btn-sm" onClick={() => void restartAuthelia()}>
                  <RotateCw size={12} />
                  <span>Restart Authelia</span>
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={loading}
                  onClick={() => void refresh()}
                >
                  <RefreshCw size={12} />
                </button>
              </div>
            </div>

            <div class="kv-grid">
              <div class="kv-item">
                <span class="kv-key">Authelia Service</span>
                <span class="kv-val">
                  <span
                    class={() =>
                      snap()?.authelia_active ? "badge badge-sage" : "badge badge-rose"
                    }
                  >
                    <span
                      class={() => (snap()?.authelia_active ? "dot dot-sage" : "dot dot-rose")}
                    />
                    <span>{() => (snap()?.authelia_active ? "Running" : "Stopped")}</span>
                  </span>
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">LLDAP Directory</span>
                <span class="kv-val">
                  <span
                    class={() =>
                      snap()?.lldap_active && snap()?.lldap_configured
                        ? "badge badge-sage"
                        : "badge badge-peach"
                    }
                  >
                    <span
                      class={() =>
                        snap()?.lldap_active && snap()?.lldap_configured
                          ? "dot dot-sage"
                          : "dot dot-peach"
                      }
                    />
                    <span>
                      {() =>
                        snap()?.lldap_active && snap()?.lldap_configured
                          ? "Connected"
                          : snap()?.lldap_installed
                            ? "Not Connected"
                            : "Not Installed"
                      }
                    </span>
                  </span>
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">OIDC Discovery URL</span>
                <span class="kv-val mono">
                  {() =>
                    snap()?.discovery_url ? <CopyChip value={snap()!.discovery_url} /> : "—"
                  }
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">LDAP Base DN</span>
                <span class="kv-val mono">
                  {() =>
                    snap()?.ldap_base_dn ? <CopyChip value={snap()!.ldap_base_dn!} /> : "—"
                  }
                </span>
              </div>
            </div>
          </section>

          {/* One-Click LLDAP Install / Connect Banner */}
          <Show
            when={() => !loading() && snap() !== null && (!snap()!.lldap_installed || !snap()!.lldap_configured)}
          >
            {() => (
              <section
                class="panel"
                style="border-color: var(--peach); display: flex; flex-direction: row; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap"
              >
                <div class="row" style="gap: 10px">
                  <AlertTriangle size={16} color="#e8c49e" />
                  <div>
                    <div class="panel-title">
                      {() =>
                        !snap()!.lldap_installed
                          ? "Install LLDAP User Directory"
                          : "Connect Authelia to LLDAP Directory"
                      }
                    </div>
                    <div class="panel-sub">
                      Manage SSO users, RBAC groups, and password resets transactionally via LLDAP’s
                      GraphQL API instead of editing YAML files.
                    </div>
                  </div>
                </div>
                {!snap()!.lldap_installed ? (
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={() => {
                      void installHostComponent("lldap");
                      taskDrawerOpen.set(true);
                    }}
                  >
                    <Download size={12} />
                    <span>Install LLDAP</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={() => lldapModalOpen.set(true)}
                  >
                    <ShieldCheck size={12} />
                    <span>Enable &amp; Connect LLDAP</span>
                  </button>
                )}
              </section>
            )}
          </Show>

          {/* Filesystem 2FA / Password Reset Notification Viewer */}
          <Show when={() => Boolean(snap()?.latest_notification)}>
            {() => (
              <section class="panel" style="border-color: var(--accent)">
                <div class="panel-header">
                  <div>
                    <div class="panel-title">Latest Authelia Verification Notice (No-SMTP Mode)</div>
                    <div class="panel-sub">
                      Captured from /var/lib/authelia/notification.txt for instant TOTP / Passkey
                      enrollment.
                    </div>
                  </div>
                  <button
                    type="button"
                    class="btn btn-sm"
                    onClick={() => void handleClearNotification()}
                  >
                    Clear
                  </button>
                </div>
                <pre class="log-viewer mono" style="max-height: 160px">
                  {() => snap()?.latest_notification ?? ""}
                </pre>
              </section>
            )}
          </Show>

          {/* Users & Groups Directory (LLDAP) */}
          <Show when={() => Boolean(snap()?.lldap_configured)}>
            {() => (
              <section class="table-shell">
                <div class="table-bar">
                  <div>
                    <div class="panel-title">Directory Users &amp; Groups (LLDAP)</div>
                    <div class="panel-sub">
                      Groups nexus-admins, nexus-operators, and nexus-viewers map directly to Nexus RBAC.
                    </div>
                  </div>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={() => {
                      editingUser.set(null);
                      userModalOpen.set(true);
                    }}
                  >
                    <Plus size={12} />
                    <span>Add User</span>
                  </button>
                </div>

                <table>
                  <thead>
                    <tr>
                      <th>User</th>
                      <th>Email</th>
                      <th>Groups</th>
                      <th style="width: 130px; text-align: right">Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For<LldapUserView>
                      each={() => snap()?.users ?? []}
                      by={(u) => `${u.id}:${u.display_name}:${u.email}:${u.groups.join(",")}`}
                      fallback={
                        <tr>
                          <td colSpan={4}>
                            <div class="empty">
                              {() =>
                                snap()?.directory_error
                                  ? `Directory error: ${snap()!.directory_error}`
                                  : "No directory users found."
                              }
                            </div>
                          </td>
                        </tr>
                      }
                    >
                      {(u) => (
                        <tr>
                          <td>
                            <div style="font-weight: 700">{u.display_name || u.id}</div>
                            <div class="mono panel-sub">{u.id}</div>
                          </td>
                          <td class="mono panel-sub">{u.email || "—"}</td>
                          <td>
                            <div class="row" style="gap: 4px; flex-wrap: wrap">
                              {u.groups
                                .filter((g) => !g.startsWith("lldap_"))
                                .map((g) => (
                                  <span
                                    class={
                                      g === "nexus-admins"
                                        ? "badge badge-accent"
                                        : "badge badge-muted"
                                    }
                                  >
                                    {g}
                                  </span>
                                ))}
                            </div>
                          </td>
                          <td>
                            <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                              <button
                                type="button"
                                class="btn btn-sm"
                                onClick={() => {
                                  editingUser.set(u);
                                  userModalOpen.set(true);
                                }}
                              >
                                <SlidersHorizontal size={12} />
                                <span>Edit</span>
                              </button>
                              {u.id !== "admin" ? (
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-icon"
                                  style="color: var(--rose)"
                                  title="Delete user"
                                  onClick={() => void handleDeleteUser(u)}
                                >
                                  <Trash2 size={13} />
                                </button>
                              ) : null}
                            </div>
                          </td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>

                {/* Groups Bar */}
                <div
                  class="row"
                  style="padding: 12px 16px; border-top: 1px solid var(--border); justify-content: space-between; flex-wrap: wrap; gap: 10px"
                >
                  <div class="row" style="gap: 6px; flex-wrap: wrap">
                    <span class="panel-sub">Groups:</span>
                    <For<LldapGroupView>
                      each={() =>
                        (snap()?.groups ?? []).filter((g) => !g.display_name.startsWith("lldap_"))
                      }
                      by={(g) => `${g.id}:${g.display_name}`}
                    >
                      {(g) => {
                        const builtin =
                          g.display_name === "nexus-admins" ||
                          g.display_name === "nexus-operators" ||
                          g.display_name === "nexus-viewers";
                        return (
                          <span class="badge badge-muted" style="gap: 6px">
                            <span>{g.display_name}</span>
                            {!builtin ? (
                              <button
                                type="button"
                                style="background: none; border: none; color: var(--rose); cursor: pointer; padding: 0; font-size: 11px"
                                onClick={() => void handleDeleteGroup(g)}
                              >
                                ×
                              </button>
                            ) : null}
                          </span>
                        );
                      }}
                    </For>
                  </div>
                  <form class="row" style="gap: 6px" onSubmit={(e: Event) => void handleAddGroup(e)}>
                    <input
                      class="input mono"
                      style="width: 170px; padding: 5px 8px"
                      placeholder="New group (e.g. media)"
                      value={newGroupName}
                      onInput={(e: Event) =>
                        newGroupName.set((e.target as HTMLInputElement).value)
                      }
                    />
                    <button type="submit" class="btn btn-sm">
                      <Plus size={12} />
                      <span>Add Group</span>
                    </button>
                  </form>
                </div>
              </section>
            )}
          </Show>

          {/* OIDC Clients Table */}
          <section class="table-shell">
            <div class="table-bar">
              <div class="row" style="gap: 8px">
                <KeyRound size={15} color="#b4a7e8" />
                <div>
                  <div class="panel-title">OIDC SSO Applications</div>
                  <div class="panel-sub">
                    Register self-hosted apps (Grafana, Immich, Portainer, Nextcloud, Gitea) to sign
                    in with Authelia.
                  </div>
                </div>
              </div>
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={() => !snap()?.authelia_configured}
                onClick={() => oidcModalOpen.set(true)}
              >
                <Plus size={12} />
                <span>Add OIDC App</span>
              </button>
            </div>
            <table>
              <thead>
                <tr>
                  <th>Application</th>
                  <th style="width: 120px">Policy</th>
                  <th>Redirect URIs</th>
                  <th style="width: 72px; text-align: right">Action</th>
                </tr>
              </thead>
              <tbody>
                <tr>
                  <td>
                    <div style="font-weight: 700">Nexus Control Plane</div>
                    <div class="mono panel-sub">nexus-ui</div>
                  </td>
                  <td>
                    <span class="badge badge-sage">Built-in</span>
                  </td>
                  <td class="mono panel-sub">{() => `${snap()?.domain ? `https://${snap()!.domain}/auth/callback` : "—"}`}</td>
                  <td />
                </tr>
                <For<AutheliaOidcClientView>
                  each={() => snap()?.oidc_clients ?? []}
                  by={(c) => `${c.client_id}:${c.client_name}:${c.authorization_policy}:${c.redirect_uris.join(",")}`}
                >
                  {(c) => (
                    <tr>
                      <td>
                        <div style="font-weight: 700">{c.client_name || c.client_id}</div>
                        <div class="mono panel-sub">{c.client_id}</div>
                      </td>
                      <td>
                        <span class="badge badge-accent">{c.authorization_policy}</span>
                      </td>
                      <td class="mono panel-sub">{c.redirect_uris.join(", ")}</td>
                      <td style="text-align: right">
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title="Remove OIDC client"
                          onClick={() => void handleDeleteOidc(c)}
                        >
                          <Trash2 size={13} />
                        </button>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>

          <AutheliaPolicyCard snap={snap} onSaved={refresh} />

          <EnableLldapModal
            open={lldapModalOpen}
            defaultDomain={() => snap()?.domain || window.location.hostname}
            onDone={refresh}
          />
          <UserEditorModal
            open={userModalOpen}
            editing={editingUser}
            allGroups={() => snap()?.groups ?? []}
            onDone={refresh}
          />
          <OidcClientModal
            open={oidcModalOpen}
            discoveryUrl={() => snap()?.discovery_url ?? ""}
            onDone={refresh}
          />
        </div>
      )}
    </Show>
  );
}
