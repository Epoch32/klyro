import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { api, type PendingPackage, type SnapshotItem } from "../../api";
import {
  isAdmin,
  refreshSnapshots,
  runApplyUpdates,
  runCheckUpdates,
  runRollback,
  snapshots,
  updateBusy,
  updateInfo
} from "../../store";

export function NodeSnapshotsTab() {
  const channel = signal("stable");
  const mirrorUrl = signal("");
  const savingChannel = signal(false);

  void refreshSnapshots();

  async function handleSaveChannel(e: Event) {
    e.preventDefault();
    savingChannel.set(true);
    try {
      const res = await api.setUpdateChannel(channel(), mirrorUrl().trim());
      toast.success(`Update channel set to '${res.channel}' (${res.repo_url})`);
      await runCheckUpdates();
    } catch (err: any) {
      toast.error(err?.message || "Failed to switch update channel");
    } finally {
      savingChannel.set(false);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <section class="panel">
        <div class="panel-header">
          <div class="panel-title">Signed Klyro Updates</div>
          <div class="row" style="gap: 6px">
            <button
              type="button"
              class="btn btn-sm"
              disabled={updateBusy}
              onClick={() => void runCheckUpdates()}
            >
              Check Updates
            </button>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={updateBusy}
                  onClick={() => void runApplyUpdates(true)}
                >
                  Apply Klyro Updates
                </button>
              )}
            </Show>
          </div>
        </div>

        <Show when={() => updateInfo() !== null}>
          {() => (
            <div class="kv-grid">
              <div class="kv-item">
                <span class="kv-key">Active Channel</span>
                <span class="kv-val mono">{() => updateInfo()!.channel}</span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Repository URL</span>
                <span class="kv-val mono">{() => updateInfo()!.repo_url}</span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Snapshot Backend</span>
                <span class="kv-val mono">{() => updateInfo()!.snapshot_backend}</span>
              </div>
            </div>
          )}
        </Show>

        <Show when={isAdmin}>
          {() => (
            <form class="row" style="gap: 8px" onSubmit={(e: Event) => void handleSaveChannel(e)}>
              <select
                class="input"
                style="width: 140px"
                value={channel}
                onChange={(e: Event) => channel.set((e.target as HTMLSelectElement).value)}
              >
                <option value="stable">stable</option>
                <option value="testing">testing</option>
                <option value="nightly">nightly</option>
              </select>
              <input
                class="input mono"
                style="flex: 1"
                placeholder="Optional custom APT mirror URL (e.g. https://updates.example.com/apt)"
                value={mirrorUrl}
                onInput={(e: Event) => mirrorUrl.set((e.target as HTMLInputElement).value)}
              />
              <button type="submit" class="btn btn-sm" disabled={savingChannel}>
                Switch Channel
              </button>
            </form>
          )}
        </Show>

        <Show
          when={() => (updateInfo()?.pending.length ?? 0) > 0}
          fallback={
            <div class="empty">
              {() =>
                updateInfo()
                  ? `All Klyro packages are up to date on channel '${updateInfo()!.channel}'.`
                  : "Click Check Updates to query the signed APT repository."
              }
            </div>
          }
        >
          {() => (
            <div class="table-shell">
              <table>
                <thead>
                  <tr>
                    <th>Package</th>
                    <th>Type</th>
                    <th>Installed</th>
                    <th>Candidate</th>
                  </tr>
                </thead>
                <tbody>
                  <For<PendingPackage>
                    each={() => updateInfo()?.pending ?? []}
                    by={(p) =>
                      `${p.name}:${p.current_version}:${p.candidate_version}:${p.is_klyro_package}:${p.requires_reboot}`
                    }
                  >
                    {(p) => (
                      <tr>
                        <td class="mono" style="font-weight: 700">
                          {p.name}
                        </td>
                        <td>
                          <span
                            class={
                              p.is_klyro_package
                                ? "badge badge-accent"
                                : p.requires_reboot
                                  ? "badge badge-peach"
                                  : "badge badge-muted"
                            }
                          >
                            {p.is_klyro_package ? "klyro" : p.requires_reboot ? "reboot" : "os"}
                          </span>
                        </td>
                        <td class="mono panel-sub">{p.current_version}</td>
                        <td class="mono" style="color: var(--sage)">
                          {p.candidate_version}
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          )}
        </Show>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <span class="panel-title">Pre-Upgrade Rootfs Snapshots</span>
          <span class="panel-sub mono">{() => `${snapshots().length} snapshot(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Snapshot ID</th>
              <th>Backend</th>
              <th>Created</th>
              <th style="width: 110px; text-align: right">Action</th>
            </tr>
          </thead>
          <tbody>
            <For<SnapshotItem>
              each={snapshots}
              by={(s) => s.id}
              fallback={
                <tr>
                  <td colSpan={4}>
                    <div class="empty">No rootfs snapshots recorded on this machine.</div>
                  </td>
                </tr>
              }
            >
              {(s) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {s.id}
                  </td>
                  <td class="mono">{s.backend}</td>
                  <td class="mono panel-sub">{s.created}</td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-danger btn-sm"
                          onClick={() => void runRollback(s.id)}
                        >
                          Rollback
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
    </div>
  );
}
