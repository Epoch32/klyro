import { QosSection } from "./QosSection";
import { RoutingPbrTab } from "./RoutingPbrTab";
import { TailscaleSection } from "./TailscaleSection";
import { WireGuardTab } from "./WireGuardTab";

/** Unified VPN & Routing tab: inbound WireGuard/Tailscale, outbound VPN exits, and traffic shaping. */
export function VpnRoutingTab() {
  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <WireGuardTab />
      <TailscaleSection />
      <RoutingPbrTab />
      <QosSection />
    </div>
  );
}
