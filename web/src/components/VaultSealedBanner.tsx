import { Show, signal } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Lock, Unlock } from "lucide-react";
import { setVaultLockedHandler } from "../api";
import { refreshVaultStatus, vaultApi, vaultStatus, vaultUnlockOpen } from "../api/vault";
import { isAdmin, refreshCore, status } from "../store";
import { Modal } from "./Modal";

setVaultLockedHandler(() => {
  if (isAdmin()) vaultUnlockOpen.set(true);
});

export function VaultSealedPill() {
  const isSealed = () => Boolean(status()?.vault_sealed || vaultStatus()?.sealed);
  const isUnlocked = () => Boolean(vaultStatus() && !vaultStatus()!.sealed && !status()?.vault_sealed);

  return (
    <>
      <Show when={isSealed}>
        {() => (
          <Show
            when={isAdmin}
            fallback={
              <Link
                href="/settings?tab=vault"
                class="badge badge-danger"
                style="text-decoration: none; gap: 5px"
              >
                <Lock size={11} />
                <span>Vault Sealed</span>
              </Link>
            }
          >
            {() => (
              <button
                type="button"
                class="badge badge-danger"
                style="cursor: pointer; border: none; gap: 5px"
                onClick={() => vaultUnlockOpen.set(true)}
              >
                <Lock size={11} />
                <span>Vault Sealed — Unlock</span>
              </button>
            )}
          </Show>
        )}
      </Show>
      <Show when={isUnlocked}>
        {() => (
          <span
            class="badge badge-sage"
            style="gap: 5px"
            title="Klyro Vault master key is unsealed in memory"
          >
            <Unlock size={11} />
            <span>Vault Unlocked</span>
          </span>
        )}
      </Show>
    </>
  );
}

export function VaultUnlockModal() {
  const passphrase = signal("");
  const busy = signal(false);
  const errorMsg = signal("");

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const pw = passphrase();
    if (!pw) {
      errorMsg.set("Enter your Sealed Boot passphrase.");
      return;
    }
    busy.set(true);
    errorMsg.set("");
    try {
      await vaultApi.unseal(pw);
      passphrase.set("");
      vaultUnlockOpen.set(false);
      await Promise.all([refreshVaultStatus(), refreshCore()]);
      toast.success("Klyro Vault unlocked — secret-backed engines synced");
    } catch (err: any) {
      errorMsg.set(err?.message || "Failed to unlock vault");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={vaultUnlockOpen}
      onOpenChange={(open) => {
        vaultUnlockOpen.set(open);
        if (!open) {
          passphrase.set("");
          errorMsg.set("");
        }
      }}
    >
      {() => (
        <form onSubmit={(e: Event) => void handleSubmit(e)} style="display: flex; flex-direction: column; gap: 14px">
          <div class="row" style="gap: 8px">
            <Unlock size={16} color="var(--iris)" />
            <div class="panel-title">Unlock Klyro Vault</div>
          </div>
          <p class="panel-sub" style="margin: 0">
            Enter your Sealed Boot passphrase to unseal the master key into memory and resume S3 offload, cloud mounts, backups, and secret writes.
          </p>
          <label class="field">
            <span class="field-label">Sealed Boot Passphrase</span>
            <input
              type="password"
              class="input"
              placeholder="Enter passphrase…"
              value={passphrase}
              autoFocus
              onInput={(e: Event) => passphrase.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <Show when={() => Boolean(errorMsg())}>
            {() => (
              <div style="color: var(--rose); font-size: 12px">{() => errorMsg()}</div>
            )}
          </Show>
          <div class="row" style="justify-content: flex-end; gap: 8px">
            <button
              type="button"
              class="btn btn-ghost"
              onClick={() => vaultUnlockOpen.set(false)}
            >
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              {() => (busy() ? "Unlocking…" : "Unlock Vault")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
