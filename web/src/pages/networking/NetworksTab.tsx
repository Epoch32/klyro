import { Show, signal } from "@epoch32/visage";
import { DhcpSection } from "./DhcpSection";
import { InterfacesTab } from "./InterfacesTab";
import { SdnTab } from "./SdnTab";
import { VlansBridgesTab } from "./VlansBridgesTab";

type NetworksSubView = "all" | "sdn" | "vlans" | "dhcp" | "ports";

/** Unified Networks tab: virtual subnets, VLANs/bridges, DHCP, and host ports. */
export function NetworksTab() {
  const view = signal<NetworksSubView>("all");
  const items: { id: NetworksSubView; label: string }[] = [
    { id: "all", label: "All" },
    { id: "sdn", label: "Virtual Subnets" },
    { id: "vlans", label: "VLANs & Bridges" },
    { id: "dhcp", label: "DHCP" },
    { id: "ports", label: "Host Ports" }
  ];

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <div class="seg-group" role="tablist" aria-label="Networks sections">
        {items.map((item) => (
          <button
            type="button"
            role="tab"
            aria-selected={() => view() === item.id}
            class={() => (view() === item.id ? "seg-btn active" : "seg-btn")}
            onClick={() => view.set(item.id)}
          >
            {item.label}
          </button>
        ))}
      </div>

      <Show when={() => view() === "all" || view() === "sdn"}>{() => <SdnTab />}</Show>
      <Show when={() => view() === "all" || view() === "vlans"}>{() => <VlansBridgesTab />}</Show>
      <Show when={() => view() === "all" || view() === "dhcp"}>{() => <DhcpSection />}</Show>
      <Show when={() => view() === "all" || view() === "ports"}>{() => <InterfacesTab />}</Show>
    </div>
  );
}
