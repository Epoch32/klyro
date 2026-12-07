import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Play, Plus, RefreshCw, Trash2, Zap } from "lucide-react";
import {
  wasmFunctionsApi,
  type WasmFunctionSpec,
  type WasmInvokeResponse,
  type WasmTemplateInfo
} from "../apiFunctions";
import { askConfirm } from "../components/ConfirmDialog";
import { CopyChip } from "../components/CopyChip";
import { Modal } from "../components/Modal";
import { canOperate, isAdmin } from "../store";

function fmtLatency(us: number): string {
  return us >= 1000 ? `${(us / 1000).toFixed(2)} ms` : `${us} µs`;
}

export function FunctionsPage() {
  const functions = signal<WasmFunctionSpec[]>([]);
  const templates = signal<WasmTemplateInfo[]>([]);
  const loading = signal(false);

  // Deploy / Edit modal
  const editOpen = signal(false);
  const fnId = signal("");
  const fnName = signal("");
  const fnDesc = signal("");
  const fnWat = signal("");
  const fnPublic = signal(true);
  const fnEnabled = signal(true);
  const fnVaultText = signal("");
  const editingExisting = signal(false);
  const saveBusy = signal(false);

  // Live Invoke modal
  const invokeOpen = signal(false);
  const invokeTarget = signal<WasmFunctionSpec | null>(null);
  const invokeMethod = signal("POST");
  const invokePath = signal("/");
  const invokeBody = signal('{"ping":"klyro"}');
  const invokeResult = signal<WasmInvokeResponse | null>(null);
  const invokeBusy = signal(false);

  async function refresh() {
    loading.set(true);
    try {
      const res = await wasmFunctionsApi.list();
      functions.set(res.functions);
      templates.set(res.templates);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load edge functions");
    } finally {
      loading.set(false);
    }
  }
  void refresh();

  function openNew(tpl?: WasmTemplateInfo) {
    const t = tpl ?? templates()[0];
    editingExisting.set(false);
    fnId.set(t ? t.id : "hello");
    fnName.set(t ? t.name : "Edge Function");
    fnDesc.set(t ? t.description : "");
    fnWat.set(t ? t.wat : "");
    fnPublic.set(true);
    fnEnabled.set(true);
    fnVaultText.set("");
    editOpen.set(true);
  }

  function openEdit(fn: WasmFunctionSpec) {
    editingExisting.set(true);
    fnId.set(fn.id);
    fnName.set(fn.name);
    fnDesc.set(fn.description);
    fnWat.set(fn.source_wat);
    fnPublic.set(fn.public_edge);
    fnEnabled.set(fn.enabled);
    fnVaultText.set(
      Object.entries(fn.vault_bindings ?? {})
        .map(([k, v]) => `${k}=${v}`)
        .join("\n")
    );
    editOpen.set(true);
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    const vaultBindings: Record<string, string> = {};
    for (const line of fnVaultText().split("\n")) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith("#")) continue;
      const eq = trimmed.indexOf("=");
      if (eq > 0) {
        vaultBindings[trimmed.slice(0, eq).trim()] = trimmed.slice(eq + 1).trim();
      }
    }
    saveBusy.set(true);
    try {
      const saved = await wasmFunctionsApi.upsert({
        id: fnId().trim(),
        name: fnName().trim(),
        description: fnDesc().trim(),
        source_wat: fnWat(),
        public_edge: fnPublic(),
        enabled: fnEnabled(),
        env: {},
        vault_bindings: vaultBindings
      });
      editOpen.set(false);
      await refresh();
      toast.success(`Compiled & deployed WASM function '${saved.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "WASM compilation/deploy failed");
    } finally {
      saveBusy.set(false);
    }
  }

  async function handleInvoke(e: Event) {
    e.preventDefault();
    const target = invokeTarget();
    if (!target) return;
    invokeBusy.set(true);
    try {
      const res = await wasmFunctionsApi.invoke(target.id, {
        method: invokeMethod(),
        path: invokePath(),
        body: invokeBody()
      });
      invokeResult.set(res);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Invocation failed");
    } finally {
      invokeBusy.set(false);
    }
  }

  async function handleDelete(fn: WasmFunctionSpec) {
    const ok = await askConfirm({
      title: `Delete WASM function '${fn.id}'?`,
      description: "Removes this edge worker, its compiled module, and its persistent KV store.",
      confirmLabel: "Delete Function",
      danger: true
    });
    if (!ok) return;
    try {
      await wasmFunctionsApi.remove(fn.id);
      await refresh();
      toast.info(`Deleted function '${fn.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete function");
    }
  }

  return (
    <>
      <header class="page-top">
        <h1 class="page-title">WASM Edge Functions</h1>
        <div class="row">
          <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
            <RefreshCw size={13} />
            <span>Refresh</span>
          </button>
          <Show when={canOperate}>
            {() => (
              <button type="button" class="btn btn-primary btn-sm" onClick={() => openNew()}>
                <Plus size={13} />
                <span>Deploy Function</span>
              </button>
            )}
          </Show>
        </div>
      </header>

      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <Zap size={15} color="#b4a7e8" />
            <div class="panel-title">Sandboxed Wasmtime Edge Runtime</div>
            <span class="badge badge-sage mono">Fuel-metered · 16 MiB cap</span>
          </div>
        </div>
        <div class="row" style="gap: 8px; flex-wrap: wrap">
          <For<WasmTemplateInfo> each={templates} by={(t) => t.id}>
            {(tpl) => (
              <button
                type="button"
                class="btn btn-sm"
                disabled={() => !canOperate()}
                onClick={() => openNew(tpl)}
              >
                <Zap size={12} />
                <span>{`Starter: ${tpl.name}`}</span>
              </button>
            )}
          </For>
        </div>
      </section>

      <section class="table-shell">
        <table>
          <thead>
            <tr>
              <th>Function</th>
              <th>Edge Endpoint</th>
              <th>Access</th>
              <th>Invocations</th>
              <th>Avg Latency</th>
              <th style="width: 180px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<WasmFunctionSpec>
              each={functions}
              by={(f) =>
                `${f.id}:${f.enabled}:${f.public_edge}:${f.invocations}:${f.avg_duration_us}:${f.last_status ?? ""}:${canOperate()}:${isAdmin()}`
              }
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No WASM edge functions deployed yet. Pick a starter above to deploy in milliseconds.</div>
                  </td>
                </tr>
              }
            >
              {(fn) => (
                <tr>
                  <td>
                    <div style="font-weight: 700">{fn.name}</div>
                    <div class="mono panel-sub">{fn.id}</div>
                  </td>
                  <td class="mono">
                    <CopyChip value={`/edge/${fn.id}`} />
                  </td>
                  <td>
                    <span class={fn.public_edge ? "badge badge-sage" : "badge badge-accent"}>
                      {fn.public_edge ? "Public Edge" : "Auth Required"}
                    </span>
                  </td>
                  <td class="mono">{fn.invocations.toLocaleString()}</td>
                  <td class="mono">
                    {fn.invocations > 0 ? fmtLatency(fn.avg_duration_us) : "—"}
                  </td>
                  <td>
                    <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                      <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        onClick={() => {
                          invokeTarget.set(fn);
                          invokeResult.set(null);
                          invokeOpen.set(true);
                        }}
                      >
                        <Play size={12} />
                        <span>Test</span>
                      </button>
                      <Show when={canOperate}>
                        {() => (
                          <button type="button" class="btn btn-ghost btn-sm" onClick={() => openEdit(fn)}>
                            Edit
                          </button>
                        )}
                      </Show>
                      <Show when={isAdmin}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            onClick={() => void handleDelete(fn)}
                          >
                            <Trash2 size={13} />
                          </button>
                        )}
                      </Show>
                    </div>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <Modal open={editOpen} onOpenChange={(v) => editOpen.set(v)} size="wide">
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">
                {() => (editingExisting() ? `Edit '${fnId()}'` : "Deploy WASM Edge Function")}
              </h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => editOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Function ID (slug)</label>
                <input
                  class="input mono"
                  disabled={editingExisting}
                  placeholder="hello_json"
                  value={fnId}
                  onInput={(e: Event) => fnId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Display Name</label>
                <input
                  class="input"
                  value={fnName}
                  onInput={(e: Event) => fnName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">WebAssembly Text (WAT) Source</label>
              <textarea
                class="textarea mono"
                rows={11}
                value={fnWat}
                onInput={(e: Event) => fnWat.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Vault Secret Bindings (ENV_KEY=vault://path per line)</label>
              <textarea
                class="input mono"
                rows={2}
                placeholder="WEBHOOK_SECRET=vault://functions/webhook_secret"
                value={fnVaultText}
                onInput={(e: Event) => fnVaultText.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                checked={fnPublic}
                onChange={(e: Event) => fnPublic.set((e.target as HTMLInputElement).checked)}
              />
              <span>Expose publicly on `/edge/&lt;id&gt;` (unauthenticated HTTP trigger)</span>
            </label>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => editOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={saveBusy}>
                {() => (saveBusy() ? "Compiling…" : "Compile & Deploy")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={invokeOpen} onOpenChange={(v) => invokeOpen.set(v)} size="wide">
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleInvoke(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">{() => `Invoke /edge/${invokeTarget()?.id ?? ""}`}</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => invokeOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field" style="max-width: 120px">
                <label class="field-label">Method</label>
                <select
                  class="input mono"
                  value={invokeMethod}
                  onChange={(e: Event) => invokeMethod.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="GET">GET</option>
                  <option value="POST">POST</option>
                  <option value="PUT">PUT</option>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Path</label>
                <input
                  class="input mono"
                  value={invokePath}
                  onInput={(e: Event) => invokePath.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Request Body</label>
              <textarea
                class="input mono"
                rows={3}
                value={invokeBody}
                onInput={(e: Event) => invokeBody.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <Show when={() => invokeResult() !== null}>
              {() => (
                <div style="display: flex; flex-direction: column; gap: 8px">
                  <div class="row" style="gap: 8px">
                    <span class="badge badge-sage mono">{() => `HTTP ${invokeResult()!.status}`}</span>
                    <span class="badge badge-accent mono">
                      {() => fmtLatency(invokeResult()!.duration_us)}
                    </span>
                    <span class="badge badge-muted mono">
                      {() => `${invokeResult()!.fuel_consumed.toLocaleString()} fuel`}
                    </span>
                  </div>
                  <pre class="code-box mono">{() => invokeResult()!.body || "(empty body)"}</pre>
                </div>
              )}
            </Show>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => invokeOpen.set(false)}>
                Close
              </button>
              <button type="submit" class="btn btn-primary" disabled={invokeBusy}>
                <Play size={12} />
                <span>{() => (invokeBusy() ? "Executing…" : "Run in Wasmtime")}</span>
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}
