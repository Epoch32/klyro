import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, RotateCcw, Shield, Upload } from "lucide-react";
import { askConfirm } from "../../components/ConfirmDialog";
import { isAdmin, refreshCore } from "../../store";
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

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    credentials: "include",
    headers: { "Content-Type": "application/json", ...(init?.headers ?? {}) },
    ...init
  });
  const text = await res.text();
  let data: any = {};
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { error: text };
    }
  }
  if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
  return data as T;
}

export function ReincarnationTab() {
  const status = signal<RecoverySummary | null>(null);
  const s3Routes = signal<string[]>([]);

  const exportPass = signal("");
  const exportConfirm = signal("");
  const selectedS3 = signal("");
  const exportBusy = signal(false);

  const restorePass = signal("");
  const restoreBundle = signal<any | null>(null);
  const restoreFilename = signal("");
  const preview = signal<RecoverySummary | null>(null);
  const restoreBusy = signal(false);

  async function loadStatus() {
    try {
      const res = await req<{ summary: RecoverySummary; s3_routes: string[] }>(
        "/v1/system/recovery/status"
      );
      status.set(res.summary);
      s3Routes.set(res.s3_routes ?? []);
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
        bundle: any;
      }>("/v1/system/recovery/export", {
        method: "POST",
        body: JSON.stringify({
          passphrase: pw,
          s3_route_id: selectedS3().trim() || null
        })
      });

      const blob = new Blob([JSON.stringify(res.bundle, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = res.filename;
      a.click();
      URL.revokeObjectURL(url);

      exportPass.set("");
      exportConfirm.set("");
      toast.success(
        res.uploaded_s3
          ? `Downloaded ${res.filename} and synced to ${res.uploaded_s3}`
          : `Downloaded encrypted recovery bundle (${res.filename})`
      );
    } catch (err: any) {
      toast.error(err?.message || "Failed to export recovery bundle");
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
        title: "Restore full Klyro appliance state?",
        description:
          "Overwrites Raft workloads/providers/offloads, Vault secrets, router/firewall/VPN/DNS configs, and Caddy/Authelia settings from this recovery bundle.",
        confirmLabel: "Reincarnate Appliance",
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
        toast.success(`Reincarnated appliance state from '${res.summary.hostname}'`);
      }
    } catch (err: any) {
      toast.error(err?.message || "Recovery bundle decryption/restore failed");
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
          <section class="panel">
            <div class="panel-header">
              <div class="row" style="gap: 8px">
                <Shield size={15} color="#b4a7e8" />
                <div class="panel-title">Bare-Metal Reincarnation Bundle (AES-256-GCM)</div>
              </div>
              <span class="badge badge-accent mono">PBKDF2-HMAC-SHA256 · 200k</span>
            </div>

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
                <span class="kv-key">Host Config Files</span>
                <span class="kv-val mono">
                  {() =>
                    String((status()?.data_files.length ?? 0) + (status()?.system_files.length ?? 0))
                  }
                </span>
              </div>
            </div>
          </section>

          <form class="panel" style="display: flex; flex-direction: column; gap: 14px" onSubmit={(e: Event) => void handleExport(e)}>
            <div class="panel-title">Export Encrypted Recovery Bundle</div>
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
                    <label class="field-label">Also Sync to S3 Offload (optional)</label>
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
            <div class="row" style="justify-content: flex-end">
              <button type="submit" class="btn btn-primary" disabled={exportBusy}>
                <Download size={13} />
                <span>{() => (exportBusy() ? "Encrypting…" : "Export Encrypted Bundle")}</span>
              </button>
            </div>
          </form>

          <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
            <div class="panel-title">Reincarnate / Restore from Bundle</div>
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
                <div class="kv-grid">
                  <div class="kv-item">
                    <span class="kv-key">Bundle Host</span>
                    <span class="kv-val mono">{() => preview()!.hostname}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Workloads / Secrets</span>
                    <span class="kv-val mono">
                      {() => `${preview()!.workloads} workloads · ${preview()!.secrets} secrets`}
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
                  <span>Verify &amp; Preview</span>
                </button>
                <button
                  type="button"
                  class="btn btn-danger"
                  disabled={restoreBusy}
                  onClick={() => void handleRestore(false)}
                >
                  <RotateCcw size={13} />
                  <span>{() => (restoreBusy() ? "Restoring…" : "Restore Appliance")}</span>
                </button>
              </div>
            </div>
          </section>
        </div>
      )}
    </Show>
  );
}
