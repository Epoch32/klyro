import { For, Show, signal } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Plus, Trash2 } from "lucide-react";
import { api, type SdnNetworkInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { isAdmin, networks, refreshNetworking } from "../../store";

export function SdnTab() {
  const createOpen = signal(false);
  const netName = signal("");
  const netCidr = signal("10.88.1.0/24");
  const busy = signal(false);

  function openCreateNetwork() {
    const used = new Set(networks().networks.map((n) => n.cidr));
    let suggested = "10.88.1.0/24";
    for (let i = 1; i < 250; i++) {
      const cand = `10.88.${i}.0/24`;
      if (!used.has(cand)) {
        suggested = cand;
        break;
      }
    }
    netCidr.set(suggested);
    createOpen.set(true);
  }

  async function handleCreateNetwork(e: Event) {
    e.preventDefault();
    const name = netName().trim();
    const cidr = netCidr().trim();
    if (!name || !cidr) {
      toast.error("Network name and IPv4 subnet are required");
      return;
    }
    busy.set(true);
    try {
      const res = await api.createNetwork(name, cidr);
      createOpen.set(false);
      netName.set("");
      await refreshNetworking();
      toast.success(`Created ${res.name} (${res.cidr}, gateway ${res.gateway})`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create network");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteNetwork(name: string) {
    const ok = await askConfirm({
      title: `Delete network '${name}'?`,
      description: "Removes this virtual subnet from Klyro networking.",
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
    <>
      <section class="table-shell">
        <div class="table-bar">
          <div>
            <div class="panel-title">Virtual Networks</div>
            <div class="panel-sub">Private IPv4 subnets assigned to VMs and containers.</div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={openCreateNetwork}
              >
                <Plus size={13} />
                <span>Create Network</span>
              </button>
            )}
          </Show>
        </div>

        <table>
          <thead>
            <tr>
              <th>Network</th>
              <th>Subnet</th>
              <th>Gateway</th>
              <th style="width: 220px">Used IPs</th>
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
                    <div class="empty">No virtual networks configured.</div>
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
                        <span class="panel-sub">None</span>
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

      <Modal open={createOpen} onOpenChange={(v) => createOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreateNetwork(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create Virtual Network</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => createOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">Network Name</label>
              <input
                class="input mono"
                placeholder="sdn.lab"
                value={netName}
                onInput={(e: Event) => netName.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="field">
              <label class="field-label">IPv4 Subnet (/8 – /29)</label>
              <input
                class="input mono"
                placeholder="10.88.1.0/24"
                value={netCidr}
                onInput={(e: Event) => netCidr.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => createOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Creating…" : "Create Network")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}
