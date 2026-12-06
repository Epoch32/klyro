import { computed, For, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { Modal } from "../components/Modal";
import { Check, Download, HardDrive, Layers, Plus, Trash2 } from "lucide-react";
import {
  api,
  type CatalogImage,
  type LocalImageInfo,
  type StoragePoolInfo
} from "../api";
import { askConfirm } from "../components/ConfirmDialog";
import {
  canOperate,
  fmtAgo,
  fmtMem,
  isAdmin,
  refreshStorage,
  storage,
  taskDrawerOpen
} from "../store";
import { createUrlTab } from "../utils/urlTab";
import { NodeDisksTab } from "./nodes/NodeDisksTab";

export function StoragePage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("pools", ["pools", "disks"]);
  const kindFilter = signal<"all" | "vm" | "lxc" | "oci">("all");
  const customOpen = signal(false);
  const customName = signal("");
  const customUrl = signal("");
  const busy = signal(false);

  const filteredCatalog = computed<CatalogImage[]>(() => {
    const f = kindFilter();
    return storage().catalog.filter((c) => f === "all" || c.kind === f);
  });

  async function handlePull(catalogId: string, url = "") {
    busy.set(true);
    try {
      await api.pullImage(catalogId, url);
      toast.info(`Started pulling '${catalogId}' — follow progress in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || `Failed to pull '${catalogId}'`);
    } finally {
      busy.set(false);
    }
  }

  async function handleCustomPull(e: Event) {
    e.preventDefault();
    const name = customName().trim();
    const url = customUrl().trim();
    if (!name || !url) {
      toast.error("Filename and download URL are required");
      return;
    }
    customOpen.set(false);
    await handlePull(name, url);
    customName.set("");
    customUrl.set("");
  }

  async function handleDelete(name: string) {
    const ok = await askConfirm({
      title: `Delete local image '${name}'?`,
      description:
        "Removes this downloaded base image or ISO from disk. Existing VMs use isolated copies and are not affected.",
      confirmLabel: "Delete Image",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteImage(name);
      await refreshStorage();
      toast.info(`Deleted image '${name}'`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${name}'`);
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Storage &amp; Images</h1>
          <p class="page-subtitle">
            Local storage pools, downloaded VM images &amp; ISOs, and curated upstream templates.
          </p>
        </div>
        <Show when={canOperate}>
          {() => (
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => customOpen.set(true)}
            >
              <Plus size={14} />
              <span>Pull Custom URL</span>
            </button>
          )}
        </Show>
      </header>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "pools",
            label: "Pools & Images",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Host Storage Pools */}
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <HardDrive size={15} />
            <div>
              <div class="panel-title">Host Storage Pools</div>
              <div class="panel-sub mono">
                {() => `Image store: ${storage().images_dir || "/var/lib/nexus/images"}`}
              </div>
            </div>
          </div>
          <span class="panel-sub mono">{() => `${storage().pools.length} filesystem(s)`}</span>
        </div>

        <div class="pool-grid">
          <For<StoragePoolInfo>
            each={() => storage().pools}
            by={(p) => p.mountpoint}
            fallback={<div class="empty">No local block filesystems detected.</div>}
          >
            {(p) => {
              const pct = Math.round(p.used_pct);
              const tone = pct > 85 ? "rose" : pct > 70 ? "peach" : "sage";
              return (
                <div class="pool-card">
                  <div class="row" style="justify-content: space-between">
                    <span class="mono" style="font-weight: 700">
                      {p.mountpoint}
                    </span>
                    <span class="badge badge-muted mono">{p.fstype}</span>
                  </div>
                  <div class="panel-sub mono">{p.name}</div>
                  <div class="meter" style="margin-top: 8px">
                    <div class={`meter-fill ${tone}`} style={`width: ${Math.min(100, pct)}%`} />
                  </div>
                  <div class="meter-label mono" style="margin-top: 6px">
                    <span>{`${fmtMem(p.used_bytes)} used of ${fmtMem(p.total_bytes)}`}</span>
                    <span>{`${pct}%`}</span>
                  </div>
                </div>
              );
            }}
          </For>
        </div>
      </section>

      {/* Local Downloaded Images */}
      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <Layers size={15} />
            <span class="panel-title">Local Image &amp; ISO Library</span>
          </div>
          <span class="panel-sub mono">{() => `${storage().local_images.length} file(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Filename</th>
              <th>Kind</th>
              <th>Size</th>
              <th>Updated</th>
              <th style="width: 72px" />
            </tr>
          </thead>
          <tbody>
            <For<LocalImageInfo>
              each={() => storage().local_images}
              by={(img) => img.name}
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">
                      No local images downloaded yet — pull one from the catalog below.
                    </div>
                  </td>
                </tr>
              }
            >
              {(img) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {img.name}
                  </td>
                  <td>
                    <span class="badge badge-accent">{img.kind}</span>
                  </td>
                  <td class="mono">{fmtMem(img.size_bytes)}</td>
                  <td class="mono">{fmtAgo(img.modified_ms)}</td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          style="color: var(--rose)"
                          title="Delete image"
                          onClick={() => void handleDelete(img.name)}
                        >
                          <Trash2 size={14} />
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      {/* Curated Upstream Image Catalog */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Image &amp; Template Catalog</div>
            <div class="panel-sub">
              Official cloud images, LXC rootfs templates, and OCI presets ready to pull.
            </div>
          </div>
          <div class="pills">
            <button
              type="button"
              class={() => (kindFilter() === "all" ? "pill active" : "pill")}
              onClick={() => kindFilter.set("all")}
            >
              All
            </button>
            <button
              type="button"
              class={() => (kindFilter() === "vm" ? "pill active" : "pill")}
              onClick={() => kindFilter.set("vm")}
            >
              VM Cloud / ISO
            </button>
            <button
              type="button"
              class={() => (kindFilter() === "lxc" ? "pill active" : "pill")}
              onClick={() => kindFilter.set("lxc")}
            >
              LXC
            </button>
            <button
              type="button"
              class={() => (kindFilter() === "oci" ? "pill active" : "pill")}
              onClick={() => kindFilter.set("oci")}
            >
              OCI
            </button>
          </div>
        </div>

        <div class="catalog-grid">
          <For<CatalogImage> each={filteredCatalog} by={(c) => `${c.id}:${c.installed}`}>
            {(c) => (
              <div class="catalog-card">
                <div class="row" style="justify-content: space-between; align-items: flex-start">
                  <div style="font-weight: 700">{c.label}</div>
                  <span
                    class={
                      c.kind === "vm"
                        ? "badge badge-accent"
                        : c.kind === "lxc"
                          ? "badge badge-sage"
                          : "badge badge-peach"
                    }
                  >
                    {c.kind.toUpperCase()}
                  </span>
                </div>
                <p class="panel-sub" style="margin-top: 6px; flex: 1">
                  {c.description}
                </p>
                <div
                  class="row"
                  style="justify-content: space-between; margin-top: 12px; padding-top: 10px; border-top: 1px solid var(--border)"
                >
                  <span class="panel-sub mono">{c.approx_size}</span>
                  {c.installed ? (
                    <span class="badge badge-sage">
                      <Check size={12} />
                      <span>Ready</span>
                    </span>
                  ) : (
                    <Show when={canOperate}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-sm"
                          disabled={busy}
                          onClick={() => void handlePull(c.id)}
                        >
                          <Download size={13} />
                          <span>Pull</span>
                        </button>
                      )}
                    </Show>
                  )}
                </div>
              </div>
            )}
          </For>
        </div>
      </section>
              </div>
            )
          },
          {
            value: "disks",
            label: "Disks & NVMe",
            content: () => <NodeDisksTab />
          }
        ]}
      />

      {/* Custom URL Pull Dialog */}
      <Modal open={customOpen} onOpenChange={(v) => customOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCustomPull(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Pull Custom Image or ISO</h2>
                <p class="panel-sub">
                  Download any qcow2, raw, or ISO file directly into this node’s image store.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => customOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">Local Filename</label>
              <input
                class="input mono"
                placeholder="fedora-41-cloud.qcow2"
                value={customName}
                onInput={(e: Event) => customName.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="field">
              <label class="field-label">HTTPS Download URL</label>
              <input
                class="input mono"
                placeholder="https://download.fedoraproject.org/..."
                value={customUrl}
                onInput={(e: Event) => customUrl.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => customOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Download to Node
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}
