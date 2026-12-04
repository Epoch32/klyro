import { For, Show, signal } from "@epoch32/visage";
import { Server, Terminal as TerminalIcon } from "lucide-react";
import type { WorkloadItem } from "../api";
import { WebTerminal } from "../components/WebTerminal";
import { host, isAdmin, workloads } from "../store";

export function ConsolePage() {
  const selectedTarget = signal<string>("host");
  const sessionKey = signal<number>(0);

  function switchTarget(target: string) {
    selectedTarget.set(target);
    sessionKey.update((k) => k + 1);
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Console</h1>
          <p class="page-subtitle">
            Interactive POSIX PTY shell on this node or attached directly to running containers.
          </p>
        </div>
        <div class="row">
          <span class="badge badge-muted mono">
            <Server size={12} />
            <span>{() => host()?.hostname ?? "local host"}</span>
          </span>
        </div>
      </header>

      <div class="console-layout">
        <aside class="panel console-targets">
          <div class="panel-title">Targets</div>
          <div class="nav-section">
            <button
              type="button"
              class={() => (selectedTarget() === "host" ? "nav-link active" : "nav-link")}
              onClick={() => switchTarget("host")}
            >
              <span class="nav-link-inner">
                <Server size={14} />
                <span>{() => host()?.hostname ?? "Host Shell"}</span>
              </span>
              <span class="dot dot-sage" />
            </button>

            <Show when={() => workloads().length > 0}>
              {() => (
                <>
                  <div class="nav-heading" style="margin-top: 8px">
                    Workloads
                  </div>
                  <For<WorkloadItem> each={workloads} by={(w) => w.id}>
                    {(w) => (
                      <button
                        type="button"
                        class={() =>
                          selectedTarget() === `workload:${w.id}`
                            ? "nav-link active"
                            : "nav-link"
                        }
                        onClick={() => switchTarget(`workload:${w.id}`)}
                      >
                        <span class="nav-link-inner">
                          <TerminalIcon size={14} />
                          <span class="mono">{w.id}</span>
                        </span>
                        <span
                          class={w.state === "running" ? "dot dot-sage" : "dot dot-dim"}
                        />
                      </button>
                    )}
                  </For>
                </>
              )}
            </Show>
          </div>
        </aside>

        <div style="min-width: 0">
          <Show
            when={() => isAdmin() || selectedTarget().startsWith("workload:")}
            fallback={
              <div class="panel">
                <div class="panel-title">Admin role required</div>
                <p class="panel-sub">
                  Host shell access requires the Admin role. Select a workload on the left if you
                  have Operator permissions.
                </p>
              </div>
            }
          >
            {() => (
              <Show when={() => sessionKey() >= 0 && Boolean(selectedTarget())}>
                {() => (
                  <WebTerminal
                    target={selectedTarget()}
                    title={
                      selectedTarget() === "host"
                        ? `Host Shell · ${host()?.hostname ?? "nexus"}`
                        : `Workload Shell · ${selectedTarget().replace("workload:", "")}`
                    }
                    height="520px"
                  />
                )}
              </Show>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}
