import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Download,
  Package,
  Plus,
  RefreshCw,
  Shield,
  Trash2
} from "lucide-react";
import {
  api,
  type AptInstalledPkg,
  type AptUpgradablePkg,
  type HostPackagesSnapshot
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { hostRev, isAdmin, taskDrawerOpen } from "../../store";

function fmtSizeKib(kib: number): string {
  if (kib >= 1024 * 1024) return `${(kib / (1024 * 1024)).toFixed(2)} GiB`;
  if (kib >= 1024) return `${(kib / 1024).toFixed(1)} MiB`;
  return `${kib} KiB`;
}

const INSTALLED_LIMIT = 150;

export function NodePackagesTab() {
  const snap = signal<HostPackagesSnapshot | null>(null);
  const loading = signal(true);
  const view = signal<"upgradable" | "installed">("upgradable");
  const query = signal("");
  const selected = signal<string[]>([]);
  const actionBusy = signal(false);

  // Install Package modal
  const installOpen = signal(false);
  const installInput = signal("");

  async function refresh() {
    loading.set(true);
    try {
      const res = await api.listPackages();
      snap.set(res);
    } catch (err: any) {
      toast.error(err?.message || "Failed to query APT packages");
    } finally {
      loading.set(false);
    }
  }

  async function handleAptRefresh() {
    actionBusy.set(true);
    try {
      await api.refreshPackages();
      toast.info("Refreshing APT package lists — watch progress in Activity");
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to run apt-get update");
    } finally {
      actionBusy.set(false);
    }
  }

  async function handleUpgrade(pkgs: string[], fullUpgrade = false) {
    const label =
      pkgs.length > 0
        ? `Upgrade ${pkgs.length} selected package(s)?`
        : fullUpgrade
          ? "Run full OS dist-upgrade?"
          : "Upgrade all upgradable host packages?";
    const ok = await askConfirm({
      title: label,
      description:
        "Runs non-interactive APT upgrade on this host while keeping running VMs and containers intact. Live download and dpkg progress streams in Activity.",
      confirmLabel: "Start Upgrade"
    });
    if (!ok) return;
    actionBusy.set(true);
    try {
      await api.upgradePackages(pkgs, fullUpgrade);
      selected.set([]);
      toast.info("Started package upgrade — watch progress in Activity");
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start package upgrade");
    } finally {
      actionBusy.set(false);
    }
  }

  async function handleInstallSubmit(e: Event) {
    e.preventDefault();
    const pkgs = installInput()
      .split(/[\s,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (pkgs.length === 0) {
      toast.error("Enter one or more Debian package names");
      return;
    }
    actionBusy.set(true);
    try {
      await api.managePackages("install", pkgs);
      installOpen.set(false);
      installInput.set("");
      toast.info(`Installing ${pkgs.join(", ")} — watch progress in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to install package(s)");
    } finally {
      actionBusy.set(false);
    }
  }

  async function handleRemove(name: string) {
    const ok = await askConfirm({
      title: `Remove package '${name}'?`,
      description: `Runs 'apt-get remove -y ${name}' on this host.`,
      confirmLabel: "Remove Package",
      danger: true,
      requireText: name
    });
    if (!ok) return;
    actionBusy.set(true);
    try {
      await api.managePackages("remove", [name]);
      toast.info(`Removing ${name} — watch progress in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || `Failed to remove ${name}`);
    } finally {
      actionBusy.set(false);
    }
  }

  async function handleAutoremove() {
    const ok = await askConfirm({
      title: "Run apt-get autoremove?",
      description: "Removes orphaned dependency packages that are no longer needed by installed software.",
      confirmLabel: "Run Autoremove"
    });
    if (!ok) return;
    actionBusy.set(true);
    try {
      await api.managePackages("autoremove", []);
      toast.info("Running autoremove — watch progress in Activity");
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Autoremove failed");
    } finally {
      actionBusy.set(false);
    }
  }

  function toggleSelect(name: string) {
    selected.update((prev) =>
      prev.includes(name) ? prev.filter((x) => x !== name) : [...prev, name]
    );
  }

  const filteredUpgradable = computed<AptUpgradablePkg[]>(() => {
    const q = query().trim().toLowerCase();
    return (snap()?.upgradable ?? []).filter(
      (p) => !q || p.name.toLowerCase().includes(q) || p.origin.toLowerCase().includes(q)
    );
  });

  let lastHostRev = hostRev();
  effect(() => {
    const rev = hostRev();
    if (rev !== lastHostRev) {
      lastHostRev = rev;
      void refresh();
    }
  });

  const filteredInstalled = computed<AptInstalledPkg[]>(() => {
    const q = query().trim().toLowerCase();
    const list = (snap()?.installed ?? []).filter(
      (p) => !q || p.name.toLowerCase().includes(q) || p.version.toLowerCase().includes(q)
    );
    return list.slice(0, INSTALLED_LIMIT);
  });

  const totalMatchingInstalled = computed(() => {
    const q = query().trim().toLowerCase();
    return (snap()?.installed ?? []).filter(
      (p) => !q || p.name.toLowerCase().includes(q) || p.version.toLowerCase().includes(q)
    ).length;
  });

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="stat-strip">
        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Upgradable</span>
            <Download size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">{() => snap()?.upgradable.length ?? "—"}</span>
          <span class="stat-hint">Pending APT packages</span>
        </div>

        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Security Updates</span>
            <Shield size={14} color="#e8c49e" />
          </div>
          <span class="stat-val mono">{() => snap()?.security_count ?? "—"}</span>
          <span class="stat-hint">From security pocket</span>
        </div>

        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Installed</span>
            <Package size={14} color="#9ed1b2" />
          </div>
          <span class="stat-val mono">{() => snap()?.installed_count ?? "—"}</span>
          <span class="stat-hint">Debian packages on host</span>
        </div>

        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Reboot Status</span>
            {() => (
              <AlertTriangle size={14} color={snap()?.reboot_required ? "#e8c49e" : "#9ed1b2"} />
            )}
          </div>
          <span class="stat-val">
            {() => (snap()?.reboot_required ? "Required" : "Not Needed")}
          </span>
          <span class="stat-hint">
            {() =>
              snap()?.reboot_required
                ? `${snap()!.reboot_packages.length || 1} package(s) pending reboot`
                : "Running latest kernel & libs"
            }
          </span>
        </div>
      </section>

      <Show when={() => Boolean(snap()?.reboot_required)}>
        {() => (
          <div class="warn-banner">
            <div class="row" style="gap: 8px; align-items: center">
              <AlertTriangle size={15} />
              <strong>Host reboot required to finish applying kernel or library updates.</strong>
            </div>
            <Show when={() => (snap()?.reboot_packages.length ?? 0) > 0}>
              {() => (
                <div class="mono" style="font-size: 12px; opacity: 0.9">
                  {() => `Triggered by: ${snap()!.reboot_packages.join(", ")}`}
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>

      <Show when={() => isAdmin() && view() === "upgradable" && selected().length > 0}>
        {() => (
          <div class="batch-bar">
            <span style="font-weight: 700; font-size: 13px">
              {() => `${selected().length} package(s) selected`}
            </span>
            <div class="row" style="gap: 8px">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={actionBusy}
                onClick={() => void handleUpgrade(selected())}
              >
                <Download size={12} />
                <span>Upgrade Selected</span>
              </button>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => selected.set([])}
              >
                Clear
              </button>
            </div>
          </div>
        )}
      </Show>

      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <input
              class="input"
              style="width: 240px"
              placeholder="Search packages…"
              value={query}
              onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
            />
            <div class="pills">
              <button
                type="button"
                class={() => (view() === "upgradable" ? "pill active" : "pill")}
                onClick={() => view.set("upgradable")}
              >
                {() => `Upgradable (${snap()?.upgradable.length ?? 0})`}
              </button>
              <button
                type="button"
                class={() => (view() === "installed" ? "pill active" : "pill")}
                onClick={() => view.set("installed")}
              >
                {() => `Installed (${snap()?.installed_count ?? 0})`}
              </button>
            </div>
          </div>

          <div class="row" style="gap: 6px">
            <button
              type="button"
              class="btn btn-sm"
              disabled={loading}
              onClick={() => void refresh()}
            >
              <RefreshCw size={12} />
              <span>Re-scan</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={actionBusy}
                    onClick={() => void handleAptRefresh()}
                  >
                    <span>apt update</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={actionBusy}
                    onClick={() => installOpen.set(true)}
                  >
                    <Plus size={12} />
                    <span>Install Package</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={actionBusy}
                    onClick={() => void handleAutoremove()}
                  >
                    <span>Autoremove</span>
                  </button>
                  <Show when={() => (snap()?.upgradable.length ?? 0) > 0}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        disabled={actionBusy}
                        onClick={() => void handleUpgrade([], false)}
                      >
                        <Download size={12} />
                        <span>Upgrade All</span>
                      </button>
                    )}
                  </Show>
                </>
              )}
            </Show>
          </div>
        </div>

        <Show when={() => view() === "upgradable"}>
          {() => (
            <table>
              <thead>
                <tr>
                  <Show when={isAdmin}>{() => <th style="width: 38px" />}</Show>
                  <th>Package</th>
                  <th>Origin</th>
                  <th>Installed</th>
                  <th>Candidate</th>
                  <th style="width: 110px; text-align: right">Action</th>
                </tr>
              </thead>
              <tbody>
                <For<AptUpgradablePkg>
                  each={filteredUpgradable}
                  by={(p) => `${p.name}:${p.installed_version}:${p.candidate_version}:${p.origin}:${p.security}`}
                  fallback={
                    <tr>
                      <td colSpan={6}>
                        <div class="empty">
                          {() =>
                            loading()
                              ? "Checking APT packages…"
                              : "All host packages are up to date."
                          }
                        </div>
                      </td>
                    </tr>
                  }
                >
                  {(p) => (
                    <tr>
                      <Show when={isAdmin}>
                        {() => (
                          <td>
                            <input
                              type="checkbox"
                              class="row-check"
                              checked={() => selected().includes(p.name)}
                              onChange={() => toggleSelect(p.name)}
                            />
                          </td>
                        )}
                      </Show>
                      <td class="mono" style="font-weight: 700">
                        {p.name}
                      </td>
                      <td>
                        <span class={p.security ? "badge badge-peach" : "badge badge-muted"}>
                          {p.security ? "security" : p.origin}
                        </span>
                      </td>
                      <td class="mono panel-sub">{p.installed_version || "—"}</td>
                      <td class="mono" style="color: var(--sage)">
                        {p.candidate_version}
                      </td>
                      <td style="text-align: right">
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-sm"
                              disabled={actionBusy}
                              onClick={() => void handleUpgrade([p.name])}
                            >
                              Upgrade
                            </button>
                          )}
                        </Show>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          )}
        </Show>

        <Show when={() => view() === "installed"}>
          {() => (
            <>
              <table>
                <thead>
                  <tr>
                    <th>Package</th>
                    <th>Version</th>
                    <th>Arch</th>
                    <th>Size</th>
                    <th style="width: 80px; text-align: right">Action</th>
                  </tr>
                </thead>
                <tbody>
                  <For<AptInstalledPkg>
                    each={filteredInstalled}
                    by={(p) => `${p.name}:${p.version}`}
                    fallback={
                      <tr>
                        <td colSpan={5}>
                          <div class="empty">
                            {() =>
                              loading()
                                ? "Loading installed packages…"
                                : "No installed packages match your search."
                            }
                          </div>
                        </td>
                      </tr>
                    }
                  >
                    {(p) => (
                      <tr>
                        <td class="mono" style="font-weight: 700">
                          {p.name}
                        </td>
                        <td class="mono panel-sub">{p.version}</td>
                        <td class="mono panel-sub">{p.arch}</td>
                        <td class="mono">{fmtSizeKib(p.size_kib)}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-ghost btn-icon"
                                style="color: var(--rose)"
                                title={`Remove ${p.name}`}
                                disabled={actionBusy}
                                onClick={() => void handleRemove(p.name)}
                              >
                                <Trash2 size={13} />
                              </button>
                            )}
                          </Show>
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
              <Show when={() => totalMatchingInstalled() > INSTALLED_LIMIT}>
                {() => (
                  <div class="table-foot">
                    <span>
                      {() =>
                        `Showing first ${INSTALLED_LIMIT} of ${totalMatchingInstalled()} matching packages — narrow with search.`
                      }
                    </span>
                  </div>
                )}
              </Show>
            </>
          )}
        </Show>
      </section>

      <Modal open={installOpen} onOpenChange={(v) => installOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleInstallSubmit(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Install Debian Packages</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => installOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Package Names</label>
              <input
                class="input mono"
                placeholder="htop ncdu tmux jq"
                value={installInput}
                onInput={(e: Event) => installInput.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => installOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={actionBusy}>
                Install via APT
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}
