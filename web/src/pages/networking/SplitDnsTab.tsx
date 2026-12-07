import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Modal } from "../../components/Modal";
import { Download, Plus, RotateCw, Settings, Trash2 } from "lucide-react";
import { api, type DnsRecordInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { installHostComponent, isAdmin, networks, refreshNetworking } from "../../store";

export function SplitDnsTab() {
  const dnsSearch = signal("");

  // Add custom DNS record modal
  const addOpen = signal(false);
  const newFqdn = signal("");
  const newIp = signal("");
  const recordBusy = signal(false);

  // DNS / DHCP config modal
  const cfgOpen = signal(false);
  const cfgDomain = signal("klyro");
  const cfgUpstreams = signal("1.1.1.1, 8.8.8.8");
  const cfgDhcp = signal(true);
  const cfgBusy = signal(false);

  const reloadBusy = signal(false);

  const dnsmasq = computed(() => networks().dnsmasq ?? null);

  const filteredDns = computed<DnsRecordInfo[]>(() => {
    const q = dnsSearch().trim().toLowerCase();
    return networks().dns_records.filter((r) => {
      if (!q) return true;
      return r.fqdn.toLowerCase().includes(q) || r.ip.includes(q);
    });
  });

  function openConfigDialog() {
    const d = dnsmasq();
    cfgDomain.set(d?.domain || "klyro");
    cfgUpstreams.set((d?.upstream_servers ?? ["1.1.1.1", "8.8.8.8"]).join(", "));
    cfgDhcp.set(d?.dhcp_enabled ?? true);
    cfgOpen.set(true);
  }

  async function handleReloadDns() {
    reloadBusy.set(true);
    try {
      const res = await api.reloadDns();
      await refreshNetworking();
      if (res.dnsmasq.running) {
        toast.success(`dnsmasq active on ${res.dnsmasq.listen_ip}:${res.dnsmasq.port}`);
      } else {
        toast.error(res.dnsmasq.last_error || "dnsmasq is not running");
      }
    } catch (err: any) {
      toast.error(err?.message || "Failed to reload DNS");
    } finally {
      reloadBusy.set(false);
    }
  }

  async function handleAddRecord(e: Event) {
    e.preventDefault();
    const fqdn = newFqdn().trim();
    const ip = newIp().trim();
    if (!fqdn || !ip) {
      toast.error("Hostname and IPv4 address are required");
      return;
    }
    recordBusy.set(true);
    try {
      const res = await api.upsertDnsRecord(fqdn, ip);
      addOpen.set(false);
      newFqdn.set("");
      newIp.set("");
      await refreshNetworking();
      toast.success(`Added DNS record ${res.fqdn} → ${res.ip}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to add DNS record");
    } finally {
      recordBusy.set(false);
    }
  }

  async function handleDeleteRecord(fqdn: string) {
    const ok = await askConfirm({
      title: `Delete DNS record '${fqdn}'?`,
      description: "Removes this custom A record and immediately reloads dnsmasq.",
      confirmLabel: "Delete Record",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteDnsRecord(fqdn);
      await refreshNetworking();
      toast.info(`Removed DNS record '${fqdn}'`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${fqdn}'`);
    }
  }

  async function handleSaveConfig(e: Event) {
    e.preventDefault();
    const servers = cfgUpstreams()
      .split(/[\s,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    cfgBusy.set(true);
    try {
      const res = await api.updateDnsConfig({
        domain: cfgDomain().trim() || "klyro",
        upstream_servers: servers,
        enable_dhcp: cfgDhcp()
      });
      cfgOpen.set(false);
      await refreshNetworking();
      if (res.dnsmasq.running) {
        toast.success(`Updated DNS settings (.${res.dnsmasq.domain}) and restarted dnsmasq`);
      } else {
        toast.info("Saved DNS settings");
      }
    } catch (err: any) {
      toast.error(err?.message || "Failed to save DNS settings");
    } finally {
      cfgBusy.set(false);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Live dnsmasq SDN Resolver & DHCP Status Card */}
      <section class="panel">
        <div class="panel-header">
          <div>
              <div class="row" style="gap: 10px">
                <div class="panel-title">SDN Internal Resolver &amp; Bridge DHCP (dnsmasq)</div>
                <span
                  class={() => {
                    const d = dnsmasq();
                    if (d?.running) return "badge badge-sage";
                    if (d && !d.installed) return "badge badge-peach";
                    return "badge badge-muted";
                  }}
                >
                  <span
                    class={() => {
                      const d = dnsmasq();
                      if (d?.running) return "dot dot-sage";
                      if (d && !d.installed) return "dot dot-peach";
                      return "dot dot-dim";
                    }}
                  />
                  <span>
                    {() => {
                      const d = dnsmasq();
                      if (!d) return "Checking…";
                      if (d.running) return "Active";
                      if (!d.installed) return "Not Installed";
                      return "Stopped";
                    }}
                  </span>
                </span>
              </div>
          </div>

          <Show when={isAdmin}>
            {() => (
              <div class="row">
                <Show when={() => dnsmasq() !== null && !dnsmasq()!.installed}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      onClick={() => void installHostComponent("dnsmasq")}
                    >
                      <Download size={13} />
                      <span>Install dnsmasq-base</span>
                    </button>
                  )}
                </Show>
                <Show when={() => dnsmasq()?.installed ?? false}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-sm"
                      disabled={reloadBusy}
                      onClick={() => void handleReloadDns()}
                    >
                      <RotateCw size={13} />
                      <span>{() => (reloadBusy() ? "Reloading…" : dnsmasq()?.running ? "Reload" : "Start DNS")}</span>
                    </button>
                  )}
                </Show>
                <button type="button" class="btn btn-sm" onClick={openConfigDialog}>
                  <Settings size={13} />
                  <span>Settings</span>
                </button>
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => addOpen.set(true)}
                >
                  <Plus size={13} />
                  <span>Add Record</span>
                </button>
              </div>
            )}
          </Show>
        </div>

        <Show when={() => dnsmasq() !== null}>
          {() => (
            <div class="kv-grid">
              <div class="kv-item">
                <span class="kv-key">Listen Address</span>
                <span class="kv-val mono">
                  {() => `${dnsmasq()!.listen_ip}:${dnsmasq()!.port}`}
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Search Domains</span>
                <span class="kv-val mono">
                  {() => dnsmasq()!.search_domains.join(", ") || "—"}
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Upstream Resolvers</span>
                <span class="kv-val mono">
                  {() =>
                    dnsmasq()!.upstream_servers.length > 0
                      ? dnsmasq()!.upstream_servers.join(", ")
                      : "1.1.1.1, 8.8.8.8"
                  }
                </span>
              </div>
              <div class="kv-item">
                <span class="kv-key">Bridge DHCP</span>
                <span class="kv-val">
                  {() => (dnsmasq()!.dhcp_enabled ? "Enabled" : "Disabled")}
                </span>
              </div>
            </div>
          )}
        </Show>

        <Show when={() => Boolean(dnsmasq()?.last_error)}>
          {() => (
            <div class="panel-sub mono" style="color: var(--peach); margin-top: 8px">
              {() => dnsmasq()?.last_error ?? ""}
            </div>
          )}
        </Show>
      </section>

      {/* Split-DNS Records Table */}
      <section class="table-shell">
        <div class="table-bar">
          <input
            class="input"
            style="max-width: 320px"
            placeholder="Filter DNS records by hostname or IP…"
            value={dnsSearch}
            onInput={(e: Event) => dnsSearch.set((e.target as HTMLInputElement).value)}
          />
        </div>

        <table>
          <thead>
            <tr>
              <th>FQDN</th>
              <th>Record Type</th>
              <th>Resolves To</th>
              <th>Source</th>
              <th style="width: 64px" />
            </tr>
          </thead>
          <tbody>
            <tr>
              <td class="mono" style="font-weight: 700">
                {() => `*.offload.${dnsmasq()?.domain ?? "klyro"}`}
              </td>
              <td>
                <span class="badge badge-accent">WILDCARD A</span>
              </td>
              <td class="mono">{() => networks().offload_gateway}</td>
              <td class="panel-sub">Built-in cloud offload gateway</td>
              <td />
            </tr>
            <For<DnsRecordInfo> each={filteredDns} by={(r) => r.fqdn}>
              {(r) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    <CopyChip value={r.fqdn} />
                  </td>
                  <td>
                    <span class="badge badge-muted">{r.kind}</span>
                  </td>
                  <td class="mono">
                    <CopyChip value={r.ip} />
                  </td>
                  <td>
                    {r.source === "custom" ? (
                      <span class="badge badge-peach">Custom</span>
                    ) : (
                      <span class="badge badge-sage">Workload (auto)</span>
                    )}
                  </td>
                  <td>
                    {r.source === "custom" && isAdmin() ? (
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        style="color: var(--rose)"
                        title="Delete custom DNS record"
                        onClick={() => void handleDeleteRecord(r.fqdn)}
                      >
                        <Trash2 size={14} />
                      </button>
                    ) : null}
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      {/* Add Custom DNS Record Modal */}
      <Modal open={addOpen} onOpenChange={(v) => addOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleAddRecord(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Add Custom DNS Record</h2>
                <p class="panel-sub">
                  {"Resolve any internal hostname from VMs and LXCs. Bare names automatically get "}
                  <span class="mono">{`.${dnsmasq()?.domain ?? "klyro"}`}</span>
                  {" appended."}
                </p>
              </div>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => addOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Hostname or FQDN</label>
              <input
                class="input mono"
                placeholder="nas  or  db.internal"
                value={newFqdn}
                onInput={(e: Event) => newFqdn.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Target IPv4 Address</label>
              <input
                class="input mono"
                placeholder="10.88.0.50  or  192.168.1.10"
                value={newIp}
                onInput={(e: Event) => newIp.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => addOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={recordBusy}>
                {() => (recordBusy() ? "Saving…" : "Save Record")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      {/* DNS & DHCP Settings Modal */}
      <Modal open={cfgOpen} onOpenChange={(v) => cfgOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSaveConfig(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">SDN DNS &amp; DHCP Settings</h2>
                <p class="panel-sub">
                  Configure internal search domain, upstream recursive resolvers, and `nxbr0` DHCP.
                </p>
              </div>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => cfgOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Internal Zone Domain</label>
              <input
                class="input mono"
                placeholder="klyro"
                value={cfgDomain}
                onInput={(e: Event) => cfgDomain.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Upstream DNS Servers (comma-separated)</label>
              <input
                class="input mono"
                placeholder="1.1.1.1, 8.8.8.8"
                value={cfgUpstreams}
                onInput={(e: Event) => cfgUpstreams.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                checked={cfgDhcp}
                onChange={(e: Event) => cfgDhcp.set((e.target as HTMLInputElement).checked)}
              />
              <span class="panel-sub">
                Enable `nxbr0` DHCP server (static MAC→IP reservations + automatic DNS for ISO VMs)
              </span>
            </label>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => cfgOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={cfgBusy}>
                {() => (cfgBusy() ? "Applying…" : "Apply & Restart dnsmasq")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}
