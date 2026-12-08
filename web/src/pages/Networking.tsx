import { computed, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { Globe, Network as NetworkIcon, Plus, ShieldCheck, Wifi } from "lucide-react";
import { api } from "../api";
import { Modal } from "../components/Modal";
import { isAdmin, networks, publishedRoutes, refreshNetworking } from "../store";
import { createUrlTab } from "../utils/urlTab";
import { FirewallTab } from "./networking/FirewallTab";
import { InterfacesTab } from "./networking/InterfacesTab";
import { MicrosegTab } from "./networking/MicrosegTab";
import { PublishedRoutesTab } from "./networking/PublishedRoutesTab";
import { QosDiagnosticsTab } from "./networking/QosDiagnosticsTab";
import { RemoteAccessTab } from "./networking/RemoteAccessTab";
import { RoutingPbrTab } from "./networking/RoutingPbrTab";
import { SdnTab } from "./networking/SdnTab";
import { SplitDnsTab } from "./networking/SplitDnsTab";
import { VlansBridgesTab } from "./networking/VlansBridgesTab";
import { WireGuardTab } from "./networking/WireGuardTab";
import { ZoneMatrixTab } from "./networking/ZoneMatrixTab";

export function NetworkingPage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("sdn", [
    "sdn",
    "vlans",
    "zones",
    "routing",
    "qos",
    "routes",
    "vpn",
    "firewall",
    "microseg",
    "interfaces",
    "dns",
    "remote"
  ]);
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

  const totalLeases = computed(() =>
    networks().networks.reduce((sum, n) => sum + n.allocated_count, 0)
  );
  const upInterfacesCount = computed(
    () => networks().interfaces.filter((i) => i.state === "up").length
  );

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


  return (
    <>
      <header class="page-top">
        <h1 class="page-title">Networking</h1>
        <Show when={isAdmin}>
          {() => (
            <button
              type="button"
              class="btn btn-primary"
              onClick={openCreateNetwork}
            >
              <Plus size={14} />
              <span>Create Network</span>
            </button>
          )}
        </Show>
      </header>

      {/* Top-Level Network Counts */}
      <section class="stat-strip">
        <button
          type="button"
          class="stat-tile"
          style="text-align: left; cursor: pointer"
          onClick={() => setActiveTab("sdn")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">SDN Subnets</span>
            <NetworkIcon size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">{() => networks().networks.length}</span>
          <span class="stat-hint mono">{() => `${totalLeases()} IP lease(s)`}</span>
        </button>

        <button
          type="button"
          class="stat-tile"
          style="text-align: left; cursor: pointer"
          onClick={() => setActiveTab("routes")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Published Routes</span>
            <ShieldCheck size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">{() => publishedRoutes().routes.length}</span>
          <span class="stat-hint">
            {() => (publishedRoutes().status.caddy_active ? "Ingress active" : "Ingress stopped")}
          </span>
        </button>

        <button
          type="button"
          class="stat-tile"
          style="text-align: left; cursor: pointer"
          onClick={() => setActiveTab("interfaces")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Host Interfaces</span>
            <Wifi size={14} color="#9ed1b2" />
          </div>
          <span class="stat-val mono">
            {() => `${upInterfacesCount()} / ${networks().interfaces.length}`}
          </span>
          <span class="stat-hint">Links up</span>
        </button>

        <button
          type="button"
          class="stat-tile"
          style="text-align: left; cursor: pointer"
          onClick={() => setActiveTab("dns")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Split-DNS Records</span>
            <Globe size={14} color="#e8c49e" />
          </div>
          <span class="stat-val mono">{() => networks().dns_records.length + 1}</span>
          <span class="stat-hint">
            {() => {
              const d = networks().dnsmasq;
              if (d?.running) return "Resolver active";
              if (d && !d.installed) return "Not installed";
              return "Resolver stopped";
            }}
          </span>
        </button>
      </section>

      {/* Clean Full-Width Tabs (no cramped side-by-side tables) */}
      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "sdn",
            label: "Virtual Networks (SDN)",
            content: () => (
              <Show when={() => activeTab() === "sdn"}>{() => <SdnTab />}</Show>
            )
          },
          {
            value: "vlans",
            label: "VLANs & Bridges",
            content: () => (
              <Show when={() => activeTab() === "vlans"}>{() => <VlansBridgesTab />}</Show>
            )
          },
          {
            value: "zones",
            label: "Zone Firewall Matrix",
            content: () => (
              <Show when={() => activeTab() === "zones"}>{() => <ZoneMatrixTab />}</Show>
            )
          },
          {
            value: "routing",
            label: "Routing & VPN Exits",
            content: () => (
              <Show when={() => activeTab() === "routing"}>{() => <RoutingPbrTab />}</Show>
            )
          },
          {
            value: "qos",
            label: "QoS & Diagnostics",
            content: () => (
              <Show when={() => activeTab() === "qos"}>{() => <QosDiagnosticsTab />}</Show>
            )
          },
          {
            value: "routes",
            label: "Published Routes",
            content: () => (
              <Show when={() => activeTab() === "routes"}>{() => <PublishedRoutesTab />}</Show>
            )
          },
          {
            value: "vpn",
            label: "VPN (WireGuard)",
            content: () => (
              <Show when={() => activeTab() === "vpn"}>{() => <WireGuardTab />}</Show>
            )
          },
          {
            value: "firewall",
            label: "Firewall & Ports",
            content: () => (
              <Show when={() => activeTab() === "firewall"}>{() => <FirewallTab />}</Show>
            )
          },
          {
            value: "microseg",
            label: "Zero-Trust",
            content: () => (
              <Show when={() => activeTab() === "microseg"}>{() => <MicrosegTab />}</Show>
            )
          },
          {
            value: "interfaces",
            label: "Host Interfaces",
            content: () => (
              <Show when={() => activeTab() === "interfaces"}>{() => <InterfacesTab />}</Show>
            )
          },
          {
            value: "dns",
            label: "Split-DNS",
            content: () => (
              <Show when={() => activeTab() === "dns"}>{() => <SplitDnsTab />}</Show>
            )
          },
          {
            value: "remote",
            label: "Remote Access",
            content: () => (
              <Show when={() => activeTab() === "remote"}>{() => <RemoteAccessTab />}</Show>
            )
          }
        ]}
      />

      {/* Create Network Dialog */}
      <Modal open={createOpen} onOpenChange={(v) => createOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreateNetwork(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create SDN Network</h2>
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
              <label class="field-label">IPv4 CIDR (/8 – /29)</label>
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
