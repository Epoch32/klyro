import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Check, Download, Plus, RefreshCw, Search } from "lucide-react";
import { api, type RegistryItem } from "../../api";
import { canOperate, storage, taskDrawerOpen } from "../../store";

function fmtStars(n: number | null | undefined): string {
  if (!n) return "";
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k ★`;
  return `${n} ★`;
}

export function RegistryBrowser({
  onOpenCustom
}: {
  onOpenCustom?: (kind: "vm" | "lxc" | "oci") => void;
}) {
  const kind = signal<"vm" | "lxc" | "oci">("lxc");
  const query = signal("");
  const items = signal<RegistryItem[]>([]);
  const arch = signal("amd64");
  const loading = signal(false);
  const busyId = signal<string | null>(null);

  // Per-OCI-repo tag selector state
  const tagMap = signal<Record<string, string[]>>({});
  const selectedTag = signal<Record<string, string>>({});
  const loadingTagsFor = signal<string | null>(null);

  // Re-evaluate installed status live whenever local_images updates via SSE!
  const localAliases = computed<Set<string>>(() => {
    const set = new Set<string>();
    for (const img of storage().local_images) {
      set.add(img.name);
      if (img.name.startsWith("docker.io/library/")) {
        set.add(img.name.slice("docker.io/library/".length));
      }
      if (img.name.startsWith("docker.io/")) {
        set.add(img.name.slice("docker.io/".length));
      }
    }
    return set;
  });

  function isItemInstalled(item: RegistryItem, tagOverride?: string): boolean {
    const aliases = localAliases();
    if (item.kind === "oci" && tagOverride && item.source === "hub.docker.com") {
      const repo = item.label;
      const full = repo.includes("/")
        ? `docker.io/${repo}:${tagOverride}`
        : `docker.io/library/${repo}:${tagOverride}`;
      return aliases.has(`${repo}:${tagOverride}`) || aliases.has(full);
    }
    const ociRef = item.download_url.startsWith("oci:") ? item.download_url.slice(4) : "";
    return (
      item.installed ||
      aliases.has(item.filename) ||
      aliases.has(item.id) ||
      (Boolean(ociRef) && aliases.has(ociRef))
    );
  }

  async function loadRegistry(targetKind = kind(), q = query()) {
    loading.set(true);
    try {
      const res = await api.searchImageRegistry(targetKind, q.trim());
      items.set(res.items);
      arch.set(res.arch || "amd64");
    } catch (err: any) {
      toast.error(err?.message || "Failed to query upstream registry");
    } finally {
      loading.set(false);
    }
  }

  function switchKind(next: "vm" | "lxc" | "oci") {
    kind.set(next);
    query.set("");
    void loadRegistry(next, "");
  }

  async function loadTags(repo: string) {
    if (tagMap()[repo]) return;
    loadingTagsFor.set(repo);
    try {
      const res = await api.getOciTags(repo);
      tagMap.update((m) => ({ ...m, [repo]: res.tags }));
      if (!selectedTag()[repo] && res.tags[0]) {
        selectedTag.update((m) => ({ ...m, [repo]: res.tags[0] }));
      }
    } catch (err: any) {
      toast.error(err?.message || `Failed to fetch tags for ${repo}`);
    } finally {
      loadingTagsFor.set(null);
    }
  }

  async function handlePull(item: RegistryItem) {
    let pullId = item.filename || item.id;
    let pullUrl = item.download_url;
    if (item.kind === "oci" && item.source === "hub.docker.com") {
      const tag = selectedTag()[item.label] || "latest";
      const repo = item.label;
      const fullRef = repo.includes("/")
        ? `docker.io/${repo}:${tag}`
        : `docker.io/library/${repo}:${tag}`;
      pullId = `${repo}:${tag}`;
      pullUrl = `oci:${fullRef}`;
    } else if (item.kind === "vm") {
      pullId = item.id;
    }

    busyId.set(item.id);
    try {
      await api.pullImage(pullId, pullUrl);
      toast.info(`Started pulling '${pullId}' — watch progress in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || `Failed to pull '${pullId}'`);
    } finally {
      busyId.set(null);
    }
  }

  const renderedItems = computed<RegistryItem[]>(() => {
    selectedTag();
    tagMap();
    localAliases();
    return items();
  });

  void loadRegistry("lxc", "");

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
      <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
        <div>
          <div class="panel-title">Live Registry &amp; Template Catalog</div>
          <div class="panel-sub">
            {() =>
              kind() === "lxc"
                ? `Full live catalog from images.linuxcontainers.org (${arch()})`
                : kind() === "oci"
                  ? "Live Docker Hub search & tag picker, or paste any ghcr.io / lscr.io / quay.io ref"
                  : "Official upstream VM cloud images & ISOs ready for Cloud Hypervisor and QEMU"
            }
          </div>
        </div>
        <div class="row" style="gap: 8px; flex-wrap: wrap">
          <div class="pills">
            <button
              type="button"
              class={() => (kind() === "vm" ? "pill active" : "pill")}
              onClick={() => switchKind("vm")}
            >
              VM Cloud &amp; ISO
            </button>
            <button
              type="button"
              class={() => (kind() === "lxc" ? "pill active" : "pill")}
              onClick={() => switchKind("lxc")}
            >
              LXC (Full Catalog)
            </button>
            <button
              type="button"
              class={() => (kind() === "oci" ? "pill active" : "pill")}
              onClick={() => switchKind("oci")}
            >
              OCI (Docker Hub)
            </button>
          </div>
          <Show when={() => canOperate() && Boolean(onOpenCustom)}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => onOpenCustom?.(kind())}
              >
                <Plus size={13} />
                <span>
                  {() =>
                    kind() === "vm"
                      ? "Custom VM / ISO"
                      : kind() === "lxc"
                        ? "Custom LXC"
                        : "Custom OCI"
                  }
                </span>
              </button>
            )}
          </Show>
        </div>
      </div>

      {/* Live Search Bar (LXC full catalog & Docker Hub OCI search) */}
      <Show when={() => kind() !== "vm"}>
        {() => (
          <form
            class="row"
            style="gap: 8px; flex-wrap: nowrap"
            onSubmit={(e: Event) => {
              e.preventDefault();
              void loadRegistry(kind(), query());
            }}
          >
            <input
              class="input mono"
              style="flex: 1"
              placeholder={() =>
                kind() === "lxc"
                  ? "Filter 100+ LXC templates (debian, ubuntu, alpine, arch, fedora, rocky…)"
                  : "Search Docker Hub (redis, immich, ollama…) or paste ghcr.io/org/app:tag"
              }
              value={query}
              onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
            />
            <button type="submit" class="btn btn-primary btn-sm" disabled={loading}>
              <Search size={13} />
              <span>{() => (loading() ? "Searching…" : "Search")}</span>
            </button>
            <button
              type="button"
              class="btn btn-sm"
              disabled={loading}
              onClick={() => void loadRegistry(kind(), query())}
            >
              <RefreshCw size={12} />
            </button>
          </form>
        )}
      </Show>

      <div class="row" style="justify-content: space-between">
        <span class="panel-sub mono">
          {() => (loading() ? "Querying registry…" : `${items().length} result(s)`)}
        </span>
      </div>

      <div class="catalog-grid">
        <For<RegistryItem>
          each={renderedItems}
          by={(c) => {
            const tag = selectedTag()[c.label] || "latest";
            const ready = isItemInstalled(c, tag);
            const hasTags = Boolean(tagMap()[c.label]);
            return `${c.id}:${tag}:${ready}:${hasTags}`;
          }}
          fallback={
            <div class="empty" style="grid-column: 1 / -1">
              {() =>
                loading()
                  ? "Fetching catalog from upstream registry…"
                  : "No matching images found — try another search term."
              }
            </div>
          }
        >
          {(c) => {
            const curTag = selectedTag()[c.label] || "latest";
            const ready = isItemInstalled(c, curTag);
            const tags = tagMap()[c.label];
            return (
              <div class="catalog-card">
                <div class="row" style="justify-content: space-between; align-items: flex-start; gap: 6px">
                  <div style="font-weight: 700; word-break: break-word">{c.label}</div>
                  <div class="row" style="gap: 4px; flex-shrink: 0">
                    {c.stars ? (
                      <span class="badge badge-muted mono">{fmtStars(c.stars)}</span>
                    ) : null}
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
                </div>

                <p class="panel-sub" style="margin-top: 6px; flex: 1">
                  {c.description}
                </p>

                {c.kind === "oci" && c.source === "hub.docker.com" ? (
                  <div class="row" style="gap: 6px; margin-top: 10px">
                    {tags ? (
                      <select
                        class="input mono"
                        style="padding: 4px 8px; font-size: 12px; flex: 1"
                        value={curTag}
                        onChange={(e: Event) => {
                          const v = (e.target as HTMLSelectElement).value;
                          selectedTag.update((m) => ({ ...m, [c.label]: v }));
                        }}
                      >
                        {tags.map((t) => (
                          <option value={t}>{t}</option>
                        ))}
                      </select>
                    ) : (
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        style="font-size: 11px; padding: 3px 8px"
                        disabled={() => loadingTagsFor() === c.label}
                        onClick={() => void loadTags(c.label)}
                      >
                        {() =>
                          loadingTagsFor() === c.label ? "Loading tags…" : `Tag: ${curTag} (change)`
                        }
                      </button>
                    )}
                  </div>
                ) : null}

                <div
                  class="row"
                  style="justify-content: space-between; margin-top: 12px; padding-top: 10px; border-top: 1px solid var(--border)"
                >
                  <span class="panel-sub mono">{c.approx_size}</span>
                  {ready ? (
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
                          disabled={() => busyId() === c.id}
                          onClick={() => void handlePull(c)}
                        >
                          <Download size={13} />
                          <span>Pull</span>
                        </button>
                      )}
                    </Show>
                  )}
                </div>
              </div>
            );
          }}
        </For>
      </div>
    </section>
  );
}
