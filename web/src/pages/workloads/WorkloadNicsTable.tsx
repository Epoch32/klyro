import { For, Show } from "@epoch32/visage";
import { Network } from "lucide-react";
import type { WorkloadNicInfo } from "../../api";
import { CopyChip } from "../../components/CopyChip";

export function WorkloadNicsTable(props: { nics: () => WorkloadNicInfo[] }) {
  return (
    <Show when={() => props.nics().length > 1 || props.nics().some((n) => Boolean(n.dhcp_ip))}>
      {() => (
        <div style="padding-top: 14px; border-top: 1px solid var(--border); display: flex; flex-direction: column; gap: 10px">
          <div class="row" style="gap: 8px">
            <Network size={14} color="#b4a7e8" />
            <span class="panel-title">Attached Network Interfaces</span>
          </div>
          <div class="table-shell">
            <table>
              <thead>
                <tr>
                  <th>NIC</th>
                  <th>SDN / VLAN</th>
                  <th>Bridge</th>
                  <th>Static IPAM</th>
                  <th>Live DHCP</th>
                  <th>MAC</th>
                </tr>
              </thead>
              <tbody>
                <For<WorkloadNicInfo>
                  each={props.nics}
                  by={(n) =>
                    `${n.index}:${n.network}:${n.bridge}:${n.ip}:${n.dhcp_ip ?? ""}:${n.mac}:${n.primary}`
                  }
                >
                  {(nic) => (
                    <tr>
                      <td class="mono">
                        <div class="row" style="gap: 6px">
                          <span>{`nic${nic.index}`}</span>
                          {nic.primary ? <span class="badge badge-accent">Primary</span> : null}
                        </div>
                      </td>
                      <td class="mono">{nic.network}</td>
                      <td class="mono">{nic.bridge}</td>
                      <td class="mono">
                        <CopyChip value={nic.ip} />
                      </td>
                      <td class="mono">
                        {nic.dhcp_ip ? (
                          <div class="row" style="gap: 6px; flex-wrap: nowrap">
                            <CopyChip value={nic.dhcp_ip} />
                            <span class="badge badge-sage">DHCP</span>
                          </div>
                        ) : (
                          "—"
                        )}
                      </td>
                      <td class="mono" style="color: var(--text-dim)">
                        {nic.mac || "—"}
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </div>
      )}
    </Show>
  );
}
