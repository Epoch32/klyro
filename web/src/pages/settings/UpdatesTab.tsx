import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { api, type PendingPackage, type SnapshotItem } from "../../api";
import {
  isAdmin,
  runApplyUpdates,
  runCheckUpdates,
  runRollback,
  snapshots,
  updateBusy,
  updateInfo
} from "../../store";

export function UpdatesTab() {
  // Update channel state
  const channel = signal("stable");
  const mirrorUrl = signal("");


  async function handleSaveChannel(e: Event) {
    e.preventDefault();
    try {
      const res = await api.setUpdateChannel(channel(), mirrorUrl().trim());
      toast.success(`Update channel set to '${res.channel}' (${res.repo_url})`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to switch update channel");
    }
  }


  return (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="panel">
                  <div class="panel-header">
                    <div>
                      <div class="panel-title">Signed APT Repository</div>
                      <div class="panel-sub">
                        Check for pending Nexus daemon and Debian security packages.
                      </div>
                    </div>
                    <div class="row">
                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={updateBusy}
                        onClick={() => void runCheckUpdates()}
                      >
                        Check Updates
                      </button>
                      <Show when={isAdmin}>
                        {() => (
                          <>
                            <button
                              type="button"
                              class="btn"
                              disabled={updateBusy}
                              onClick={() => void runApplyUpdates(true)}
                            >
                              Upgrade Nexus Only
                            </button>
                            <button
                              type="button"
                              class="btn"
                              disabled={updateBusy}
                              onClick={() => void runApplyUpdates(false)}
                            >
                              Full OS Upgrade
                            </button>
                          </>
                        )}
                      </Show>
                    </div>
                  </div>

                  <Show when={() => updateInfo() !== null}>
                    {() => (
                      <div class="kv-grid">
                        <div class="kv-item">
                          <span class="kv-key">Channel</span>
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
                      <form class="row" onSubmit={(e: Event) => void handleSaveChannel(e)}>
                        <select class="select" style="min-width: 150px" bind:value={channel}>
                          <option value="stable">stable</option>
                          <option value="testing">testing</option>
                          <option value="nightly">nightly</option>
                        </select>
                        <input
                          class="input mono"
                          style="flex: 1"
                          placeholder="Optional custom APT mirror URL (e.g. https://updates.example.com/apt)"
                          bind:value={mirrorUrl}
                        />
                        <button type="submit" class="btn btn-sm">
                          Switch Channel
                        </button>
                      </form>
                    )}
                  </Show>

                  <table>
                    <thead>
                      <tr>
                        <th>Package</th>
                        <th>Type</th>
                        <th>Current</th>
                        <th>Candidate</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For<PendingPackage>
                        each={() => updateInfo()?.pending ?? []}
                        by={(p) => p.name}
                        fallback={
                          <tr>
                            <td colSpan={4}>
                              <div class="empty">
                                {() =>
                                  updateInfo()
                                    ? "All packages are up to date."
                                    : "Click Check Updates to inspect pending packages."
                                }
                              </div>
                            </td>
                          </tr>
                        }
                      >
                        {(p) => (
                          <tr>
                            <td class="mono">{p.name}</td>
                            <td>
                              <span
                                class={
                                  p.is_nexus_package
                                    ? "badge badge-accent"
                                    : p.requires_reboot
                                      ? "badge badge-peach"
                                      : "badge badge-muted"
                                }
                              >
                                {p.is_nexus_package ? "nexus" : p.requires_reboot ? "reboot" : "os"}
                              </span>
                            </td>
                            <td class="mono">{p.current_version}</td>
                            <td class="mono">{p.candidate_version}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </section>

                <section class="table-shell">
                  <div class="table-bar">
                    <div class="panel-title">Pre-Upgrade Root Snapshots</div>
                    <span class="panel-sub mono">zfs / lvm-thin</span>
                  </div>
                  <table>
                    <thead>
                      <tr>
                        <th>Snapshot ID</th>
                        <th>Backend</th>
                        <th>Created</th>
                        <th style="width: 110px" />
                      </tr>
                    </thead>
                    <tbody>
                      <For<SnapshotItem>
                        each={snapshots}
                        by={(s) => s.id}
                        fallback={
                          <tr>
                            <td colSpan={4}>
                              <div class="empty">No pre-upgrade snapshots recorded yet.</div>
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
                            <td class="mono">{s.created}</td>
                            <td>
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
