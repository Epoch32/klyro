import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { Maximize2, Minimize2, Server, Terminal as TerminalIcon } from "lucide-react";
import type { WorkloadItem } from "../api";
import { WebTerminal } from "../components/WebTerminal";
import { host, isAdmin, workloads } from "../store";

export function ConsolePage() {
  const selectedTarget = signal<string>("host");
  const sessionKey = signal<number>(0);
  const fullscreen = signal<boolean>(false);

  const activeInstances = computed(() => [
    { key: `${selectedTarget()}#${sessionKey()}`, target: selectedTarget() }
  ]);

  function switchTarget(target: string) {
    selectedTarget.set(target);
    sessionKey.update((k) => k + 1);
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.key === "Escape" && fullscreen()) {
      fullscreen.set(false);
    }
  }
  window.addEventListener("keydown", onKeyDown);
  onCleanup(() => window.removeEventListener("keydown", onKeyDown));

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Console</h1>
          <p class="page-subtitle">
            Full-duplex WebSocket terminal attached to this host or any VM/container.
          </p>
        </div>
        <div class="row">
          <span class="badge badge-muted mono">
            <Server size={12} />
            <span>{() => host()?.hostname ?? "local host"}</span>
          </span>
          <button
            type="button"
            class="btn btn-sm"
            onClick={() => fullscreen.update((v) => !v)}
          >
            {() => (fullscreen() ? <Minimize2 size={13} /> : <Maximize2 size={13} />)}
            <span>{() => (fullscreen() ? "Exit Focus" : "Focus Mode")}</span>
          </button>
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
                <span class="truncate">{() => host()?.hostname ?? "Host Shell"}</span>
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
                          <span class="mono truncate">{w.id}</span>
                        </span>
                        <span class={w.state === "running" ? "dot dot-sage" : "dot dot-dim"} />
                      </button>
                    )}
                  </For>
                </>
              )}
            </Show>
          </div>
        </aside>

        <div
          class={() => (fullscreen() ? "console-fullscreen" : "")}
          style="min-width: 0"
        >
          <Show when={fullscreen}>
            {() => (
              <div
                class="row"
                style="justify-content: flex-end; padding-bottom: 8px; background: var(--bg)"
              >
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => fullscreen.set(false)}
                >
                  <Minimize2 size={13} />
                  <span>Exit Focus (Esc)</span>
                </button>
              </div>
            )}
          </Show>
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
              <For<{ key: string; target: string }> each={activeInstances} by={(item) => item.key}>
                {(item) => (
                  <WebTerminal
                    target={item.target}
                    title={
                      item.target === "host"
                        ? `Host Shell · ${host()?.hostname ?? "nexus"}`
                        : `Workload Console · ${item.target.replace("workload:", "")}`
                    }
                    height="max(460px, calc(100vh - 220px))"
                  />
                )}
              </For>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}
