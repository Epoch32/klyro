import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Download,
  FileText,
  Lock,
  RotateCcw,
  Shield,
  Unlock,
  Upload
} from "lucide-react";
import { apiFetch as req } from "../../api";
import { refreshVaultStatus, vaultStatus, vaultUnlockOpen } from "../../api/vault";
import { askConfirm } from "../../components/ConfirmDialog";
import { isAdmin, refreshCore } from "../../store";
import { downloadBlob, fmtAgo } from "../../utils/format";
import { bindSelectValue } from "../../utils/selectSync";

interface RecoverySummary {
  hostname: string;
  created_at_ms: number;
  providers: number;
  offloads: number;
  workloads: number;
  secrets: number;
  data_files: string[];
  system_files: string[];
}

function fmtDelta(bundleVal: number, hostVal: number): string {
  const diff = bundleVal - hostVal;
  if (diff === 0) return "no change";
  return diff > 0 ? `+${diff}` : `${diff}`;
}

function deltaClass(bundleVal: number, hostVal: number): string {
  const diff = bundleVal - hostVal;
  if (diff === 0) return "badge badge-muted mono";
  return diff > 0 ? "badge badge-sage mono" : "badge badge-peach mono";
}

function fileCategory(file: string): string {
  if (file.startsWith("auth/")) return "Auth & Passkeys";
  if (["router.json", "firewall.json", "routes.json", "routes-config.json", "wireguard.json", "dns.json", "dns-filter.json"].includes(file)) {
    return "Network & Ingress";
  }
  if (["backups.json", "cloud-mounts.json", "alerts.json"].includes(file)) {
    return "Automation & Alerts";
  }
  return "System";
}

export function ReincarnationTab() {
  const status = signal<RecoverySummary | null>(null);
  const s3Routes = signal<string[]>([]);
  const showFiles = signal(false);

  const exportPass = signal("");
  const exportConfirm = signal("");
  const selectedS3 = signal("");
  const exportBusy = signal(false);

  const restorePass = signal("");
  const restoreBundle = signal<unknown | null>(null);
  const restoreFilename = signal("");
  const preview = signal<RecoverySummary | null>(null);
  const restoreBusy = signal(false);

  const exportPassMismatch = computed(
    () => exportConfirm().length > 0 && exportPass() !== exportConfirm()
  );

  const groupedFiles = computed(() => {
    const s = status();
    if (!s) return [];
    const groups = new Map<string, string[]>();
    for (const f of [...s.data_files, ...s.system_files]) {
      const cat = fileCategory(f);
      const list = groups.get(cat) ?? [];
      list.push(f);
      groups.set(cat, list);
    }
    return Array.from(groups.entries()).map(([category, files]) => ({ category, files }));
  });

  async function loadStatus() {
    try {
      const [rec] = await Promise.all([
        req<{ summary: RecoverySummary; s3_routes: string[] }>("/v1/system/recovery/status"),
        refreshVaultStatus().catch(() => null)
      ]);
      status.set(rec.summary);
      s3Routes.set(rec.s3_routes ?? []);
    } catch {
      // ignore if non-admin
    }
  }
  void loadStatus();

  async function handleExport(e: Event) {
    e.preventDefault();
    const pw = exportPass().trim();
    if (pw.length < 8) {
      toast.error("Recovery passphrase must be at least 8 characters");
      return;
    }
    if (pw !== exportConfirm().trim()) {
      toast.error("Recovery passphrases do not match");
      return;
    }
    exportBusy.set(true);
    try {
      const res = await req<{
        ok: boolean;
        filename: string;
        uploaded_s3: string | null;
        bundle: unknown;
      }>("/v1/system/recovery/export", {
        method: "POST",
        body: JSON.stringify({
          passphrase: pw,
          s3_route_id: selectedS3().trim() || null
        })
      });

      downloadBlob(res.filename, JSON.stringify(res.bundle, null, 2), "application/json");
      exportPass.set("");
      exportConfirm.set("");
      toast.success(
        res.uploaded_s3
          ? `Downloaded ${res.filename} and synced to ${res.uploaded_s3}`
          : `Downloaded encrypted recovery bundle (${res.filename})`
      );
    } catch (err: unknown) {
      toast.error(err instanceof Error ? err.message : "Failed to export recovery bundle");
    } finally {
      exportBusy.set(false);
    }
  }

  async function onPickFile(e: Event) {
    const file = (e.target as HTMLInputElement).files?.[0];
    if (!file) return;
    try {
      const parsed = JSON.parse(await file.text());
      restoreBundle.set(parsed);
      restoreFilename.set(file.name);
      preview.set(null);
    } catch {
      toast.error("Selected file is not a valid .klyro.json recovery bundle");
    }
  }

  async function handleRestore(dryRun: boolean) {
    const bundle = restoreBundle();
    const pw = restorePass().trim();
    if (!bundle || !pw) {
      toast.error("Select a recovery bundle file and enter its passphrase");
      return;
    }
    if (!dryRun) {
      const ok = await askConfirm({
        title: "Restore full Klyro system backup?",
        description:
          "Replaces workloads, Vault secrets, native users, passkeys, API tokens, network/firewall/VPN/DNS rules, and embedded ingress routes with this backup.",
        confirmLabel: "Restore System",
        danger: true
      });
      if (!ok) return;
    }
    restoreBusy.set(true);
    try {
      const res = await req<{ ok: boolean; applied: boolean; summary: RecoverySummary }>(
        "/v1/system/recovery/restore",
        {
          method: "POST",
          body: JSON.stringify({ passphrase: pw, bundle, dry_run: dryRun })
        }
      );
      preview.set(res.summary);
      if (dryRun) {
        toast.info(
          `Verified bundle from '${res.summary.hostname}' (${res.summary.workloads} workloads, ${res.summary.secrets} secrets)`
        );
      } else {
        restorePass.set("");
        await refreshCore();
        await loadStatus();
        toast.success(`Restored system backup from '${res.summary.hostname}'`);
      }
    } catch (err: unknown) {
      toast.error(err instanceof Error ? err.message : "Recovery bundle decryption/restore failed");
    } finally {
      restoreBusy.set(false);
    }
  }

  return (
    <Show
      when={isAdmin}
      fallback={
        <section class="panel">
          <div class="panel-title">Disaster Recovery</div>
          <p class="panel-sub">Admin role is required to export or restore encrypted recovery bundles.</p>
        </section>
      }
    >
      {() => (
        <div style="display: flex; flex-direction: column; gap: 18px">
          <section class="panel" style="gap: 14px">
            <div class="panel-header" style="flex-wrap: wrap; gap: 8px">
              <div class="row" style="gap: 8px">
                <Shield size={15} color="#b4a7e8" />
                <div class="panel-title">Full System Backup &amp; Restore</div>
              </div>
              <div class="row" style="gap: 6px">
                <Show when={() => vaultStatus() !== null}>
                  {() => (
                    <span class={() => (vaultStatus()!.sealed ? "badge badge-rose mono" : "badge badge-sage mono")}>
                      {() => (vaultStatus()!.sealed ? <Lock size={11} /> : <Unlock size={11} />)}
                      <span>{() => (vaultStatus()!.sealed ? "Vault Sealed" : "Vault Unsealed")}</span>
                    </span>
                  )}
                </Show>
                <span class="badge badge-accent mono">AES Encrypted</span>
              </div>
            </div>

            <Show when={() => Boolean(vaultStatus()?.sealed)}>
              {() => (
                <div
                  class="row"
                  style="justify-content: space-between; flex-wrap: wrap; gap: 10px; padding: 10px 14px; border-radius: 10px; background: rgba(244, 114, 134, 0.12); border: 1px solid rgba(244, 114, 134, 0.35); color: var(--rose, #f87171); font-size: 13px"
                >
                  <div class="row" style="gap: 8px">
                    <AlertTriangle size={15} />
                    <span>
                      Vault is currently sealed. Exported bundles will omit plaintext Vault secrets until unsealed.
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

            <div class="kv-grid">
              <div class="kv-item">
                <span class="kv-key">Host</span>
                <span class="kv-val mono">{() => status()?.hostname ?? "—"}</span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Workloads &amp; Offloads</span>
                <span class="kv-val mono">
                  {() =>
                    `${status()?.workloads ?? 0} workloads · ${status()?.offloads ?? 0} offloads · ${status()?.providers ?? 0} providers`
                  }
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Vault Secrets</span>
                <span class="kv-val mono">{() => String(status()?.secrets ?? 0)}</span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Config Files</span>
                <span class="kv-val mono">
                  {() =>
                    String((status()?.data_files.length ?? 0) + (status()?.system_files.length ?? 0))
                  }
                </span>
              </div>
            </div>

            <button
              type="button"
              class="btn btn-ghost btn-sm"
              style="align-self: flex-start"
              onClick={() => showFiles.update((v) => !v)}
            >
              {() => (showFiles() ? <ChevronDown size={13} /> : <ChevronRight size={13} />)}
              <FileText size={13} />
              <span>Included files breakdown</span>
            </button>

            <Show when={showFiles}>
              {() => (
                <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 10px">
                  <For<{ category: string; files: string[] }>
                    each={groupedFiles}
                    by={(g) => g.category}
                  >
                    {(g) => (
                      <div style="padding: 10px 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface-alt, rgba(255,255,255,0.02))">
                        <div class="field-label" style="margin-bottom: 6px">{g.category}</div>
                        <div style="display: flex; flex-wrap: wrap; gap: 4px">
                          <For<string> each={() => g.files} by={(f) => f}>
                            {(f) => <span class="badge badge-muted mono" style="font-size: 11px">{f}</span>}
                          </For>
                        </div>
                      </div>
                    )}
                  </For>
                </div>
              )}
            </Show>
          </section>

          <form
            class="panel"
            style="display: flex; flex-direction: column; gap: 14px"
            onSubmit={(e: Event) => void handleExport(e)}
          >
            <div class="panel-header">
              <div class="panel-title">Export Encrypted Backup</div>
              <span class="panel-sub">Includes native users, passkeys, API tokens, ingress routes &amp; secrets</span>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Recovery Passphrase (8+ chars)</label>
                <input
                  class="input mono"
                  type="password"
                  value={exportPass}
                  onInput={(e: Event) => exportPass.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Confirm Passphrase</label>
                <input
                  class="input mono"
                  type="password"
                  value={exportConfirm}
                  onInput={(e: Event) => exportConfirm.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <Show when={() => s3Routes().length > 0}>
                {() => (
                  <div class="field">
                    <label class="field-label">Also Upload to Cloud Storage (optional)</label>
                    <select
                      class="input mono"
                      ref={bindSelectValue(selectedS3, s3Routes)}
                      value={selectedS3}
                      onChange={(e: Event) => selectedS3.set((e.target as HTMLSelectElement).value)}
                    >
                      <option value="">Download locally only</option>
                      <For<string> each={s3Routes} by={(r) => r}>
                        {(r) => <option value={r}>{`offload.${r}`}</option>}
                      </For>
                    </select>
                  </div>
                )}
              </Show>
            </div>
            <div class="row" style="justify-content: space-between; align-items: center">
              <span class="panel-sub" style="color: var(--rose, #f87171)">
                {() => (exportPassMismatch() ? "Passphrases do not match." : "")}
              </span>
              <button type="submit" class="btn btn-primary" disabled={() => exportBusy() || exportPassMismatch()}>
                <Download size={13} />
                <span>{() => (exportBusy() ? "Encrypting…" : "Export Encrypted Bundle")}</span>
              </button>
            </div>
          </form>

          <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
            <div class="panel-title">Restore from Backup</div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Recovery Bundle (.klyro.json)</label>
                <input
                  class="input"
                  type="file"
                  accept=".json,.klyro.json"
                  onChange={(e: Event) => void onPickFile(e)}
                />
              </div>
              <div class="field">
                <label class="field-label">Recovery Passphrase</label>
                <input
                  class="input mono"
                  type="password"
                  placeholder="Enter bundle passphrase…"
                  value={restorePass}
                  onInput={(e: Event) => restorePass.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <Show when={() => preview() !== null}>
              {() => (
                <div style="display: flex; flex-direction: column; gap: 10px; padding: 12px 14px; border-radius: 10px; border: 1px solid rgba(158, 209, 178, 0.35); background: var(--sage-soft)">
                  <div class="row" style="gap: 8px; color: var(--sage); font-size: 13px; font-weight: 600">
                    <CheckCircle2 size={15} />
                    <span>
                      {() =>
                        `Bundle verified — from '${preview()!.hostname}' (${fmtAgo(preview()!.created_at_ms)})`
                      }
                    </span>
                  </div>
                  <div class="kv-grid">
                    <div class="kv-item">
                      <span class="kv-key">Workloads</span>
                      <span class="row" style="gap: 6px">
                        <span class="kv-val mono">{() => String(preview()!.workloads)}</span>
                        <span class={() => deltaClass(preview()!.workloads, status()?.workloads ?? 0)}>
                          {() => fmtDelta(preview()!.workloads, status()?.workloads ?? 0)}
                        </span>
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Vault Secrets</span>
                      <span class="row" style="gap: 6px">
                        <span class="kv-val mono">{() => String(preview()!.secrets)}</span>
                        <span class={() => deltaClass(preview()!.secrets, status()?.secrets ?? 0)}>
                          {() => fmtDelta(preview()!.secrets, status()?.secrets ?? 0)}
                        </span>
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Offloads &amp; Providers</span>
                      <span class="row" style="gap: 6px">
                        <span class="kv-val mono">
                          {() => `${preview()!.offloads} / ${preview()!.providers}`}
                        </span>
                        <span
                          class={() =>
                            deltaClass(
                              preview()!.offloads + preview()!.providers,
                              (status()?.offloads ?? 0) + (status()?.providers ?? 0)
                            )
                          }
                        >
                          {() =>
                            fmtDelta(
                              preview()!.offloads + preview()!.providers,
                              (status()?.offloads ?? 0) + (status()?.providers ?? 0)
                            )
                          }
                        </span>
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Config Files</span>
                      <span class="kv-val mono">
                        {() =>
                          `${preview()!.data_files.length} data · ${preview()!.system_files.length} system`
                        }
                      </span>
                    </div>
                  </div>
                </div>
              )}
            </Show>

            <div class="row" style="justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 10px">
              <span class="panel-sub mono">
                {() =>
                  restoreFilename()
                    ? `Loaded: ${restoreFilename()}`
                    : "CLI: sudo klyroctl restore <file.klyro.json>"
                }
              </span>
              <div class="row" style="gap: 8px">
                <button
                  type="button"
                  class="btn"
                  disabled={restoreBusy}
                  onClick={() => void handleRestore(true)}
                >
                  <Upload size={13} />
                  <span>Verify &amp; Diff</span>
                </button>
                <button
                  type="button"
                  class="btn btn-danger"
                  disabled={restoreBusy}
                  onClick={() => void handleRestore(false)}
                >
                  <RotateCcw size={13} />
                  <span>{() => (restoreBusy() ? "Restoring…" : "Restore System")}</span>
                </button>
              </div>
            </div>
          </section>
        </div>
      )}
    </Show>
  );
}
