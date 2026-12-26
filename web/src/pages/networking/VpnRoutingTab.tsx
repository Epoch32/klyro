import { Show, signal } from "@epoch32/visage";
import { QosSection } from "./QosSection";
import { RoutingPbrTab } from "./RoutingPbrTab";
import { TailscaleSection } from "./TailscaleSection";
import { WireGuardTab } from "./WireGuardTab";

type VpnSubView = "all" | "wireguard" | "tailscale" | "routing" | "qos";

/** Unified VPN & Routing tab: inbound WireGuard/Tailscale, outbound VPN exits, and traffic shaping. */
export function VpnRoutingTab() {
  const view = signal<VpnSubView>("all");
  const items: { id: VpnSubView; label: string }[] = [
    { id: "all", label: "All" },
    { id: "wireguard", label: "WireGuard" },
    { id: "tailscale", label: "Tailscale" },
    { id: "routing", label: "Policy Routing" },
    { id: "qos", label: "QoS" }
  ];

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <div class="seg-group" role="tablist" aria-label="VPN and Routing sections">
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

      <Show when={() => view() === "all" || view() === "wireguard"}>{() => <WireGuardTab />}</Show>
      <Show when={() => view() === "all" || view() === "tailscale"}>{() => <TailscaleSection />}</Show>
      <Show when={() => view() === "all" || view() === "routing"}>{() => <RoutingPbrTab />}</Show>
      <Show when={() => view() === "all" || view() === "qos"}>{() => <QosSection />}</Show>
    </div>
  );
}
