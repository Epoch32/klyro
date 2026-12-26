import { For, Show } from "@epoch32/visage";
import { Plus, Power, Trash2 } from "lucide-react";
import type { StaticRouteEntry } from "../../api/router";
import { isAdmin } from "../../store";

export function StaticRoutesPanel(props: {
  staticRoutes: () => StaticRouteEntry[];
  busy: () => boolean;
  onAdd: () => void;
  onToggle: (r: StaticRouteEntry) => void;
  onDelete: (r: StaticRouteEntry) => void;
}) {
  return (
    <section class="panel">
      <div class="panel-header">
        <div class="panel-title">Static Routes</div>
        <Show when={isAdmin}>
          {() => (
            <button type="button" class="btn btn-sm" onClick={props.onAdd}>
              <Plus size={13} />
              <span>Add Static Route</span>
            </button>
          )}
        </Show>
      </div>

      <Show
        when={() => props.staticRoutes().length > 0}
        fallback={
          <div style="padding: 16px; text-align: center; color: var(--fg-muted); font-size: 13px">
            No Klyro-managed static routes configured.
          </div>
        }
      >
        {() => (
          <div class="table-wrap">
            <table class="tbl">
              <thead>
                <tr>
                  <th>Destination</th>
                  <th>Next-Hop Gateway</th>
                  <th>Interface</th>
                  <th>Metric</th>
                  <th>Comment</th>
                  <th style="width: 90px"></th>
                </tr>
              </thead>
              <tbody>
                <For<StaticRouteEntry>
                  each={props.staticRoutes}
                  by={(r) =>
                    `${r.id}:${r.destination}:${r.gateway}:${r.interface}:${r.metric ?? ""}:${r.comment}:${r.enabled}`
                  }
                >
                  {(r) => (
                    <tr style={r.enabled ? "" : "opacity: 0.55"}>
                      <td class="mono">
                        <div>{r.destination}</div>
                        {!r.enabled ? (
                          <span class="badge" style="font-size: 10px">Disabled</span>
                        ) : null}
                      </td>
                      <td class="mono">{r.gateway}</td>
                      <td class="mono">{r.interface || "auto"}</td>
                      <td class="mono">{r.metric ?? "default"}</td>
                      <td style="color: var(--fg-muted)">{r.comment || "—"}</td>
                      <td style="text-align: right">
                        <Show when={isAdmin}>
                          {() => (
                            <div class="row" style="justify-content: flex-end; gap: 4px">
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title={r.enabled ? "Disable route" : "Enable route"}
                                disabled={props.busy}
                                onClick={() => props.onToggle(r)}
                              >
                                <Power size={13} />
                              </button>
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                disabled={props.busy}
                                onClick={() => props.onDelete(r)}
                              >
                                <Trash2 size={13} />
                              </button>
                            </div>
                          )}
                        </Show>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        )}
      </Show>
    </section>
  );
}
