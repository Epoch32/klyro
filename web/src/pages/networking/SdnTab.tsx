import { For, Show } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Trash2 } from "lucide-react";
import { api, type SdnNetworkInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { isAdmin, networks, refreshNetworking } from "../../store";

export function SdnTab() {
  async function handleDeleteNetwork(name: string) {
    const ok = await askConfirm({
      title: `Delete SDN network '${name}'?`,
      description: "Removes this IPAM subnet pool from Klyro networking.",
      confirmLabel: "Delete Network",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteNetwork(name);
      await refreshNetworking();
      toast.info(`Removed network '${name}'`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${name}'`);
    }
  }

  return (
              <section class="table-shell">
                <div class="table-bar">
                  <div class="panel-title">SDN Subnet Pools &amp; IPAM</div>
                </div>

                <table>
                  <thead>
                    <tr>
                      <th>Network</th>
                      <th>Subnet CIDR</th>
                      <th>Gateway</th>
                      <th style="width: 220px">IPAM Usage</th>
                      <th>Assigned Workloads</th>
                      <th style="width: 64px" />
                    </tr>
                  </thead>
                  <tbody>
                    <For<SdnNetworkInfo>
                      each={() => networks().networks}
                      by={(n) =>
                        `${n.name}:${n.cidr}:${n.gateway}:${n.allocated_count}:${n.capacity}:${n.allocations
                          .map((a) => `${a.owner}=${a.ip}`)
                          .join(",")}`
                      }
                      fallback={
                        <tr>
                          <td colSpan={6}>
                            <div class="empty">No SDN networks registered.</div>
                          </td>
                        </tr>
                      }
                    >
                      {(n) => {
                        const pct =
                          n.capacity > 0 ? Math.round((n.allocated_count / n.capacity) * 100) : 0;
                        return (
                          <tr>
                            <td>
                              <div class="row" style="gap: 8px">
                                <span class="mono" style="font-weight: 700">
                                  {n.name}
                                </span>
                                {n.builtin ? <span class="badge badge-accent">default</span> : null}
                              </div>
                            </td>
                            <td class="mono">
                              <CopyChip value={n.cidr} />
                            </td>
                            <td class="mono">
                              <CopyChip value={n.gateway} />
                            </td>
                            <td>
                              <div class="meter-label mono">
                                <span>{`${n.allocated_count} / ${n.capacity} IPs`}</span>
                                <span>{`${pct}%`}</span>
                              </div>
                              <div class="meter">
                                <div
                                  class="meter-fill accent"
                                  style={`width: ${Math.max(pct, n.allocated_count > 0 ? 4 : 0)}%`}
                                />
                              </div>
                            </td>
                            <td>
                              {n.allocations.length > 0 ? (
                                <div class="row" style="flex-wrap: wrap; gap: 6px">
                                  {n.allocations.map((a) => (
                                    <Link
                                      href={`/workloads/${encodeURIComponent(a.owner)}`}
                                      class="badge badge-muted mono"
                                      style="text-decoration: none"
                                      title={a.ip}
                                    >
                                      <span>{a.owner}</span>
                                    </Link>
                                  ))}
                                </div>
                              ) : (
                                <span class="panel-sub">No active leases</span>
                              )}
                            </td>
                            <td>
                              <Show when={() => !n.builtin && isAdmin()}>
                                {() => (
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-sm"
                                    style="color: var(--rose)"
                                    title="Delete network"
                                    onClick={() => void handleDeleteNetwork(n.name)}
                                  >
                                    <Trash2 size={14} />
                                  </button>
                                )}
                              </Show>
                            </td>
                          </tr>
                        );
                      }}
                    </For>
                  </tbody>
                </table>
              </section>
  );
}
