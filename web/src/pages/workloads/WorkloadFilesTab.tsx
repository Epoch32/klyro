import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  ArrowUp,
  Download,
  FileCode2,
  FilePlus,
  Folder,
  FolderPlus,
  Loader2,
  RefreshCw,
  Trash2,
  Upload
} from "lucide-react";
import {
  type WorkloadFileEntry,
  type WorkloadFileRoot,
  workloadExtrasApi
} from "../../apiWorkloadExtras";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { canOperate, fmtAgo, fmtMem, refreshCore } from "../../store";
import { WorkloadFileEditorModal } from "./WorkloadFileEditorModal";

interface Crumb {
  label: string;
  path: string;
}

export function WorkloadFilesTab(props: { workloadId: string }) {
  const roots = signal<WorkloadFileRoot[]>([]);
  const activeRootId = signal<string>("");
  const curPath = signal<string>("");
  const entries = signal<WorkloadFileEntry[]>([]);
  const loading = signal<boolean>(true);
  const uploading = signal<boolean>(false);

  const editorOpen = signal<boolean>(false);
  const editorPath = signal<string>("");
  const editorContent = signal<string>("");
  const editorSavedContent = signal<string>("");
  const editorWritable = signal<boolean>(false);

  const createMode = signal<"file" | "dir" | null>(null);
  const createName = signal<string>("");
  const createBusy = signal<boolean>(false);
  const quickShareBusy = signal<boolean>(false);

  let uploadInput: HTMLInputElement | null = null;

  const activeRoot = computed<WorkloadFileRoot | null>(
    () => roots().find((r) => r.id === activeRootId()) ?? null
  );
  const canWrite = computed<boolean>(() => {
    const r = activeRoot();
    return Boolean(canOperate() && r && r.writable && r.exists);
  });
  const onlyLogsRoot = computed<boolean>(
    () => roots().length > 0 && roots().every((r) => r.kind === "logs")
  );

  const crumbs = computed<Crumb[]>(() => {
    const p = curPath();
    if (!p) return [];
    const parts = p.split("/").filter(Boolean);
    return parts.map((label, idx) => ({
      label,
      path: parts.slice(0, idx + 1).join("/")
    }));
  });

  function joinPath(name: string): string {
    const base = curPath();
    return base ? `${base}/${name}` : name;
  }

  async function loadDir(rootId: string, path: string) {
    if (!rootId) return;
    loading.set(true);
    try {
      const res = await workloadExtrasApi.listFiles(props.workloadId, rootId, path);
      activeRootId.set(rootId);
      curPath.set(res.path);
      entries.set(res.entries);
    } catch (err: any) {
      entries.set([]);
      toast.error(err?.message || "Failed to list directory");
    } finally {
      loading.set(false);
    }
  }

  async function initRoots() {
    loading.set(true);
    try {
      const res = await workloadExtrasApi.fileRoots(props.workloadId);
      roots.set(res.roots);
      const preferred =
        res.roots.find((r) => r.id === activeRootId() && r.exists) ||
        res.roots.find((r) => r.kind === "rootfs" && r.exists) ||
        res.roots.find((r) => r.kind === "mount" && r.exists) ||
        res.roots.find((r) => r.exists) ||
        res.roots[0];
      if (preferred) {
        activeRootId.set(preferred.id);
        if (preferred.exists) {
          await loadDir(preferred.id, "");
        } else {
          entries.set([]);
          loading.set(false);
        }
      } else {
        loading.set(false);
      }
    } catch (err: any) {
      toast.error(err?.message || "Failed to load workload file roots");
      loading.set(false);
    }
  }

  function selectRoot(r: WorkloadFileRoot) {
    activeRootId.set(r.id);
    curPath.set("");
    if (r.exists) {
      void loadDir(r.id, "");
    } else {
      entries.set([]);
    }
  }

  function goUp() {
    const parts = curPath().split("/").filter(Boolean);
    parts.pop();
    void loadDir(activeRootId(), parts.join("/"));
  }

  async function openEntry(entry: WorkloadFileEntry) {
    if (entry.is_dir) {
      await loadDir(activeRootId(), entry.path);
      return;
    }
    try {
      const res = await workloadExtrasApi.readFile(props.workloadId, activeRootId(), entry.path);
      editorPath.set(res.path);
      editorContent.set(res.content);
      editorSavedContent.set(res.content);
      editorWritable.set(Boolean(res.writable && canOperate()));
      editorOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Unable to open file in text editor");
    }
  }

  async function submitCreate(e: Event) {
    e.preventDefault();
    const mode = createMode();
    const clean = createName().trim().replace(/^\/+|\/+$/g, "");
    if (!mode || !clean) return;
    const full = joinPath(clean);
    createBusy.set(true);
    try {
      if (mode === "dir") {
        await workloadExtrasApi.mkdir(props.workloadId, activeRootId(), full);
        toast.success(`Created folder '${clean}'`);
        createMode.set(null);
        await loadDir(activeRootId(), curPath());
      } else {
        await workloadExtrasApi.writeFile(props.workloadId, activeRootId(), full, "");
        createMode.set(null);
        await loadDir(activeRootId(), curPath());
        editorPath.set(full);
        editorContent.set("");
        editorSavedContent.set("");
        editorWritable.set(true);
        editorOpen.set(true);
      }
    } catch (err: any) {
      toast.error(err?.message || "Operation failed");
    } finally {
      createBusy.set(false);
    }
  }

  async function handleUploadChange(e: Event) {
    const input = e.target as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file) return;
    uploading.set(true);
    try {
      const target = joinPath(file.name);
      const res = await workloadExtrasApi.uploadFile(
        props.workloadId,
        activeRootId(),
        target,
        file
      );
      toast.success(`Uploaded '${file.name}' (${fmtMem(res.size)})`);
      await loadDir(activeRootId(), curPath());
    } catch (err: any) {
      toast.error(err?.message || "Upload failed");
    } finally {
      uploading.set(false);
    }
  }

  async function handleDelete(entry: WorkloadFileEntry) {
    const ok = await askConfirm({
      title: `Delete ${entry.is_dir ? "folder" : "file"} '${entry.name}'?`,
      description: entry.is_dir
        ? `Permanently deletes '${entry.path}' and everything inside it.`
        : `Permanently deletes '${entry.path}' from this workload filesystem.`,
      confirmLabel: "Delete",
      danger: true
    });
    if (!ok) return;
    try {
      await workloadExtrasApi.deleteFile(props.workloadId, activeRootId(), entry.path);
      toast.info(`Deleted '${entry.name}'`);
      await loadDir(activeRootId(), curPath());
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete item");
    }
  }

  async function handleQuickShare(restartNow: boolean) {
    quickShareBusy.set(true);
    try {
      const res = await workloadExtrasApi.quickShareMount(props.workloadId, {
        guest_path: "/mnt/shared",
        restart_now: restartNow
      });
      await refreshCore();
      await initRoots();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create shared folder");
    } finally {
      quickShareBusy.set(false);
    }
  }

  void initRoots();

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
      <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
        <div>
          <div class="panel-title">Workload File Browser &amp; Live Editor</div>
          <div class="panel-sub">
            Browse, edit configs (up to 1 MiB), upload (up to 50 MiB), and download files from LXC
            rootfs, attached mounts, and host logs.
          </div>
        </div>
        <div class="row" style="gap: 6px; flex-wrap: wrap">
          <button
            type="button"
            class="btn btn-sm"
            disabled={loading}
            onClick={() => void loadDir(activeRootId(), curPath())}
          >
            <RefreshCw size={12} />
            <span>Refresh</span>
          </button>
          <Show when={canWrite}>
            {() => (
              <>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => {
                    createName.set("");
                    createMode.set("file");
                  }}
                >
                  <FilePlus size={12} />
                  <span>New File</span>
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => {
                    createName.set("");
                    createMode.set("dir");
                  }}
                >
                  <FolderPlus size={12} />
                  <span>New Folder</span>
                </button>
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={uploading}
                  onClick={() => uploadInput?.click()}
                >
                  {() =>
                    uploading() ? <Loader2 size={12} class="spin" /> : <Upload size={12} />
                  }
                  <span>{() => (uploading() ? "Uploading…" : "Upload")}</span>
                </button>
                <input
                  ref={(el: HTMLInputElement) => {
                    uploadInput = el;
                  }}
                  type="file"
                  style="display: none"
                  onChange={(e: Event) => void handleUploadChange(e)}
                />
              </>
            )}
          </Show>
        </div>
      </div>

      <div class="row" style="gap: 6px; flex-wrap: wrap">
        <For<WorkloadFileRoot> each={roots} by={(r) => `${r.id}:${r.exists}:${activeRootId() === r.id}`}>
          {(r) => (
            <button
              type="button"
              class={() => (activeRootId() === r.id ? "btn btn-primary btn-sm" : "btn btn-sm")}
              onClick={() => selectRoot(r)}
            >
              <Folder size={12} />
              <span>{r.label}</span>
              {!r.writable ? <span class="badge badge-muted">RO</span> : null}
              {!r.exists ? <span class="badge badge-warn">Not mounted</span> : null}
            </button>
          )}
        </For>
      </div>

      <Show when={onlyLogsRoot}>
        {() => (
          <div
            class="row"
            style="justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; padding: 10px 12px; border: 1px solid var(--border); border-radius: var(--radius-sm)"
          >
            <div class="panel-sub" style="flex: 1; min-width: 240px">
              {"This workload uses a block disk image rather than a host rootfs directory. Create a dedicated shared folder or attach a mount in "}
              <strong>Resources &amp; Mounts</strong>
              {" to browse and edit files directly from here."}
            </div>
            <Show when={canOperate}>
              {() => (
                <div class="row" style="gap: 6px; flex-wrap: wrap">
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={quickShareBusy}
                    onClick={() => void handleQuickShare(false)}
                  >
                    <FolderPlus size={12} />
                    <span>Create Folder (/mnt/shared)</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={quickShareBusy}
                    onClick={() => void handleQuickShare(true)}
                  >
                    {() =>
                      quickShareBusy() ? (
                        <Loader2 size={12} class="spin" />
                      ) : (
                        <FolderPlus size={12} />
                      )
                    }
                    <span>{() => (quickShareBusy() ? "Applying…" : "Create & Restart VM")}</span>
                  </button>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>

      <div
        class="row"
        style="justify-content: space-between; align-items: center; gap: 8px; flex-wrap: wrap; padding: 8px 12px; background: var(--surface-2); border: 1px solid var(--border); border-radius: var(--radius-sm)"
      >
        <div class="row mono" style="gap: 4px; flex-wrap: wrap; font-size: 12px">
          <button
            type="button"
            class="btn btn-ghost btn-sm mono"
            onClick={() => void loadDir(activeRootId(), "")}
          >
            /
          </button>
          <For<Crumb> each={crumbs} by={(c) => c.path}>
            {(c) => (
              <>
                <span style="color: var(--text-dim)">/</span>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm mono"
                  onClick={() => void loadDir(activeRootId(), c.path)}
                >
                  {c.label}
                </button>
              </>
            )}
          </For>
        </div>
        <Show when={() => Boolean(curPath())}>
          {() => (
            <button type="button" class="btn btn-sm" onClick={goUp}>
              <ArrowUp size={12} />
              <span>Up</span>
            </button>
          )}
        </Show>
      </div>

      <div class="table-shell">
        <Show
          when={() => activeRoot()?.exists ?? false}
          fallback={
            <div class="empty">
              Selected root path does not exist on the host yet. Start the workload or mount the
              storage first.
            </div>
          }
        >
          {() => (
            <Show
              when={() => entries().length > 0 || loading()}
              fallback={<div class="empty">This directory is empty.</div>}
            >
              {() => (
                <table>
                  <thead>
                    <tr>
                      <th>Name</th>
                      <th>Mode</th>
                      <th>Size</th>
                      <th>Modified</th>
                      <th style="text-align: right">Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For<WorkloadFileEntry>
                      each={entries}
                      by={(e) => `${e.path}:${e.size}:${e.modified_epoch}`}
                    >
                      {(entry) => (
                        <tr>
                          <td>
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm mono"
                              style="padding: 2px 6px; font-weight: 600"
                              onClick={() => void openEntry(entry)}
                            >
                              {entry.is_dir ? (
                                <Folder size={13} color="#b4a7e8" />
                              ) : (
                                <FileCode2 size={13} color="#8fb4a4" />
                              )}
                              <span>{entry.name}</span>
                              {entry.is_symlink ? (
                                <span class="badge badge-muted">link</span>
                              ) : null}
                            </button>
                          </td>
                          <td class="mono" style="color: var(--text-dim)">
                            {entry.mode}
                          </td>
                          <td class="mono">{entry.is_dir ? "—" : fmtMem(entry.size)}</td>
                          <td class="mono" style="color: var(--text-dim)">
                            {entry.modified_epoch ? fmtAgo(entry.modified_epoch * 1000) : "—"}
                          </td>
                          <td>
                            <div class="row" style="justify-content: flex-end; gap: 4px">
                              {!entry.is_dir ? (
                                <>
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    onClick={() => void openEntry(entry)}
                                  >
                                    {() => (canWrite() ? "Edit" : "View")}
                                  </button>
                                  <a
                                    class="btn btn-sm"
                                    href={workloadExtrasApi.downloadUrl(
                                      props.workloadId,
                                      activeRootId(),
                                      entry.path
                                    )}
                                    download={entry.name}
                                  >
                                    <Download size={12} />
                                  </a>
                                </>
                              ) : null}
                              <Show when={canWrite}>
                                {() => (
                                  <button
                                    type="button"
                                    class="btn btn-danger btn-sm"
                                    onClick={() => void handleDelete(entry)}
                                  >
                                    <Trash2 size={12} />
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
              )}
            </Show>
          )}
        </Show>
      </div>

      <WorkloadFileEditorModal
        workloadId={props.workloadId}
        rootId={activeRootId}
        open={editorOpen}
        path={editorPath}
        content={editorContent}
        savedContent={editorSavedContent}
        writable={editorWritable}
        onSaved={() => loadDir(activeRootId(), curPath())}
      />

      <Modal open={() => createMode() !== null} onOpenChange={(v) => !v && createMode.set(null)} size="sm">
        {() => (
          <form class="dialog-form" onSubmit={(e) => void submitCreate(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">
                {() => (createMode() === "dir" ? "Create New Folder" : "Create New File")}
              </h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => createMode.set(null)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">
                {() => (createMode() === "dir" ? "Folder Name" : "File Name")}
              </label>
              <input
                class="input mono"
                required
                placeholder={() => (createMode() === "dir" ? "conf.d" : "nginx.conf")}
                value={createName}
                onInput={(e: Event) => createName.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => createMode.set(null)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={createBusy}>
                {() => (createMode() === "dir" ? "Create Folder" : "Create & Edit")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </section>
  );
}
