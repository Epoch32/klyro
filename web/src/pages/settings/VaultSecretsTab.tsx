import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Plus, RotateCw, Search, Shield, Trash2 } from "lucide-react";
import { api } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { isAdmin, secretPaths } from "../../store";
import { vaultStatus } from "../../api/vault";
import { VaultProtectionCard } from "./VaultProtectionCard";

export function VaultSecretsTab() {
  const modalOpen = signal(false);
  const rotating = signal(false);
  const secretPath = signal("");
  const secretValue = signal("");
  const secretBusy = signal(false);
  const query = signal("");

  const filteredPaths = computed(() => {
    const q = query().trim().toLowerCase();
    if (!q) return secretPaths();
    return secretPaths().filter((p) => p.toLowerCase().includes(q));
  });

  function openNewSecret() {
    rotating.set(false);
    secretPath.set("");
    secretValue.set("");
    modalOpen.set(true);
  }

  function openRotateSecret(path: string) {
    rotating.set(true);
    secretPath.set(path);
    secretValue.set("");
    modalOpen.set(true);
  }

  async function handlePutSecret(e: Event) {
    e.preventDefault();
    const p = secretPath().trim().replace(/^vault:\/\//, "");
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
      modalOpen.set(false);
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
        "Permanently removes the encrypted secret from Raft Vault. Providers or workloads referencing it will stop authenticating.",
      confirmLabel: "Delete Secret",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteSecret(path);
      const list = await api.listSecrets();
      secretPaths.set(list.paths);
      if (list.paths.length <= 3) query.set("");
      toast.info(`Deleted vault://${path}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete secret");
    }
  }

  if (isAdmin()) {
    void api
      .listSecrets()
      .then((res) => secretPaths.set(res.paths))
      .catch(() => {});
  }

  return (
    <Show
      when={isAdmin}
      fallback={
        <section class="panel">
          <div class="panel-title">Encrypted Vault Secrets</div>
          <p class="panel-sub">Administrator permissions are required to manage Vault secrets.</p>
        </section>
      }
    >
      {() => (
        <div style="display: flex; flex-direction: column; gap: 18px">
          <VaultProtectionCard />
          <section class="table-shell">
            <div class="table-bar" style="flex-wrap: wrap; gap: 10px">
              <div class="row" style="gap: 8px">
                <Shield size={15} color="#b4a7e8" />
                <div class="panel-title">Encrypted Vault Secrets</div>
                <span class="badge badge-muted">Write-only</span>
              </div>
              <div class="row" style="gap: 8px">
                <Show when={() => secretPaths().length > 3 || Boolean(query().trim())}>
                  {() => (
                    <div class="row" style="position: relative">
                      <Search
                        size={13}
                        color="#848494"
                        style="position: absolute; left: 10px; pointer-events: none"
                      />
                      <input
                        class="input"
                        style="width: 190px; padding-left: 30px"
                        placeholder="Filter keys…"
                        value={query}
                        onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
                      />
                    </div>
                  )}
                </Show>
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={() => Boolean(vaultStatus()?.sealed)}
                  title={() => (vaultStatus()?.sealed ? "Unlock Vault to add secrets" : "")}
                  onClick={openNewSecret}
                >
                  <Plus size={12} />
                  <span>Add Secret</span>
                </button>
              </div>
            </div>

            <table>
              <thead>
                <tr>
                  <th>Vault URI</th>
                  <th style="width: 140px; text-align: right">Actions</th>
                </tr>
              </thead>
              <tbody>
                <For<string>
                  each={filteredPaths}
                  by={(p) => p}
                  fallback={
                    <tr>
                      <td colSpan={2}>
                        <div class="empty">
                          {() =>
                            secretPaths().length === 0
                              ? "No secrets stored in Klyro Vault yet."
                              : "No secrets match your filter."
                          }
                        </div>
                      </td>
                    </tr>
                  }
                >
                  {(p) => (
                    <tr>
                      <td class="mono">
                        <CopyChip value={`vault://${p}`} />
                      </td>
                      <td>
                        <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            disabled={() => Boolean(vaultStatus()?.sealed)}
                            title={() => (vaultStatus()?.sealed ? "Unlock Vault to update secrets" : "")}
                            onClick={() => openRotateSecret(p)}
                          >
                            <RotateCw size={12} />
                            <span>Update</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title={`Delete vault://${p}`}
                            onClick={() => void handleDeleteSecret(p)}
                          >
                            <Trash2 size={14} />
                          </button>
                        </div>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>

          <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
            {() => (
              <>
                <div>
                  <div class="panel-title">
                    {() => (rotating() ? "Update Vault Secret" : "Add Vault Secret")}
                  </div>
                  <div class="panel-sub">Values are write-only and cannot be read back from the UI.</div>
                </div>
                <form class="dialog-form" onSubmit={(e: Event) => void handlePutSecret(e)}>
                  <div class="field">
                    <label class="field-label">Secret Path</label>
                    <input
                      class="input mono"
                      disabled={rotating}
                      placeholder="providers/cloudflare_r2"
                      value={secretPath}
                      onInput={(e: Event) =>
                        secretPath.set((e.target as HTMLInputElement).value)
                      }
                    />
                  </div>
                  <div class="field">
                    <label class="field-label">Secret Value or JSON Payload</label>
                    <textarea
                      class="textarea mono"
                      style="min-height: 110px"
                      placeholder="Paste secret key, password, or JSON credentials"
                      value={secretValue}
                      onInput={(e: Event) =>
                        secretValue.set((e.target as HTMLTextAreaElement).value)
                      }
                    />
                  </div>
                  <div class="dialog-actions">
                    <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                      Cancel
                    </button>
                    <button type="submit" class="btn btn-primary" disabled={secretBusy}>
                      {() => (secretBusy() ? "Sealing…" : rotating() ? "Update Secret" : "Seal Secret")}
                    </button>
                  </div>
                </form>
              </>
            )}
          </Modal>
        </div>
      )}
    </Show>
  );
}
