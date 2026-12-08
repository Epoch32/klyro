import { DhcpSection } from "./DhcpSection";
import { InterfacesTab } from "./InterfacesTab";
import { SdnTab } from "./SdnTab";
import { VlansBridgesTab } from "./VlansBridgesTab";

/** Unified Networks tab: virtual subnets, VLANs/bridges, DHCP, and host ports. */
export function NetworksTab() {
  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <SdnTab />
      <VlansBridgesTab />
      <DhcpSection />
      <InterfacesTab />
    </div>
  );
}
