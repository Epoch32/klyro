import { Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Cpu, KeyRound, Lock, ShieldCheck, Unlock } from "lucide-react";
import {
  refreshVaultStatus,
  vaultApi,
  vaultStatus,
  vaultUnlockOpen,
  type VaultKeystoreStatus
} from "../../api/vault";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { refreshCore } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

function backendLabel(st: VaultKeystoreStatus): string {
  if (st.backend === "sealed_boot") return "Sealed Boot (Passphrase)";
  if (st.backend === "systemd_creds") {
    return st.systemd_creds.tpm2_available
      ? "systemd-creds · TPM2 + Host"
      : "systemd-creds · Host Key";
  }
  return "Plaintext 0600 File";
}

function backendBadgeClass(st: VaultKeystoreStatus): string {
  if (st.sealed) return "badge badge-danger";
  if (st.backend === "sealed_boot" || st.backend === "systemd_creds") return "badge badge-ok";
  return "badge badge-warn";
}

export function VaultProtectionCard() {
  const keyMode = signal("auto");
  const migrateBusy = signal(false);

  const enableOpen = signal(false);
  const enablePass = signal("");
  const enableConfirm = signal("");
  const enableBusy = signal(false);

  const disableOpen = signal(false);
  const disablePass = signal("");
  const disablePreferCreds = signal(true);
  const disableBusy = signal(false);

  const changeOpen = signal(false);
  const changeCur = signal("");
  const changeNext = signal("");
  const changeConfirm = signal("");
  const changeBusy = signal(false);

  void refreshVaultStatus();

  async function handleMigrate() {
    const mode = keyMode();
    const ok = await askConfirm({
      title: "Upgrade master key to systemd-creds?",
      description:
        "Klyro will encrypt the master key using systemd-creds, verify round-trip decryption, install the systemd LoadCredentialEncrypted drop-in (on /var/lib/klyro), and remove the plaintext master.key file.",
      confirmLabel: "Upgrade Key"
    });
    if (!ok) return;
    migrateBusy.set(true);
    try {
      const st = await vaultApi.migrateSystemdCreds(mode);
      vaultStatus.set(st);
      await refreshCore();
      toast.success("Master key migrated to systemd-creds and verified");
    } catch (err: any) {
      toast.error(err?.message || "Failed to migrate master key to systemd-creds");
    } finally {
      migrateBusy.set(false);
    }
  }

  async function handleEnableSealedBoot(e: Event) {
    e.preventDefault();
    const pw = enablePass();
    if (pw.length < 8) {
      toast.error("Passphrase must be at least 8 characters");
      return;
    }
    if (pw !== enableConfirm()) {
      toast.error("Passphrases do not match");
      return;
    }
    enableBusy.set(true);
    try {
      const st = await vaultApi.enableSealedBoot(pw);
      vaultStatus.set(st);
      enablePass.set("");
      enableConfirm.set("");
      enableOpen.set(false);
      await refreshCore();
      toast.success("Sealed Boot enabled — future reboots will require unlocking");
    } catch (err: any) {
      toast.error(err?.message || "Failed to enable Sealed Boot");
    } finally {
      enableBusy.set(false);
    }
  }

  async function handleDisableSealedBoot(e: Event) {
    e.preventDefault();
    if (!disablePass()) {
      toast.error("Enter your current Sealed Boot passphrase");
      return;
    }
    disableBusy.set(true);
    try {
      const st = await vaultApi.disableSealedBoot(disablePass(), disablePreferCreds());
      vaultStatus.set(st);
      disablePass.set("");
      disableOpen.set(false);
      await refreshCore();
      toast.success("Sealed Boot disabled — master key restored for unattended boot");
    } catch (err: any) {
      toast.error(err?.message || "Failed to disable Sealed Boot");
    } finally {
      disableBusy.set(false);
    }
  }

  async function handleChangePassphrase(e: Event) {
    e.preventDefault();
    if (changeNext().length < 8) {
      toast.error("New passphrase must be at least 8 characters");
      return;
    }
    if (changeNext() !== changeConfirm()) {
      toast.error("New passphrases do not match");
      return;
    }
    changeBusy.set(true);
    try {
      const st = await vaultApi.changePassphrase(changeCur(), changeNext());
      vaultStatus.set(st);
      changeCur.set("");
      changeNext.set("");
      changeConfirm.set("");
      changeOpen.set(false);
      toast.success("Sealed Boot passphrase updated and verified");
    } catch (err: any) {
      toast.error(err?.message || "Failed to update passphrase");
    } finally {
      changeBusy.set(false);
    }
  }

  async function handleSealNow() {
    const ok = await askConfirm({
      title: "Seal Klyro Vault now?",
      description:
        "Zeroizes the master key from memory immediately. S3 offload, cloud mounts, recovery exports, and secret writes will pause until you unlock with your passphrase.",
      confirmLabel: "Seal Vault",
      danger: true
    });
    if (!ok) return;
    try {
      const st = await vaultApi.seal();
      vaultStatus.set(st);
      await refreshCore();
      toast.info("Klyro Vault sealed");
    } catch (err: any) {
      toast.error(err?.message || "Failed to seal vault");
    }
  }

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 16px">
      <div class="row" style="justify-content: space-between; align-items: flex-start; flex-wrap: wrap; gap: 10px">
        <div style="display: flex; flex-direction: column; gap: 4px">
          <div class="row" style="gap: 8px">
            <ShieldCheck size={16} color="var(--iris)" />
            <div class="panel-title">Master Key Protection</div>
            <Show when={() => vaultStatus() !== null}>
              {() => {
                const st = vaultStatus()!;
                return (
                  <>
                    <span class={st.sealed ? "badge badge-danger" : "badge badge-ok"}>
                      {st.sealed ? "Sealed" : "Unsealed"}
                    </span>
                    <span class={backendBadgeClass(st)}>{backendLabel(st)}</span>
                  </>
                );
              }}
            </Show>
          </div>
          <div class="panel-sub" style="margin: 0">
            Controls how Klyro protects the AES-256-GCM vault master key at rest and across reboots.
          </div>
        </div>
        <Show when={() => Boolean(vaultStatus()?.key_id)}>
          {() => (
            <span class="badge badge-muted mono">
              {() => vaultStatus()?.key_id ?? ""}
            </span>
          )}
        </Show>
      </div>

      <Show when={() => Boolean(vaultStatus()?.sealed)}>
        {() => (
          <div
            class="row"
            style="justify-content: space-between; gap: 12px; padding: 12px 14px; border-radius: 8px; border: 1px solid rgba(244, 63, 94, 0.35); background: rgba(244, 63, 94, 0.08); flex-wrap: wrap"
          >
            <div class="row" style="gap: 8px">
              <Lock size={15} color="var(--rose)" />
              <span style="font-size: 13px">
                Vault is sealed. S3 offload, cloud mounts, backups, and secret writes are paused until unlocked.
              </span>
            </div>
            <button
              type="button"
              class="btn btn-primary btn-sm"
              onClick={() => vaultUnlockOpen.set(true)}
            >
              <Unlock size={12} />
              <span>Unlock Vault</span>
            </button>
          </div>
        )}
      </Show>

      <Show when={() => vaultStatus() !== null}>
        {() => {
          const st = () => vaultStatus()!;
          return (
            <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 14px">
              <div style="display: flex; flex-direction: column; gap: 10px; padding: 14px; border-radius: 8px; border: 1px solid var(--border); background: rgba(255, 255, 255, 0.015)">
                <div class="row" style="justify-content: space-between; gap: 8px">
                  <div class="row" style="gap: 7px">
                    <Cpu size={14} color="#b4a7e8" />
                    <strong style="font-size: 13px">systemd-creds</strong>
                  </div>
                  <span class={st().systemd_creds.available ? "badge badge-muted" : "badge badge-warn"}>
                    {() =>
                      st().systemd_creds.available
                        ? `TPM2: ${st().systemd_creds.tpm2_status}`
                        : "Unavailable"
                    }
                  </span>
                </div>
                <p class="panel-sub" style="margin: 0; font-size: 12px">
                  Encrypts the master key with the host secret and/or hardware TPM2, then injects it via RAM-only{" "}
                  <code class="mono">$CREDENTIALS_DIRECTORY</code> on boot.
                </p>
                <div class="row" style="gap: 6px; flex-wrap: wrap; font-size: 11px">
                  <span class="badge badge-muted mono">
                    {() => (st().systemd_creds.dropin_installed ? "drop-in: active" : "drop-in: none")}
                  </span>
                  <span class="badge badge-muted mono">
                    {() => (st().systemd_creds.credential_injected ? "injected: yes" : "injected: no")}
                  </span>
                </div>
                <Show
                  when={() =>
                    st().backend === "plaintext_file" &&
                    st().systemd_creds.available &&
                    !st().sealed_boot
                  }
                >
                  {() => (
                    <div class="row" style="gap: 8px; flex-wrap: wrap; margin-top: 2px">
                      <select
                        class="input"
                        style="width: auto; min-width: 150px"
                        ref={bindSelectValue(keyMode, () => st().systemd_creds.tpm2_available)}
                        onChange={(e: Event) => keyMode.set((e.target as HTMLSelectElement).value)}
                      >
                        <option value="auto">Auto (TPM2 + Host)</option>
                        <option value="host">Host Key Only</option>
                        <Show when={() => st().systemd_creds.tpm2_available}>
                          {() => <option value="host+tpm2">Host + TPM2</option>}
                        </Show>
                      </select>
                      <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        disabled={migrateBusy}
                        onClick={() => void handleMigrate()}
                      >
                        {() => (migrateBusy() ? "Migrating…" : "Upgrade to systemd-creds")}
                      </button>
                    </div>
                  )}
                </Show>
                <Show when={() => st().backend === "systemd_creds"}>
                  {() => (
                    <div class="mono" style="font-size: 11px; color: var(--sage)">
                      {() => `Active: ${st().active_path}`}
                    </div>
                  )}
                </Show>
              </div>

              <div style="display: flex; flex-direction: column; gap: 10px; padding: 14px; border-radius: 8px; border: 1px solid var(--border); background: rgba(255, 255, 255, 0.015)">
                <div class="row" style="justify-content: space-between; gap: 8px">
                  <div class="row" style="gap: 7px">
                    <KeyRound size={14} color="#b4a7e8" />
                    <strong style="font-size: 13px">Sealed Boot</strong>
                  </div>
                  <span class={st().sealed_boot ? "badge badge-ok" : "badge badge-muted"}>
                    {() => (st().sealed_boot ? "Enabled" : "Optional")}
                  </span>
                </div>
                <p class="panel-sub" style="margin: 0; font-size: 12px">
                  Removes the unsealed master key from disk and wraps it with a passphrase. After any reboot, secrets stay locked until unlocked in the UI or via{" "}
                  <code class="mono">klyroctl vault unseal</code>.
                </p>
                <div class="row" style="gap: 8px; flex-wrap: wrap; margin-top: 2px">
                  <Show
                    when={() => st().sealed_boot}
                    fallback={
                      <button
                        type="button"
                        class="btn btn-secondary btn-sm"
                        disabled={() => st().sealed}
                        onClick={() => enableOpen.set(true)}
                      >
                        <Lock size={12} />
                        <span>Enable Sealed Boot…</span>
                      </button>
                    }
                  >
                    {() => (
                      <>
                        <Show
                          when={() => st().sealed}
                          fallback={
                            <button
                              type="button"
                              class="btn btn-secondary btn-sm"
                              onClick={() => void handleSealNow()}
                            >
                              <Lock size={12} />
                              <span>Seal Now</span>
                            </button>
                          }
                        >
                          {() => (
                            <button
                              type="button"
                              class="btn btn-primary btn-sm"
                              onClick={() => vaultUnlockOpen.set(true)}
                            >
                              <Unlock size={12} />
                              <span>Unlock Vault</span>
                            </button>
                          )}
                        </Show>
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          onClick={() => changeOpen.set(true)}
                        >
                          <span>Change Passphrase…</span>
                        </button>
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          style="color: var(--rose)"
                          onClick={() => disableOpen.set(true)}
                        >
                          <span>Disable…</span>
                        </button>
                      </>
                    )}
                  </Show>
                </div>
              </div>
            </div>
          );
        }}
      </Show>

      <Modal open={enableOpen} onOpenChange={(v) => enableOpen.set(v)}>
        {() => (
          <form onSubmit={(e: Event) => void handleEnableSealedBoot(e)} style="display: flex; flex-direction: column; gap: 12px">
            <div class="panel-title">Enable Sealed Boot</div>
            <p class="panel-sub" style="margin: 0">
              Unattended reboots will leave Klyro Vault locked until you enter this passphrase. If forgotten, sealed secrets cannot be recovered without a Disaster Recovery bundle.
            </p>
            <label class="field">
              <span class="field-label">New Passphrase (min 8 chars)</span>
              <input
                type="password"
                class="input"
                value={enablePass}
                onInput={(e: Event) => enablePass.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span class="field-label">Confirm Passphrase</span>
              <input
                type="password"
                class="input"
                value={enableConfirm}
                onInput={(e: Event) => enableConfirm.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <div class="row" style="justify-content: flex-end; gap: 8px">
              <button type="button" class="btn btn-ghost" onClick={() => enableOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={enableBusy}>
                {() => (enableBusy() ? "Enabling…" : "Enable Sealed Boot")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={disableOpen} onOpenChange={(v) => disableOpen.set(v)}>
        {() => (
          <form onSubmit={(e: Event) => void handleDisableSealedBoot(e)} style="display: flex; flex-direction: column; gap: 12px">
            <div class="panel-title">Disable Sealed Boot</div>
            <p class="panel-sub" style="margin: 0">
              Restores the master key to disk so Klyro unseals automatically on boot.
            </p>
            <label class="field">
              <span class="field-label">Current Sealed Boot Passphrase</span>
              <input
                type="password"
                class="input"
                value={disablePass}
                onInput={(e: Event) => disablePass.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="row" style="gap: 8px; font-size: 12px; cursor: pointer">
              <input
                type="checkbox"
                checked={disablePreferCreds}
                onChange={(e: Event) =>
                  disablePreferCreds.set((e.target as HTMLInputElement).checked)
                }
              />
              <span>Re-protect with systemd-creds when available</span>
            </label>
            <div class="row" style="justify-content: flex-end; gap: 8px">
              <button type="button" class="btn btn-ghost" onClick={() => disableOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-danger" disabled={disableBusy}>
                {() => (disableBusy() ? "Disabling…" : "Disable Sealed Boot")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={changeOpen} onOpenChange={(v) => changeOpen.set(v)}>
        {() => (
          <form onSubmit={(e: Event) => void handleChangePassphrase(e)} style="display: flex; flex-direction: column; gap: 12px">
            <div class="panel-title">Change Sealed Boot Passphrase</div>
            <label class="field">
              <span class="field-label">Current Passphrase</span>
              <input
                type="password"
                class="input"
                value={changeCur}
                onInput={(e: Event) => changeCur.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span class="field-label">New Passphrase (min 8 chars)</span>
              <input
                type="password"
                class="input"
                value={changeNext}
                onInput={(e: Event) => changeNext.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span class="field-label">Confirm New Passphrase</span>
              <input
                type="password"
                class="input"
                value={changeConfirm}
                onInput={(e: Event) => changeConfirm.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <div class="row" style="justify-content: flex-end; gap: 8px">
              <button type="button" class="btn btn-ghost" onClick={() => changeOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={changeBusy}>
                {() => (changeBusy() ? "Updating…" : "Update Passphrase")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </section>
  );
}
