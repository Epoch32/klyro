import { effect, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  api,
  type CreatedOidcClientResult,
  type LldapGroupView,
  type LldapUserView
} from "../../api";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";

export function EnableLldapModal({
  open,
  defaultDomain,
  onDone
}: {
  open: ReturnType<typeof signal<boolean>>;
  defaultDomain: () => string;
  onDone: () => Promise<void>;
}) {
  const password = signal("");
  const domain = signal("");
  const busy = signal(false);

  effect(() => {
    if (open()) {
      domain.set(defaultDomain());
      password.set("");
    }
  });

  async function handleSubmit(e: Event) {
    e.preventDefault();
    if (password().length < 8) {
      toast.error("Admin password must be at least 8 characters");
      return;
    }
    busy.set(true);
    try {
      const res = await api.enableLldap(password(), domain().trim());
      open.set(false);
      password.set("");
      await onDone();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to initialize LLDAP");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal open={open} onOpenChange={(v) => open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Enable LLDAP Directory</h2>
              <p class="panel-sub">
                Starts lldap.service, creates nexus-admins / nexus-operators / nexus-viewers groups,
                and switches Authelia to LDAP authentication.
              </p>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => open.set(false)}>
              ✕
            </button>
          </div>
          <div class="field">
            <label class="field-label">Directory Domain (for Base DN)</label>
            <input
              class="input mono"
              placeholder="nexus.example.com"
              value={domain}
              onInput={(e: Event) => domain.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="field">
            <label class="field-label">LLDAP Admin Password (8+ chars)</label>
            <input
              class="input"
              type="password"
              placeholder="Password for 'admin' account"
              value={password}
              onInput={(e: Event) => password.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              {() => (busy() ? "Connecting…" : "Initialize & Connect LLDAP")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function UserEditorModal({
  open,
  editing,
  allGroups,
  onDone
}: {
  open: ReturnType<typeof signal<boolean>>;
  editing: ReturnType<typeof signal<LldapUserView | null>>;
  allGroups: () => LldapGroupView[];
  onDone: () => Promise<void>;
}) {
  const username = signal("");
  const displayName = signal("");
  const email = signal("");
  const password = signal("");
  const selectedGroups = signal<string[]>(["nexus-viewers"]);
  const busy = signal(false);

  effect(() => {
    if (!open()) return;
    const u = editing();
    if (u) {
      username.set(u.id);
      displayName.set(u.display_name || u.id);
      email.set(u.email || "");
      password.set("");
      selectedGroups.set(u.groups.filter((g) => !g.startsWith("lldap_")));
    } else {
      username.set("");
      displayName.set("");
      email.set("");
      password.set("");
      selectedGroups.set(["nexus-viewers"]);
    }
  });

  function toggleGroup(name: string) {
    const cur = selectedGroups();
    if (cur.includes(name)) {
      selectedGroups.set(cur.filter((g) => g !== name));
    } else {
      selectedGroups.set([...cur, name]);
    }
  }

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const isEdit = editing() !== null;
    busy.set(true);
    try {
      if (isEdit) {
        await api.updateLldapUser(editing()!.id, {
          display_name: displayName().trim(),
          email: email().trim(),
          groups: selectedGroups(),
          new_password: password() || undefined
        });
        toast.success(`Updated user '${editing()!.id}'`);
      } else {
        await api.createLldapUser({
          username: username().trim(),
          display_name: displayName().trim(),
          email: email().trim(),
          password: password(),
          groups: selectedGroups()
        });
        toast.success(`Created user '${username().trim()}'`);
      }
      open.set(false);
      editing.set(null);
      await onDone();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save user");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={open}
      onOpenChange={(v) => {
        open.set(v);
        if (!v) editing.set(null);
      }}
    >
      {() => {
        const assignable = allGroups()
          .map((g) => g.display_name)
          .filter((n) => !n.startsWith("lldap_"));
        const groupList = assignable.length
          ? assignable
          : ["nexus-admins", "nexus-operators", "nexus-viewers"];
        return (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">
                  {() => (editing() ? `Edit User · ${editing()!.id}` : "Create Directory User")}
                </h2>
                <p class="panel-sub">Stored transactionally inside LLDAP (zero YAML edits).</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => {
                  open.set(false);
                  editing.set(null);
                }}
              >
                ✕
              </button>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Username</label>
                <input
                  class="input mono"
                  placeholder="alice"
                  disabled={() => editing() !== null}
                  value={username}
                  onInput={(e: Event) => username.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Display Name</label>
                <input
                  class="input"
                  placeholder="Alice"
                  value={displayName}
                  onInput={(e: Event) => displayName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Email</label>
                <input
                  class="input mono"
                  placeholder="alice@example.com"
                  value={email}
                  onInput={(e: Event) => email.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">
                  {() => (editing() ? "Reset Password (optional)" : "Password (8+ chars)")}
                </label>
                <input
                  class="input"
                  type="password"
                  placeholder={editing() ? "Leave blank to keep existing" : "••••••••"}
                  value={password}
                  onInput={(e: Event) => password.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="field">
              <label class="field-label">Groups &amp; Nexus RBAC Roles</label>
              <div class="pills" style="flex-wrap: wrap">
                {groupList.map((g) => (
                  <button
                    type="button"
                    class={() => (selectedGroups().includes(g) ? "pill active" : "pill")}
                    onClick={() => toggleGroup(g)}
                  >
                    {g}
                  </button>
                ))}
              </div>
            </div>

            <div class="dialog-foot">
              <button
                type="button"
                class="btn"
                onClick={() => {
                  open.set(false);
                  editing.set(null);
                }}
              >
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Saving…" : editing() ? "Save Changes" : "Create User")}
              </button>
            </div>
          </form>
        );
      }}
    </Modal>
  );
}

export function OidcClientModal({
  open,
  discoveryUrl,
  onDone
}: {
  open: ReturnType<typeof signal<boolean>>;
  discoveryUrl: () => string;
  onDone: () => Promise<void>;
}) {
  const clientId = signal("");
  const clientName = signal("");
  const redirectsText = signal("");
  const isPublic = signal(false);
  const policy = signal("one_factor");
  const requirePkce = signal(true);
  const busy = signal(false);
  const created = signal<CreatedOidcClientResult | null>(null);

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const uris = redirectsText()
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    if (!clientId().trim() || uris.length === 0) {
      toast.error("Client ID and at least one redirect URI are required");
      return;
    }
    busy.set(true);
    try {
      const res = await api.createOidcClient({
        client_id: clientId().trim(),
        client_name: clientName().trim() || clientId().trim(),
        redirect_uris: uris,
        public: isPublic(),
        authorization_policy: policy(),
        require_pkce: requirePkce()
      });
      created.set(res);
      clientId.set("");
      clientName.set("");
      redirectsText.set("");
      await onDone();
      toast.success(`Registered OIDC app '${res.client_id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to register OIDC client");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={open}
      onOpenChange={(v) => {
        open.set(v);
        if (!v) created.set(null);
      }}
    >
      {() => (
        <Show
          when={() => created() !== null}
          fallback={
            <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
              <div class="dialog-head">
                <div>
                  <h2 class="panel-title">Register OIDC SSO Application</h2>
                  <p class="panel-sub">
                    Connect Grafana, Immich, Portainer, Nextcloud, Gitea, or any OpenID Connect app.
                  </p>
                </div>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  onClick={() => open.set(false)}
                >
                  ✕
                </button>
              </div>
              <div class="field-row">
                <div class="field">
                  <label class="field-label">Client ID</label>
                  <input
                    class="input mono"
                    placeholder="grafana"
                    value={clientId}
                    onInput={(e: Event) => clientId.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Display Name</label>
                  <input
                    class="input"
                    placeholder="Grafana"
                    value={clientName}
                    onInput={(e: Event) => clientName.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>
              <div class="field">
                <label class="field-label">Redirect URIs (one per line)</label>
                <textarea
                  class="input mono"
                  rows={3}
                  placeholder="https://grafana.example.com/login/generic_oauth"
                  value={redirectsText}
                  onInput={(e: Event) => redirectsText.set((e.target as HTMLTextAreaElement).value)}
                />
              </div>
              <div class="field-row">
                <div class="field">
                  <label class="field-label">Auth Policy</label>
                  <select
                    class="input"
                    value={policy}
                    onChange={(e: Event) => policy.set((e.target as HTMLSelectElement).value)}
                  >
                    <option value="one_factor">One-Factor (Password)</option>
                    <option value="two_factor">Two-Factor (2FA / Passkey)</option>
                  </select>
                </div>
                <div class="field" style="justify-content: center; gap: 6px; padding-top: 14px">
                  <label class="row" style="gap: 8px; cursor: pointer">
                    <input
                      type="checkbox"
                      checked={requirePkce}
                      onChange={(e: Event) =>
                        requirePkce.set((e.target as HTMLInputElement).checked)
                      }
                    />
                    <span class="panel-sub">Require PKCE (S256)</span>
                  </label>
                  <label class="row" style="gap: 8px; cursor: pointer">
                    <input
                      type="checkbox"
                      checked={isPublic}
                      onChange={(e: Event) => isPublic.set((e.target as HTMLInputElement).checked)}
                    />
                    <span class="panel-sub">Public client (no secret)</span>
                  </label>
                </div>
              </div>
              <div class="dialog-foot">
                <button type="button" class="btn" onClick={() => open.set(false)}>
                  Cancel
                </button>
                <button type="submit" class="btn btn-primary" disabled={busy}>
                  {() => (busy() ? "Registering…" : "Register OIDC Client")}
                </button>
              </div>
            </form>
          }
        >
          {() => (
            <div class="dialog-form">
              <div class="dialog-head">
                <div>
                  <h2 class="panel-title">OIDC Client Credentials</h2>
                  <p class="panel-sub">
                    Copy this client secret now — Authelia only stores the PBKDF2-SHA512 digest.
                  </p>
                </div>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  onClick={() => {
                    created.set(null);
                    open.set(false);
                  }}
                >
                  ✕
                </button>
              </div>
              <div class="kv-grid">
                <div class="kv-item">
                  <span class="kv-key">Client ID</span>
                  <span class="kv-val mono">
                    <CopyChip value={created()!.client_id} />
                  </span>
                </div>
                <Show when={() => Boolean(created()?.client_secret)}>
                  {() => (
                    <div class="kv-item">
                      <span class="kv-key">Client Secret (shown once)</span>
                      <span class="kv-val mono">
                        <CopyChip value={created()!.client_secret!} />
                      </span>
                    </div>
                  )}
                </Show>
                <Show when={() => Boolean(discoveryUrl())}>
                  {() => (
                    <div class="kv-item">
                      <span class="kv-key">OIDC Discovery URL</span>
                      <span class="kv-val mono">
                        <CopyChip value={discoveryUrl()} />
                      </span>
                    </div>
                  )}
                </Show>
              </div>
              <div class="dialog-foot">
                <button
                  type="button"
                  class="btn btn-primary"
                  onClick={() => {
                    created.set(null);
                    open.set(false);
                  }}
                >
                  Done
                </button>
              </div>
            </div>
          )}
        </Show>
      )}
    </Modal>
  );
}
