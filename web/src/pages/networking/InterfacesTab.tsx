import { computed, For, signal } from "@epoch32/visage";
import { type HostInterfaceInfo } from "../../api";
import { fmtMem, networks } from "../../store";

function classifyInterface(i: HostInterfaceInfo): "bridge" | "tap" | "loopback" | "physical" {
  if (i.name === "lo") return "loopback";
  if (i.is_bridge || i.name.startsWith("nxbr") || i.name.startsWith("lxcbr") || i.name.startsWith("virbr")) {
    return "bridge";
  }
  if (
    i.name.startsWith("nxtap") ||
    i.name.startsWith("tap") ||
    i.name.startsWith("veth") ||
    i.name.startsWith("tun")
  ) {
    return "tap";
  }
  return "physical";
}

function ifaceTypeBadge(kind: "bridge" | "tap" | "loopback" | "physical"): {
  label: string;
  cls: string;
} {
  if (kind === "bridge") return { label: "Bridge", cls: "badge badge-peach" };
  if (kind === "tap") return { label: "VM TAP", cls: "badge badge-accent" };
  if (kind === "loopback") return { label: "Loopback", cls: "badge badge-muted" };
  return { label: "Physical", cls: "badge badge-sage" };
}


export function InterfacesTab() {
  const ifaceFilter = signal<"ports" | "physical" | "bridge" | "tap" | "all">("ports");
  const ifaceSearch = signal("");

  const filteredInterfaces = computed<HostInterfaceInfo[]>(() => {
    const f = ifaceFilter();
    const q = ifaceSearch().trim().toLowerCase();
    return networks().interfaces.filter((i) => {
      const kind = classifyInterface(i);
      if (f === "ports" && (kind === "tap" || kind === "loopback")) return false;
      if (f !== "all" && f !== "ports" && kind !== f) return false;
      if (!q) return true;
      return (
        i.name.toLowerCase().includes(q) ||
        i.mac.toLowerCase().includes(q) ||
        i.ipv4.some((ip) => ip.includes(q))
      );
    });
  });


  return (
              <section class="table-shell">
                <div class="table-bar" style="flex-wrap: wrap; gap: 10px">
                  <div class="row" style="gap: 10px; flex-wrap: wrap">
                    <div class="panel-title">Host Ports &amp; Bridges</div>
                    <input
                      class="input"
                      style="max-width: 240px"
                      placeholder="Filter port, MAC, or IP…"
                      value={ifaceSearch}
                      onInput={(e: Event) =>
                        ifaceSearch.set((e.target as HTMLInputElement).value)
                      }
                    />
                  </div>
                  <div class="pills">
                    <button
                      type="button"
                      class={() => (ifaceFilter() === "ports" ? "pill active" : "pill")}
                      onClick={() => ifaceFilter.set("ports")}
                    >
                      NICs &amp; Bridges
                    </button>
                    <button
                      type="button"
                      class={() => (ifaceFilter() === "physical" ? "pill active" : "pill")}
                      onClick={() => ifaceFilter.set("physical")}
                    >
                      Physical
                    </button>
                    <button
                      type="button"
                      class={() => (ifaceFilter() === "bridge" ? "pill active" : "pill")}
                      onClick={() => ifaceFilter.set("bridge")}
                    >
                      Bridges
                    </button>
                    <button
                      type="button"
                      class={() => (ifaceFilter() === "tap" ? "pill active" : "pill")}
                      onClick={() => ifaceFilter.set("tap")}
                    >
                      VM Ports
                    </button>
                    <button
                      type="button"
                      class={() => (ifaceFilter() === "all" ? "pill active" : "pill")}
                      onClick={() => ifaceFilter.set("all")}
                    >
                      All
                    </button>
                  </div>
                </div>

                <table>
                  <thead>
                    <tr>
                      <th>Interface</th>
                      <th>MAC Address</th>
                      <th>Type</th>
                      <th>Link State</th>
                      <th>IPv4 Addresses</th>
                      <th>Received (RX)</th>
                      <th>Transmitted (TX)</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For<HostInterfaceInfo>
                      each={filteredInterfaces}
                      by={(i) =>
                        `${i.name}:${i.mac}:${i.state}:${i.ipv4.join(",")}:${i.rx_bytes}:${i.tx_bytes}`
                      }
                      fallback={
                        <tr>
                          <td colSpan={7}>
                            <div class="empty">No host interfaces match this filter.</div>
                          </td>
                        </tr>
                      }
                    >
                      {(i) => {
                        const kind = classifyInterface(i);
                        const tb = ifaceTypeBadge(kind);
                        return (
                          <tr>
                            <td class="mono" style="font-weight: 700">
                              {i.name}
                            </td>
                            <td class="mono panel-sub">{i.mac || "—"}</td>
                            <td>
                              <span class={tb.cls}>{tb.label}</span>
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
                            <td class="mono">
                              {i.ipv4.length > 0 ? i.ipv4.join(", ") : "—"}
                            </td>
                            <td class="mono">{fmtMem(i.rx_bytes)}</td>
                            <td class="mono">{fmtMem(i.tx_bytes)}</td>
                          </tr>
                        );
                      }}
                    </For>
                  </tbody>
                </table>
              </section>
  );
}
