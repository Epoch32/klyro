import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { KeyRound, Plus, Trash2, User } from "lucide-react";
import { askConfirm } from "../../components/ConfirmDialog";
import { auth, isAdmin } from "../../store";
import { passkeysSupported, registerPasskey } from "../../utils/passkeys";

interface NativeUser {
  username: string;
  display_name: string;
  role: "admin" | "operator" | "viewer";
  created_at_ms: number;
}

export function NativeUsersTab() {
  const users = signal<NativeUser[]>([]);
  const loading = signal(false);
  const newUsername = signal("");
  const newDisplayName = signal("");
  const newRole = signal<"admin" | "operator" | "viewer">("viewer");
  const newPassword = signal("");
  const creating = signal(false);
  const selfPassword = signal("");
  const updatingSelf = signal(false);
  const passkeyCount = signal(0);
  const passkeyBusy = signal(false);

  async function refreshPasskeys() {
    try {
      const res = await fetch("/auth/passkey/list", { credentials: "same-origin" });
      if (res.ok) {
        const data = (await res.json()) as { count: number };
        passkeyCount.set(data.count ?? 0);
      }
    } catch {
      // ignore
    }
  }
  void refreshPasskeys();

  async function handleRegisterPasskey() {
    passkeyBusy.set(true);
    try {
      const count = await registerPasskey();
      passkeyCount.set(count);
      toast.success("Passkey registered");
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      passkeyBusy.set(false);
    }
  }

  async function refresh() {
    if (!isAdmin()) return;
    loading.set(true);
    try {
      const res = await fetch("/auth/native/users", { credentials: "same-origin" });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = (await res.json()) as { users: NativeUser[] };
      users.set(data.users ?? []);
    } catch (e) {
      toast.error(`Failed to load users: ${String(e)}`);
    } finally {
      loading.set(false);
    }
  }

  void refresh();

  async function handleCreateUser(e: Event) {
    e.preventDefault();
    creating.set(true);
    try {
      const res = await fetch("/auth/native/users", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "same-origin",
        body: JSON.stringify({
          username: newUsername(),
          display_name: newDisplayName(),
          role: newRole(),
          password: newPassword()
        })
      });
      if (!res.ok) {
        const body = (await res.json().catch(() => ({}))) as { error?: string };
        throw new Error(body.error ?? `HTTP ${res.status}`);
      }
      newUsername.set("");
      newDisplayName.set("");
      newPassword.set("");
      newRole.set("viewer");
      toast.success("User created");
      await refresh();
    } catch (err) {
      toast.error(`Create user failed: ${String(err)}`);
    } finally {
      creating.set(false);
    }
  }

  async function handleDeleteUser(username: string) {
    const ok = await askConfirm({
      title: `Delete user "${username}"?`,
      description: "This removes the user from native authentication immediately.",
      confirmLabel: "Delete",
      danger: true
    });
    if (!ok) return;
    try {
      const res = await fetch(`/auth/native/users/${encodeURIComponent(username)}`, {
        method: "DELETE",
        credentials: "same-origin"
      });
      if (!res.ok) {
        const body = (await res.json().catch(() => ({}))) as { error?: string };
        throw new Error(body.error ?? `HTTP ${res.status}`);
      }
      toast.success(`Deleted ${username}`);
      await refresh();
    } catch (err) {
      toast.error(`Delete failed: ${String(err)}`);
    }
  }

  async function handleChangeOwnPassword(e: Event) {
    e.preventDefault();
    updatingSelf.set(true);
    try {
      const res = await fetch("/auth/native/password", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "same-origin",
        body: JSON.stringify({ password: selfPassword() })
      });
      if (!res.ok) {
        const body = (await res.json().catch(() => ({}))) as { error?: string };
        throw new Error(body.error ?? `HTTP ${res.status}`);
      }
      selfPassword.set("");
      toast.success("Password updated");
    } catch (err) {
      toast.error(`Password update failed: ${String(err)}`);
    } finally {
      updatingSelf.set(false);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <KeyRound size={15} color="var(--sage)" />
            <span class="panel-title">Change Your Password</span>
          </div>
          <span class="badge badge-muted mono">{() => auth()?.user?.username ?? "—"}</span>
        </div>
        <form class="row" style="gap: 8px; flex-wrap: wrap" onSubmit={(e: Event) => void handleChangeOwnPassword(e)}>
          <input
            class="input"
            type="password"
            placeholder="New password (min 8 chars)"
            minLength={8}
            value={selfPassword}
            onInput={(e: Event) => selfPassword.set((e.target as HTMLInputElement).value)}
            required
          />
          <button class="btn btn-primary btn-sm" type="submit" disabled={updatingSelf}>
            {() => (updatingSelf() ? "Updating…" : "Update Password")}
          </button>
        </form>
      </section>

      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <KeyRound size={15} color="var(--sage)" />
            <span class="panel-title">Passkeys (WebAuthn)</span>
            <span class="badge badge-muted mono">{() => `${passkeyCount()} registered`}</span>
          </div>
          <Show when={() => passkeysSupported()}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={passkeyBusy}
                onClick={() => void handleRegisterPasskey()}
              >
                {() => (passkeyBusy() ? "Waiting for key…" : "Register Passkey")}
              </button>
            )}
          </Show>
        </div>
        <div class="panel-sub">
          Use a hardware security key, Touch ID, Windows Hello, or password manager passkey to sign in.
        </div>
      </section>

      <Show when={isAdmin}>
        {() => (
          <>
            <section class="panel">
              <div class="panel-header">
                <div class="row" style="gap: 8px">
                  <User size={15} color="var(--sage)" />
                  <span class="panel-title">Native Users</span>
                  <span class="badge badge-muted mono">{() => `${users().length}`}</span>
                </div>
              </div>
              <Show
                when={() => !loading() && users().length > 0}
                fallback={<div class="panel-sub">{() => (loading() ? "Loading users…" : "No native users yet.")}</div>}
              >
                {() => (
                  <div class="table-wrap">
                    <table class="table">
                      <thead>
                        <tr>
                          <th>Username</th>
                          <th>Display Name</th>
                          <th>Role</th>
                          <th style="text-align: right">Actions</th>
                        </tr>
                      </thead>
                      <tbody>
                        <For<NativeUser> each={users} by={(u) => u.username}>
                          {(u) => (
                            <tr>
                              <td class="mono">{u.username}</td>
                              <td>{u.display_name || "—"}</td>
                              <td>
                                <span class="badge badge-muted mono">{u.role}</span>
                              </td>
                              <td style="text-align: right">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title={`Delete ${u.username}`}
                                  onClick={() => void handleDeleteUser(u.username)}
                                >
                                  <Trash2 size={13} />
                                </button>
                              </td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </div>
                )}
              </Show>
            </section>

            <section class="panel">
              <div class="panel-header">
                <div class="row" style="gap: 8px">
                  <Plus size={15} color="var(--sage)" />
                  <span class="panel-title">Add User</span>
                </div>
              </div>
              <form
                class="row"
                style="gap: 8px; flex-wrap: wrap"
                onSubmit={(e: Event) => void handleCreateUser(e)}
              >
                <input
                  class="input"
                  type="text"
                  placeholder="username"
                  value={newUsername}
                  onInput={(e: Event) => newUsername.set((e.target as HTMLInputElement).value)}
                  required
                />
                <input
                  class="input"
                  type="text"
                  placeholder="Display name"
                  value={newDisplayName}
                  onInput={(e: Event) => newDisplayName.set((e.target as HTMLInputElement).value)}
                />
                <select
                  class="input"
                  value={newRole}
                  onChange={(e: Event) =>
                    newRole.set(
                      (e.target as HTMLSelectElement).value as "admin" | "operator" | "viewer"
                    )
                  }
                >
                  <option value="viewer">viewer</option>
                  <option value="operator">operator</option>
                  <option value="admin">admin</option>
                </select>
                <input
                  class="input"
                  type="password"
                  placeholder="Password (min 8 chars)"
                  minLength={8}
                  value={newPassword}
                  onInput={(e: Event) => newPassword.set((e.target as HTMLInputElement).value)}
                  required
                />
                <button class="btn btn-primary btn-sm" type="submit" disabled={creating}>
                  {() => (creating() ? "Adding…" : "Add User")}
                </button>
              </form>
            </section>
          </>
        )}
      </Show>
    </div>
  );
}
