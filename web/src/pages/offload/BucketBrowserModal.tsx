import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, RefreshCw, Trash2, Upload } from "lucide-react";
import { api, type BucketObjectEntry, type S3CacheStats } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { fmtMem, isAdmin, refreshCore } from "../../store";

export function BucketBrowserModal({
  routeId,
  onClose
}: {
  routeId: ReturnType<typeof signal<string | null>>;
  onClose: () => void;
}) {
  const bucketName = signal("");
  const objects = signal<BucketObjectEntry[]>([]);
  const cacheStats = signal<S3CacheStats | null>(null);
  const loading = signal(false);
  const busy = signal(false);

  // Quick upload form
  const keyInput = signal("nexus-test.txt");
  const bodyInput = signal("Hello from Nexus Transparent Cloud Offload!");

  async function refresh(id: string) {
    loading.set(true);
    try {
      const res = await api.listOffloadObjects(id);
      bucketName.set(res.bucket);
      objects.set(res.objects);
      cacheStats.set(res.cache);
    } catch (err: any) {
      toast.error(err?.message || `Failed to list objects for '${id}'`);
    } finally {
      loading.set(false);
    }
  }

  let lastId: string | null = null;
  function ensureLoaded() {
    const id = routeId();
    if (id && id !== lastId) {
      lastId = id;
      void refresh(id);
    }
    if (!id) lastId = null;
  }

  async function handleUpload(e: Event) {
    e.preventDefault();
    const id = routeId();
    const key = keyInput().trim();
    if (!id || !key) return;
    busy.set(true);
    try {
      const res = await api.uploadOffloadObject(id, {
        key,
        content_type: "text/plain; charset=utf-8",
        body_text: bodyInput()
      });
      toast.success(`Uploaded '${res.key}' (${res.size} B) via ${res.backend}`);
      await Promise.all([refresh(id), refreshCore()]);
    } catch (err: any) {
      toast.error(err?.message || "Upload failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(key: string) {
    const id = routeId();
    if (!id) return;
    const ok = await askConfirm({
      title: `Delete '${key}'?`,
      description: "Removes this object from both local NVMe cache and upstream cloud storage.",
      confirmLabel: "Delete Object",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      await api.deleteOffloadObject(id, key);
      toast.info(`Deleted '${key}'`);
      await Promise.all([refresh(id), refreshCore()]);
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${key}'`);
    } finally {
      busy.set(false);
    }
  }

  async function handleClearCache() {
    const id = routeId();
    if (!id) return;
    busy.set(true);
    try {
      const res = await api.clearOffloadCache(id);
      toast.info(`Cleared ${res.cleared} cached object(s) from local NVMe`);
      await Promise.all([refresh(id), refreshCore()]);
    } catch (err: any) {
      toast.error(err?.message || "Failed to clear NVMe cache");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={() => {
        ensureLoaded();
        return routeId() !== null;
      }}
      onOpenChange={(v) => {
        if (!v) onClose();
      }}
      size="wide"
    >
      {() => (
        <div class="dialog-form">
          <div class="dialog-head">
            <div>
              <h2 class="panel-title mono">{() => bucketName() || routeId() || "Bucket Browser"}</h2>
              <p class="panel-sub">
                Objects are transparently cached on NVMe and encrypted before uploading to cloud S3.
              </p>
            </div>
            <div class="row" style="gap: 6px">
              <Show when={isAdmin}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void handleClearCache()}
                  >
                    Flush NVMe Cache
                  </button>
                )}
              </Show>
              <button
                type="button"
                class="btn btn-sm"
                disabled={loading}
                onClick={() => {
                  const id = routeId();
                  if (id) void refresh(id);
                }}
              >
                <RefreshCw size={12} />
                <span>Refresh</span>
              </button>
              <button type="button" class="btn btn-ghost btn-sm" onClick={onClose}>
                ✕
              </button>
            </div>
          </div>

          <Show when={() => cacheStats() !== null}>
            {() => (
              <div class="kv-grid">
                <div class="kv-item">
                  <span class="kv-key">NVMe Cache Used</span>
                  <span class="kv-val mono">
                    {() => `${fmtMem(cacheStats()!.used_bytes)} / ${fmtMem(cacheStats()!.max_bytes)}`}
                  </span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Cache Hits</span>
                  <span class="kv-val mono">{() => String(cacheStats()!.hits)}</span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Cloud Misses</span>
                  <span class="kv-val mono">{() => String(cacheStats()!.misses)}</span>
                </div>
              </div>
            )}
          </Show>

          <Show when={isAdmin}>
            {() => (
              <form class="row" style="gap: 8px" onSubmit={(e: Event) => void handleUpload(e)}>
                <input
                  class="input mono"
                  style="width: 200px"
                  placeholder="path/file.txt"
                  value={keyInput}
                  onInput={(e: Event) => keyInput.set((e.target as HTMLInputElement).value)}
                />
                <input
                  class="input"
                  style="flex: 1"
                  placeholder="Object content to upload through gateway…"
                  value={bodyInput}
                  onInput={(e: Event) => bodyInput.set((e.target as HTMLInputElement).value)}
                />
                <button type="submit" class="btn btn-primary btn-sm" disabled={busy}>
                  <Upload size={12} />
                  <span>Put Object</span>
                </button>
              </form>
            )}
          </Show>

          <div class="table-shell" style="max-height: 300px; overflow-y: auto">
            <table>
              <thead>
                <tr>
                  <th>Object Key</th>
                  <th>Location</th>
                  <th>Size</th>
                  <th style="width: 100px; text-align: right">Actions</th>
                </tr>
              </thead>
              <tbody>
                <For<BucketObjectEntry>
                  each={objects}
                  by={(o) => `${o.key}:${o.in_cache}:${o.size}`}
                  fallback={
                    <tr>
                      <td colSpan={4}>
                        <div class="empty">
                          {() =>
                            loading()
                              ? "Listing objects from NVMe cache and cloud…"
                              : "Bucket is empty — put a test object above to verify end-to-end encryption and tiering."
                          }
                        </div>
                      </td>
                    </tr>
                  }
                >
                  {(o) => (
                    <tr>
                      <td class="mono" style="font-weight: 700">
                        {o.key}
                      </td>
                      <td>
                        <span class={o.in_cache ? "badge badge-sage" : "badge badge-accent"}>
                          {o.in_cache ? "NVMe Hot" : "Cloud Cold"}
                        </span>
                      </td>
                      <td class="mono">{fmtMem(o.size)}</td>
                      <td>
                        <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                          <a
                            href={`/v1/offloads/${encodeURIComponent(routeId() ?? "")}/objects/${o.key.split("/").map(encodeURIComponent).join("/")}`}
                            target="_blank"
                            rel="noopener noreferrer"
                            class="btn btn-ghost btn-icon"
                            title={`Download ${o.key}`}
                          >
                            <Download size={13} />
                          </a>
                          <Show when={isAdmin}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-ghost btn-icon"
                                style="color: var(--rose)"
                                title={`Delete ${o.key}`}
                                onClick={() => void handleDelete(o.key)}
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
          </div>
        </div>
      )}
    </Modal>
  );
}
