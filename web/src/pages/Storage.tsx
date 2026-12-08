import { For, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { Modal } from "../components/Modal";
import { HardDrive, Layers, Trash2 } from "lucide-react";
import {
  api,
  type LocalImageInfo,
  type StoragePoolInfo
} from "../api";
import { askConfirm } from "../components/ConfirmDialog";
import {
  fmtAgo,
  fmtMem,
  isAdmin,
  refreshStorage,
  storage,
  taskDrawerOpen
} from "../store";
import { createUrlTab } from "../utils/urlTab";
import { NodeDisksTab } from "./nodes/NodeDisksTab";
import { FilesTab } from "./storage/FilesTab";
import { IscsiTab } from "./storage/IscsiTab";
import { PoolingTab } from "./storage/PoolingTab";
import { RegistryBrowser } from "./storage/RegistryBrowser";
import { ReplicationTab } from "./storage/ReplicationTab";
import { SharesTab } from "./storage/SharesTab";
import { ZfsTab } from "./storage/ZfsTab";

export function StoragePage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("pools", [
    "pools",
    "disks",
    "zfs",
    "pooling",
    "shares",
    "files",
    "replication",
    "iscsi"
  ]);
  const customOpen = signal(false);
  const customKind = signal<"vm" | "lxc" | "oci">("vm");
  const customName = signal("");
  const customUrl = signal("");
  const busy = signal(false);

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

  function normalizeOciRef(raw: string): string {
    const trimmed = raw.trim().replace(/^oci:/i, "");
    const withTag = trimmed.includes(":") ? trimmed : `${trimmed}:latest`;
    const firstSeg = withTag.split("/")[0] || "";
    const hasRegistry = withTag.includes("/") && (firstSeg.includes(".") || firstSeg.includes(":"));
    if (hasRegistry) return withTag;
    if (withTag.includes("/")) return `docker.io/${withTag}`;
    return `docker.io/library/${withTag}`;
  }

  async function handleCustomPull(e: Event) {
    e.preventDefault();
    const kind = customKind();
    const rawUrl = customUrl().trim();
    if (!rawUrl) {
      toast.error(kind === "oci" ? "OCI image reference is required" : "Download URL is required");
      return;
    }

    if (kind === "oci") {
      const fullRef = normalizeOciRef(rawUrl);
      const label = rawUrl.replace(/^oci:/i, "").trim();
      customOpen.set(false);
      await handlePull(label, `oci:${fullRef}`);
      customName.set("");
      customUrl.set("");
      return;
    }

    let name = customName().trim();
    if (!name) {
      try {
        const seg = new URL(rawUrl).pathname.split("/").filter(Boolean).pop() || "";
        name = seg;
      } catch {
        name = "";
      }
    }
    if (!name) {
      toast.error("Local filename is required");
      return;
    }
    if (kind === "lxc" && !name.endsWith(".tar.xz") && !name.endsWith(".tar.gz")) {
      name = `${name}.tar.xz`;
    }
    customOpen.set(false);
    await handlePull(name, rawUrl);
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
        <h1 class="page-title">Storage &amp; Images</h1>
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
                {() => `Image store: ${storage().images_dir || "/var/lib/klyro/images"}`}
              </div>
            </div>
          </div>
          <span class="panel-sub mono">{() => `${storage().pools.length} filesystem(s)`}</span>
        </div>

        <div class="pool-grid">
          <For<StoragePoolInfo>
            each={() => storage().pools}
            by={(p) => `${p.mountpoint}:${p.fstype}:${p.name}:${p.used_bytes}:${p.total_bytes}:${Math.round(p.used_pct)}`}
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
              by={(img) => `${img.name}:${img.kind}:${img.size_bytes}:${img.modified_ms}`}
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

      {/* Live Upstream Registry & Template Catalog */}
      <RegistryBrowser
        onOpenCustom={(k) => {
          customKind.set(k);
          customOpen.set(true);
        }}
      />
              </div>
            )
          },
          {
            value: "disks",
            label: "Disks & NVMe",
            content: () => (
              <Show when={() => activeTab() === "disks"}>{() => <NodeDisksTab />}</Show>
            )
          },
          {
            value: "zfs",
            label: "ZFS",
            content: () => (
              <Show when={() => activeTab() === "zfs"}>{() => <ZfsTab />}</Show>
            )
          },
          {
            value: "pooling",
            label: "Drive Pooling",
            content: () => (
              <Show when={() => activeTab() === "pooling"}>{() => <PoolingTab />}</Show>
            )
          },
          {
            value: "shares",
            label: "NAS Shares",
            content: () => (
              <Show when={() => activeTab() === "shares"}>{() => <SharesTab />}</Show>
            )
          },
          {
            value: "files",
            label: "File Manager",
            content: () => (
              <Show when={() => activeTab() === "files"}>{() => <FilesTab />}</Show>
            )
          },
          {
            value: "replication",
            label: "Replication",
            content: () => (
              <Show when={() => activeTab() === "replication"}>{() => <ReplicationTab />}</Show>
            )
          },
          {
            value: "iscsi",
            label: "iSCSI SAN",
            content: () => (
              <Show when={() => activeTab() === "iscsi"}>{() => <IscsiTab />}</Show>
            )
          }
        ]}
      />

      {/* Custom Pull Dialog (VM/ISO, LXC rootfs tarball, or OCI image ref) */}
      <Modal open={customOpen} onOpenChange={(v) => customOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCustomPull(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Pull Custom Image, Template, or ISO</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => customOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="pills">
              <button
                type="button"
                class={() => (customKind() === "vm" ? "pill active" : "pill")}
                onClick={() => customKind.set("vm")}
              >
                VM Image / ISO
              </button>
              <button
                type="button"
                class={() => (customKind() === "lxc" ? "pill active" : "pill")}
                onClick={() => customKind.set("lxc")}
              >
                LXC Template (.tar.xz / .tar.gz)
              </button>
              <button
                type="button"
                class={() => (customKind() === "oci" ? "pill active" : "pill")}
                onClick={() => customKind.set("oci")}
              >
                OCI Container Image
              </button>
            </div>

            <div class="field">
              <label class="field-label">
                {() =>
                  customKind() === "oci"
                    ? "OCI Image Reference"
                    : customKind() === "lxc"
                      ? "Rootfs Tarball URL (https://…)"
                      : "Image or ISO Download URL (https://…)"
                }
              </label>
              <input
                class="input mono"
                placeholder={() =>
                  customKind() === "oci"
                    ? "ghcr.io/immich-app/immich-server:release or redis:7-alpine"
                    : customKind() === "lxc"
                      ? "https://images.linuxcontainers.org/images/.../rootfs.tar.xz"
                      : "https://cdimage.debian.org/.../debian-13-amd64-netinst.iso"
                }
                value={customUrl}
                onInput={(e: Event) => customUrl.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <Show when={() => customKind() !== "oci"}>
              {() => (
                <div class="field">
                  <label class="field-label">Local Filename (optional — inferred from URL)</label>
                  <input
                    class="input mono"
                    placeholder={() =>
                      customKind() === "lxc" ? "my-custom-lxc.tar.xz" : "custom-os.iso"
                    }
                    value={customName}
                    onInput={(e: Event) => customName.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              )}
            </Show>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => customOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (customKind() === "oci" ? "Pull OCI Image" : "Download to Node")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}
