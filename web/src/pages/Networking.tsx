import { For, Show, signal } from "@epoch32/visage";
import { Dialog, toast } from "@epoch32/visage/ui";
import { Globe, Network as NetworkIcon, Plus, Trash2, Wifi } from "lucide-react";
import {
  api,
  type DnsRecordInfo,
  type HostInterfaceInfo,
  type SdnNetworkInfo
} from "../api";
import { fmtMem, isAdmin, networks, refreshNetworking } from "../store";

export function NetworkingPage() {
  const createOpen = signal(false);
  const netName = signal("");
  const netCidr = signal("10.89.0.0/24");
  const busy = signal(false);

  async function handleCreateNetwork(e: Event) {
    e.preventDefault();
    const name = netName().trim();
    const cidr = netCidr().trim();
    if (!name || !cidr) {
      toast.error("Network name and IPv4 CIDR are required");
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
      toast.error(err?.message || "Failed to create SDN network");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteNetwork(name: string) {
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
      <header class="page-top">
        <div>
          <h1 class="page-title">Networking</h1>
          <p class="page-subtitle">
            SDN virtual subnets, IPAM allocations, internal split-DNS, and physical host interfaces.
          </p>
        </div>
        <Show when={isAdmin}>
          {() => (
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => createOpen.set(true)}
            >
              <Plus size={14} />
              <span>Create Network</span>
            </button>
          )}
        </Show>
      </header>

      {/* SDN Virtual Networks */}
      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <NetworkIcon size={15} />
            <span class="panel-title">SDN Virtual Networks</span>
          </div>
          <span class="panel-sub mono">
            {() => `${networks().networks.length} subnet pool(s)`}
          </span>
        </div>

        <table>
          <thead>
            <tr>
              <th>Network</th>
              <th>CIDR Subnet</th>
              <th>Gateway / DNS</th>
              <th>IPAM Utilization</th>
              <th>Active Leases</th>
              <th style="width: 72px" />
            </tr>
          </thead>
          <tbody>
            <For<SdnNetworkInfo>
              each={() => networks().networks}
              by={(n) => n.name}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No SDN networks registered.</div>
                  </td>
                </tr>
              }
            >
              {(n) => {
                const pct = n.capacity > 0 ? Math.round((n.allocated_count / n.capacity) * 100) : 0;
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
                    <td class="mono">{n.cidr}</td>
                    <td class="mono">{n.gateway}</td>
                    <td style="min-width: 170px">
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
                    <td class="mono">
                      {n.allocations.length > 0
                        ? n.allocations.map((a) => `${a.owner} (${a.ip})`).join(", ")
                        : "none"}
                    </td>
                    <td>
                      {!n.builtin && isAdmin() ? (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          style="color: var(--rose)"
                          title="Delete network"
                          onClick={() => void handleDeleteNetwork(n.name)}
                        >
                          <Trash2 size={14} />
                        </button>
                      ) : null}
                    </td>
                  </tr>
                );
              }}
            </For>
          </tbody>
        </table>
      </section>

      <div class="two-col">
        {/* Split-DNS Zone */}
        <section class="table-shell">
          <div class="table-bar">
            <div class="row" style="gap: 8px">
              <Globe size={15} />
              <span class="panel-title">Split-DNS Zone</span>
            </div>
            <span class="badge badge-sage mono">
              {() => `*.offload.nexus → ${networks().offload_gateway}`}
            </span>
          </div>
          <table>
            <thead>
              <tr>
                <th>FQDN</th>
                <th>Type</th>
                <th>Resolves To</th>
              </tr>
            </thead>
            <tbody>
              <tr>
                <td class="mono" style="font-weight: 700">
                  *.offload.nexus
                </td>
                <td>
                  <span class="badge badge-accent">WILDCARD</span>
                </td>
                <td class="mono">{() => networks().offload_gateway}</td>
              </tr>
              <For<DnsRecordInfo>
                each={() => networks().dns_records}
                by={(r) => r.fqdn}
              >
                {(r) => (
                  <tr>
                    <td class="mono">{r.fqdn}</td>
                    <td>
                      <span class="badge badge-muted">{r.kind}</span>
                    </td>
                    <td class="mono">{r.ip}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </section>

        {/* Physical & Bridge Host NICs */}
        <section class="table-shell">
          <div class="table-bar">
            <div class="row" style="gap: 8px">
              <Wifi size={15} />
              <span class="panel-title">Host Network Interfaces</span>
            </div>
            <span class="panel-sub mono">
              {() => `${networks().interfaces.length} interface(s)`}
            </span>
          </div>
          <table>
            <thead>
              <tr>
                <th>Interface</th>
                <th>Link</th>
                <th>IPv4</th>
                <th>RX / TX</th>
              </tr>
            </thead>
            <tbody>
              <For<HostInterfaceInfo>
                each={() => networks().interfaces}
                by={(i) => i.name}
                fallback={
                  <tr>
                    <td colSpan={4}>
                      <div class="empty">No network interfaces detected.</div>
                    </td>
                  </tr>
                }
              >
                {(i) => (
                  <tr>
                    <td>
                      <div class="row" style="gap: 6px">
                        <span class="mono" style="font-weight: 700">
                          {i.name}
                        </span>
                        {i.is_bridge ? <span class="badge badge-peach">bridge</span> : null}
                      </div>
                      <div class="panel-sub mono">{i.mac || "—"}</div>
                    </td>
                    <td>
                      <span
                        class={
                          i.state === "up"
                            ? "badge badge-sage"
                            : i.state === "unknown"
                              ? "badge badge-accent"
                              : "badge badge-muted"
                        }
                      >
                        <span
                          class={
                            i.state === "up"
                              ? "dot dot-sage"
                              : i.state === "unknown"
                                ? "dot dot-accent"
                                : "dot dot-dim"
                          }
                        />
                        <span>{i.state}</span>
                      </span>
                    </td>
                    <td class="mono">{i.ipv4.length > 0 ? i.ipv4.join(", ") : "—"}</td>
                    <td class="mono">{`${fmtMem(i.rx_bytes)} / ${fmtMem(i.tx_bytes)}`}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </section>
      </div>

      {/* Create Network Dialog */}
      <Dialog
        open={createOpen}
        onOpenChange={(v) => createOpen.set(v)}
        overlayClass="v-dialog-overlay"
        contentClass="v-dialog"
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreateNetwork(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Create SDN Network</h2>
                <p class="panel-sub">
                  Register a new isolated IPv4 subnet pool available to VMs, LXC, and OCI workloads.
                </p>
              </div>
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
                class="input"
                placeholder="sdn.lab"
                value={netName}
                onInput={(e: Event) => netName.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="field">
              <label class="field-label">IPv4 CIDR (/8 – /29)</label>
              <input
                class="input mono"
                placeholder="10.89.0.0/24"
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
      </Dialog>
    </>
  );
}
