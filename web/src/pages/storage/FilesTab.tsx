import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Archive,
  ChevronRight,
  Download,
  Edit3,
  Eye,
  File,
  Folder,
  FolderPlus,
  Link2,
  RefreshCw,
  Share2,
  Shield,
  Trash2,
  Upload
} from "lucide-react";
import { nasFilesApi, type NasFileEntry, type NasFileRoot } from "../../api/nasFiles";
import { nasSharesApi } from "../../api/nasShares";
import { askConfirm } from "../../components/ConfirmDialog";
import { fmtAgo, fmtMem, isAdmin } from "../../store";
import { FilePreviewModal } from "./FilePreviewModal";

export function FilesTab() {
  const roots = signal<NasFileRoot[]>([]);
  const activeRoot = signal("");
  const currentPath = signal("");
  const entries = signal<NasFileEntry[]>([]);
  const search = signal("");
  const loading = signal(true);
  const busy = signal(false);
  const dragOver = signal(false);

  const previewTarget = signal<NasFileEntry | null>(null);
  const linkTarget = signal<NasFileEntry | null>(null);

  const filtered = computed(() => {
    const q = search().trim().toLowerCase();
    if (!q) return entries();
    return entries().filter((e) => e.name.toLowerCase().includes(q));
  });

  const breadcrumbs = computed(() => {
    const p = currentPath().trim();
    if (!p) return [];
    const parts = p.split("/").filter(Boolean);
    return parts.map((label, idx) => ({
      label,
      path: parts.slice(0, idx + 1).join("/")
    }));
  });

  async function loadDir(rootId = activeRoot(), path = currentPath()) {
    if (!rootId) return;
    loading.set(true);
    try {
      const res = await nasFilesApi.list(rootId, path);
      entries.set(res.entries);
    } catch (err: any) {
      toast.error(err?.message || "Failed to list directory");
      entries.set([]);
    } finally {
      loading.set(false);
    }
  }

  async function initRoots() {
    loading.set(true);
    try {
      const res = await nasFilesApi.roots();
      roots.set(res.roots);
      if (res.roots.length > 0 && !activeRoot()) {
        activeRoot.set(res.roots[0].id);
        currentPath.set("");
        await loadDir(res.roots[0].id, "");
      }
    } catch (err: any) {
      toast.error(err?.message || "Failed to discover storage roots");
    } finally {
      loading.set(false);
    }
  }

  function selectRoot(id: string) {
    activeRoot.set(id);
    currentPath.set("");
    void loadDir(id, "");
  }

  function navigateTo(rel: string) {
    currentPath.set(rel);
    void loadDir(activeRoot(), rel);
  }

  async function handleMkdir() {
    const name = window.prompt("New folder name:");
    if (!name?.trim()) return;
    const rel = currentPath() ? `${currentPath()}/${name.trim()}` : name.trim();
    busy.set(true);
    try {
      await nasFilesApi.mkdir(activeRoot(), rel);
      toast.success(`Created folder '${name.trim()}'`);
      await loadDir();
    } catch (err: any) {
      toast.error(err?.message || "mkdir failed");
    } finally {
      busy.set(false);
    }
  }

  async function uploadFiles(fileList: FileList | null) {
    if (!fileList || fileList.length === 0 || !activeRoot()) return;
    busy.set(true);
    let okCount = 0;
    try {
      for (let i = 0; i < fileList.length; i++) {
        const f = fileList[i];
        const rel = currentPath() ? `${currentPath()}/${f.name}` : f.name;
        await nasFilesApi.upload(activeRoot(), rel, f);
        okCount++;
      }
      toast.success(`Uploaded ${okCount} file(s)`);
      await loadDir();
    } catch (err: any) {
      toast.error(err?.message || "Upload failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleRename(ent: NasFileEntry) {
    const next = window.prompt(`Rename/move '${ent.rel_path}' to:`, ent.rel_path);
    if (!next?.trim() || next.trim() === ent.rel_path) return;
    busy.set(true);
    try {
      await nasFilesApi.rename(activeRoot(), ent.rel_path, next.trim());
      toast.success("Renamed");
      await loadDir();
    } catch (err: any) {
      toast.error(err?.message || "Rename failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleChmod(ent: NasFileEntry) {
    const mode = window.prompt(`File permissions for '${ent.name}' (e.g. 0644 or 0755):`, ent.mode_octal);
    if (!mode?.trim()) return;
    busy.set(true);
    try {
      await nasFilesApi.chmod(activeRoot(), ent.rel_path, mode.trim());
      toast.success(`Updated mode to ${mode.trim()}`);
      await loadDir();
    } catch (err: any) {
      toast.error(err?.message || "chmod failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleExtract(ent: NasFileEntry) {
    busy.set(true);
    try {
      const res = await nasFilesApi.extract(activeRoot(), ent.rel_path, currentPath());
      toast.success(res.message);
      await loadDir();
    } catch (err: any) {
      toast.error(err?.message || "Extract failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(ent: NasFileEntry) {
    const ok = await askConfirm({
      title: `Delete '${ent.name}'?`,
      description: ent.is_dir
        ? "Recursively deletes this directory and all contents inside it."
        : "Permanently deletes this file from storage.",
      confirmLabel: "Delete",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      await nasFilesApi.remove(activeRoot(), ent.rel_path);
      toast.info(`Deleted '${ent.name}'`);
      await loadDir();
    } catch (err: any) {
      toast.error(err?.message || "Delete failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleQuickShareCurrentDir() {
    const rootObj = roots().find((r) => r.id === activeRoot());
    if (!rootObj) return;
    const fullPath = currentPath() ? `${rootObj.path}/${currentPath()}` : rootObj.path;
    const defaultSlug = (currentPath().split("/").pop() || rootObj.id.split(":").pop() || "share")
      .replace(/[^a-zA-Z0-9_-]/g, "-")
      .slice(0, 32);
    const id = window.prompt(`Quick-share '${fullPath}' over SMB + WebDAV as share ID:`, defaultSlug);
    if (!id?.trim()) return;
    busy.set(true);
    try {
      const res = await nasSharesApi.upsertShare({
        id: id.trim(),
        name: id.trim(),
        path: fullPath,
        comment: "Shared from Klyro File Manager",
        enabled: true,
        smb_enabled: true,
        smb_guest_ok: false,
        smb_read_only: false,
        smb_time_machine: false,
        smb_valid_users: [],
        nfs_enabled: false,
        nfs_allowed_cidrs: [],
        nfs_read_only: false,
        nfs_root_squash: true,
        webdav_enabled: true,
        webdav_read_only: false
      });
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Quick share failed");
    } finally {
      busy.set(false);
    }
  }

  void initRoots();

  return (
    <div style="display: flex; flex-direction: column; gap: 14px">
      <section class="panel" style="padding: 14px 18px; display: flex; flex-direction: column; gap: 10px">
        <div class="panel-header">
          <div class="pills" style="flex-wrap: wrap">
            <For<NasFileRoot>
              each={roots}
              by={(r) => `${r.id}:${activeRoot() === r.id}`}
            >
              {(r) => (
                <button
                  type="button"
                  class={() => (activeRoot() === r.id ? "pill active" : "pill")}
                  onClick={() => selectRoot(r.id)}
                >
                  {r.label}
                </button>
              )}
            </For>
          </div>
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <Show when={isAdmin}>
              {() => (
                <>
                  <label class="btn btn-primary btn-sm" style="cursor: pointer">
                    <Upload size={12} />
                    <span>Upload</span>
                    <input
                      type="file"
                      multiple
                      style="display: none"
                      onChange={(e: Event) => {
                        const el = e.target as HTMLInputElement;
                        void uploadFiles(el.files);
                        el.value = "";
                      }}
                    />
                  </label>
                  <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void handleMkdir()}>
                    <FolderPlus size={12} />
                    <span>New Folder</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void handleQuickShareCurrentDir()}
                  >
                    <Share2 size={12} />
                    <span>Share Folder</span>
                  </button>
                </>
              )}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void loadDir()}>
              <RefreshCw size={12} />
            </button>
          </div>
        </div>

        <div class="row" style="justify-content: space-between; gap: 10px; flex-wrap: wrap">
          <div class="row mono" style="gap: 4px; font-size: 12px; flex-wrap: wrap">
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => navigateTo("")}>
              /
            </button>
            <For<{ label: string; path: string }>
              each={breadcrumbs}
              by={(b) => b.path}
            >
              {(b) => (
                <>
                  <ChevronRight size={12} />
                  <button type="button" class="btn btn-ghost btn-sm" onClick={() => navigateTo(b.path)}>
                    {b.label}
                  </button>
                </>
              )}
            </For>
          </div>
          <input
            class="input"
            style="max-width: 220px"
            placeholder="Filter files…"
            value={search}
            onInput={(e: Event) => search.set((e.target as HTMLInputElement).value)}
          />
        </div>
      </section>

      <section
        class="table-shell"
        style={() => (dragOver() ? "outline: 2px dashed var(--accent)" : "")}
        onDragOver={(e: DragEvent) => {
          e.preventDefault();
          if (isAdmin()) dragOver.set(true);
        }}
        onDragLeave={() => dragOver.set(false)}
        onDrop={(e: DragEvent) => {
          e.preventDefault();
          dragOver.set(false);
          if (isAdmin()) void uploadFiles(e.dataTransfer?.files ?? null);
        }}
      >
        <table>
          <thead>
            <tr>
              <th>Name</th>
              <th>Size</th>
              <th>Permissions</th>
              <th>Modified</th>
              <th style="width: 210px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<NasFileEntry>
              each={filtered}
              by={(e) => `${e.rel_path}:${e.size_bytes}:${e.mode_octal}:${e.modified_ms}:${isAdmin()}`}
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">
                      {() => (loading() ? "Loading directory…" : "Empty directory — drop files here to upload.")}
                    </div>
                  </td>
                </tr>
              }
            >
              {(e) => (
                <tr>
                  <td>
                    <button
                      type="button"
                      class="btn btn-ghost btn-sm mono"
                      style="gap: 6px; padding: 2px 4px"
                      onClick={() => (e.is_dir ? navigateTo(e.rel_path) : previewTarget.set(e))}
                    >
                      {e.is_dir ? <Folder size={14} color="#b4a7e8" /> : <File size={14} />}
                      <span>{e.name}</span>
                    </button>
                  </td>
                  <td class="mono">{e.is_dir ? "—" : fmtMem(e.size_bytes)}</td>
                  <td class="mono panel-sub">{e.mode_octal}</td>
                  <td class="mono panel-sub">{fmtAgo(e.modified_ms)}</td>
                  <td style="text-align: right">
                    <div class="row" style="gap: 2px; justify-content: flex-end">
                      {!e.is_dir ? (
                        <>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            title="Preview / edit"
                            onClick={() => previewTarget.set(e)}
                          >
                            <Eye size={13} />
                          </button>
                          <a
                            class="btn btn-ghost btn-sm"
                            title="Download"
                            href={nasFilesApi.downloadUrl(activeRoot(), e.rel_path)}
                          >
                            <Download size={13} />
                          </a>
                        </>
                      ) : null}
                      <Show when={isAdmin}>
                        {() => (
                          <>
                            {!e.is_dir ? (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Create temporary download link"
                                onClick={() => linkTarget.set(e)}
                              >
                                <Link2 size={13} />
                              </button>
                            ) : null}
                            {e.is_archive ? (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Extract archive here"
                                disabled={busy}
                                onClick={() => void handleExtract(e)}
                              >
                                <Archive size={13} />
                              </button>
                            ) : null}
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm"
                              title="Rename / move"
                              disabled={busy}
                              onClick={() => void handleRename(e)}
                            >
                              <Edit3 size={13} />
                            </button>
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm"
                              title="Change permissions"
                              disabled={busy}
                              onClick={() => void handleChmod(e)}
                            >
                              <Shield size={13} />
                            </button>
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm"
                              style="color: var(--rose)"
                              title="Delete"
                              disabled={busy}
                              onClick={() => void handleDelete(e)}
                            >
                              <Trash2 size={13} />
                            </button>
                          </>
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

      <FilePreviewModal
        rootId={activeRoot}
        target={previewTarget}
        linkTarget={linkTarget}
        onSaved={() => void loadDir()}
      />
    </div>
  );
}
