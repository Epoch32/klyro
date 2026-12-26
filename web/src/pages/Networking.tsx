import { computed, Show } from "@epoch32/visage";
import { Tabs } from "@epoch32/visage/ui";
import { Globe, Network as NetworkIcon, ShieldCheck, Wifi } from "lucide-react";
import { networks, publishedRoutes } from "../store";
import { createUrlTab } from "../utils/urlTab";
import { AppsDomainsTab } from "./networking/AppsDomainsTab";
import { DiagnosticsTab } from "./networking/DiagnosticsTab";
import { NetworksTab } from "./networking/NetworksTab";
import { SecurityTab } from "./networking/SecurityTab";
import { SplitDnsTab } from "./networking/SplitDnsTab";
import { VpnRoutingTab } from "./networking/VpnRoutingTab";

const TAB_ALIASES: Record<string, string> = {
  sdn: "networks",
  vlans: "networks",
  interfaces: "networks",
  routes: "domains",
  remote: "domains",
  firewall: "security",
  zones: "security",
  microseg: "security",
  routing: "vpn",
  qos: "diagnostics"
};

export function NetworkingPage() {
  const rawTab =
    typeof window !== "undefined"
      ? new URLSearchParams(window.location.search).get("tab") ?? ""
      : "";
  const initialSecurityLayer =
    rawTab === "firewall" ? "host" : rawTab === "zones" ? "zones" : "isolation";

  const initialTab = (rawTab && TAB_ALIASES[rawTab]) || "networks";
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab(initialTab, [
    "networks",
    "domains",
    "security",
    "dns",
    "vpn",
    "diagnostics"
  ]);

  const totalLeases = computed(() =>
    networks().networks.reduce((sum, n) => sum + n.allocated_count, 0)
  );
  const upInterfacesCount = computed(
    () => networks().interfaces.filter((i) => i.state === "up").length
  );

  return (
    <>
      <header class="page-top">
        <h1 class="page-title">Networking</h1>
      </header>

      {/* Top-Level Network Summary */}
      <section class="stat-strip">
        <button
          type="button"
          class="stat-tile"
          style="text-align: left; cursor: pointer"
          onClick={() => setActiveTab("networks")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Networks</span>
            <NetworkIcon size={14} color="var(--accent)" />
          </div>
          <span class="stat-val mono">{() => networks().networks.length}</span>
          <span class="stat-hint mono">{() => `${totalLeases()} assigned IP(s)`}</span>
        </button>

        <button
          type="button"
          class="stat-tile"
          style="text-align: left; cursor: pointer"
          onClick={() => setActiveTab("domains")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Published Apps</span>
            <ShieldCheck size={14} color="var(--accent)" />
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
          onClick={() => setActiveTab("networks")}
        >
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Host Ports</span>
            <Wifi size={14} color="var(--sage)" />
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
            <span class="stat-label">Internal DNS</span>
            <Globe size={14} color="var(--peach)" />
          </div>
          <span class="stat-val mono">{() => networks().dns_records.length + 1}</span>
          <span class="stat-hint">
            {() => {
              const d = networks().dnsmasq;
              if (d?.running) return "Active";
              if (d && !d.installed) return "Not installed";
              return "Stopped";
            }}
          </span>
        </button>
      </section>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "networks",
            label: "Networks",
            content: () => (
              <Show when={() => activeTab() === "networks"}>{() => <NetworksTab />}</Show>
            )
          },
          {
            value: "domains",
            label: "Apps & Domains",
            content: () => (
              <Show when={() => activeTab() === "domains"}>{() => <AppsDomainsTab />}</Show>
            )
          },
          {
            value: "security",
            label: "Security",
            content: () => (
              <Show when={() => activeTab() === "security"}>
                {() => <SecurityTab initialLayer={initialSecurityLayer} />}
              </Show>
            )
          },
          {
            value: "dns",
            label: "DNS & Filtering",
            content: () => (
              <Show when={() => activeTab() === "dns"}>{() => <SplitDnsTab />}</Show>
            )
          },
          {
            value: "vpn",
            label: "VPN & Routing",
            content: () => (
              <Show when={() => activeTab() === "vpn"}>{() => <VpnRoutingTab />}</Show>
            )
          },
          {
            value: "diagnostics",
            label: "Diagnostics",
            content: () => (
              <Show when={() => activeTab() === "diagnostics"}>{() => <DiagnosticsTab />}</Show>
            )
          }
        ]}
      />
    </>
  );
}
