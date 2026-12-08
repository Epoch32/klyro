import { Show, signal } from "@epoch32/visage";
import { Layers, Shield, ShieldCheck } from "lucide-react";
import { FirewallTab } from "./FirewallTab";
import { MicrosegTab } from "./MicrosegTab";
import { ZoneMatrixTab } from "./ZoneMatrixTab";

type SecurityLayer = "isolation" | "zones" | "host";

/** Unified Security tab grouping Workload Isolation, Zone Rules, and Host Firewall. */
export function SecurityTab(props: { initialLayer?: SecurityLayer }) {
  const layer = signal<SecurityLayer>(props.initialLayer ?? "isolation");

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 12px 16px">
        <div class="row" style="justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 10px">
          <div class="pills" style="flex-wrap: wrap">
            <button
              type="button"
              class={() => (layer() === "isolation" ? "pill active" : "pill")}
              onClick={() => layer.set("isolation")}
            >
              <ShieldCheck size={13} />
              <span>Workload Isolation</span>
            </button>
            <button
              type="button"
              class={() => (layer() === "zones" ? "pill active" : "pill")}
              onClick={() => layer.set("zones")}
            >
              <Layers size={13} />
              <span>Network Zones</span>
            </button>
            <button
              type="button"
              class={() => (layer() === "host" ? "pill active" : "pill")}
              onClick={() => layer.set("host")}
            >
              <Shield size={13} />
              <span>Host Firewall &amp; Ports</span>
            </button>
          </div>
          <span class="panel-sub">
            {() => {
              const l = layer();
              if (l === "isolation") return "Controls traffic between individual VMs and containers";
              if (l === "zones") return "Controls traffic across LAN, VLANs, WAN, and VPN zones";
              return "Protects the host machine and manages inbound port forwards";
            }}
          </span>
        </div>
      </section>

      <Show when={() => layer() === "isolation"}>{() => <MicrosegTab />}</Show>
      <Show when={() => layer() === "zones"}>{() => <ZoneMatrixTab />}</Show>
      <Show when={() => layer() === "host"}>{() => <FirewallTab />}</Show>
    </div>
  );
}
