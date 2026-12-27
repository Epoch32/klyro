import { signal } from "@epoch32/visage";
import { apiFetch } from "../api";

export type VaultKeyBackend = "plaintext_file" | "systemd_creds" | "sealed_boot";

export interface SystemdCredsCaps {
  available: boolean;
  systemd_active: boolean;
  tpm2_status: string;
  tpm2_available: boolean;
  credential_injected: boolean;
  dropin_installed: boolean;
}

export interface VaultKeystoreStatus {
  sealed: boolean;
  sealed_boot: boolean;
  backend: VaultKeyBackend;
  key_id: string | null;
  active_path: string;
  systemd_creds: SystemdCredsCaps;
}

export const vaultStatus = signal<VaultKeystoreStatus | null>(null);
export const vaultUnlockOpen = signal(false);

export const vaultApi = {
  status: () => apiFetch<VaultKeystoreStatus>("/v1/vault/status"),
  unseal: (passphrase: string) =>
    apiFetch<VaultKeystoreStatus>("/v1/vault/unseal", {
      method: "POST",
      body: JSON.stringify({ passphrase })
    }),
  seal: () => apiFetch<VaultKeystoreStatus>("/v1/vault/seal", { method: "POST" }),
  enableSealedBoot: (passphrase: string) =>
    apiFetch<VaultKeystoreStatus>("/v1/vault/sealed-boot/enable", {
      method: "POST",
      body: JSON.stringify({ passphrase })
    }),
  disableSealedBoot: (passphrase: string, prefer_systemd_creds = true) =>
    apiFetch<VaultKeystoreStatus>("/v1/vault/sealed-boot/disable", {
      method: "POST",
      body: JSON.stringify({ passphrase, prefer_systemd_creds })
    }),
  changePassphrase: (current_passphrase: string, new_passphrase: string) =>
    apiFetch<VaultKeystoreStatus>("/v1/vault/sealed-boot/passphrase", {
      method: "POST",
      body: JSON.stringify({ current_passphrase, new_passphrase })
    }),
  migrateSystemdCreds: (key_mode = "auto") =>
    apiFetch<VaultKeystoreStatus>("/v1/vault/systemd-creds/migrate", {
      method: "POST",
      body: JSON.stringify({ key_mode })
    })
};

export async function refreshVaultStatus(): Promise<VaultKeystoreStatus | null> {
  try {
    const st = await vaultApi.status();
    vaultStatus.set(st);
    return st;
  } catch {
    return null;
  }
}
