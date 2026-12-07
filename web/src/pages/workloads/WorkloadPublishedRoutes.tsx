import { computed, For, Show } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { ExternalLink, Globe, ShieldCheck } from "lucide-react";
import type { PublishedRoute } from "../../api";
import { isAdmin, publishedRoutes, publishRouteWorkloadId } from "../../store";

export function WorkloadPublishedRoutes(props: {
  workloadId: string;
  workloadIp: () => string | undefined;
}) {
  const navigate = useNavigate();

  const workloadRoutes = computed<PublishedRoute[]>(() => {
    const ip = props.workloadIp() || "";
    return publishedRoutes().routes.filter(
      (r) => r.workload_id === props.workloadId || (Boolean(ip) && r.upstream_host === ip)
    );
  });

  function openPublishRoute() {
    publishRouteWorkloadId.set(props.workloadId);
    navigate("/networking?tab=routes");
  }

  return (
    <div style="padding-top: 14px; border-top: 1px solid var(--border); display: flex; flex-direction: column; gap: 10px">
      <div class="panel-header">
        <div class="row" style="gap: 8px">
          <Globe size={14} color="#b4a7e8" />
          <span class="panel-title">Published HTTPS Routes</span>
        </div>
        <Show when={isAdmin}>
          {() => (
            <button type="button" class="btn btn-sm" onClick={openPublishRoute}>
              <Globe size={12} />
              <span>Publish HTTPS Route</span>
            </button>
          )}
        </Show>
      </div>
      <Show
        when={() => workloadRoutes().length > 0}
        fallback={<span class="panel-sub">No published routes.</span>}
      >
        {() => (
          <div class="table-shell">
            <table>
              <thead>
                <tr>
                  <th>Public URL</th>
                  <th>Upstream Port</th>
                  <th>Access Policy</th>
                </tr>
              </thead>
              <tbody>
                <For<PublishedRoute>
                  each={workloadRoutes}
                  by={(r) =>
                    `${r.hostname}:${r.upstream_scheme}:${r.upstream_port}:${r.protect_sso}`
                  }
                >
                  {(r) => (
                    <tr>
                      <td>
                        <a
                          href={`https://${r.hostname}`}
                          target="_blank"
                          rel="noopener noreferrer"
                          class="mono"
                          style="font-weight: 700; color: var(--text); text-decoration: none; display: inline-flex; align-items: center; gap: 6px"
                        >
                          <span>{`https://${r.hostname}`}</span>
                          <ExternalLink size={12} color="#b4a7e8" />
                        </a>
                      </td>
                      <td class="mono">{`${r.upstream_scheme}://:${r.upstream_port}`}</td>
                      <td>
                        <span class={r.protect_sso ? "badge badge-accent" : "badge badge-sage"}>
                          {r.protect_sso ? <ShieldCheck size={12} /> : null}
                          <span>{r.protect_sso ? "Authelia SSO" : "Public"}</span>
                        </span>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        )}
      </Show>
    </div>
  );
}
