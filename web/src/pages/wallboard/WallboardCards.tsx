import { For, Show } from "@epoch32/visage";
import { Gamepad2, Server } from "lucide-react";
import { formatBytes } from "../../api/party";
import type {
  WallboardGameSummary,
  WallboardPoolSummary,
  WallboardSnapshot,
  WallboardWorkloadSummary
} from "../../api/wallboard";

export function WallboardGamesCard(props: {
  snapshot: () => WallboardSnapshot;
  show: () => boolean;
  hasGames: () => boolean;
}) {
  const s = props.snapshot;
  return (
    <Show when={props.show}>
      {() => (
        <div class="wallboard-card">
          <div class="wallboard-card-title">
            <span class="row" style="gap: 8px">
              <Gamepad2 size={16} /> Game Servers
            </span>
            <span class="wallboard-meta">{() => `${s().games.length} total`}</span>
          </div>
          <Show
            when={props.hasGames}
            fallback={<div class="wallboard-meta">No game servers set up yet.</div>}
          >
            {() => (
              <div class="col" style="gap: 8px">
                <For<WallboardGameSummary> each={() => s().games} by={(g) => g.id}>
                  {(g) => (
                    <div class="wallboard-game-row">
                      <Show when={() => Boolean(g.artwork_url)}>
                        {() => <img class="wallboard-game-art" src={g.artwork_url} alt={g.game_name} />}
                      </Show>
                      <div class="col" style="gap: 2px; min-width: 0; flex: 1">
                        <div class="truncate" style="font-weight: 700">{g.name}</div>
                        <div class="wallboard-meta truncate">
                          {g.game_name || "Game"}
                          {g.primary_port ? ` • Port ${g.primary_port}` : ""}
                        </div>
                      </div>
                      <span class={g.state === "running" ? "badge badge-ok" : "badge badge-muted"}>
                        {g.state === "running"
                          ? g.players !== null
                            ? `${g.players}${g.max_players ? `/${g.max_players}` : ""} playing`
                            : "Online"
                          : "Off"}
                      </span>
                    </div>
                  )}
                </For>
              </div>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}

export function WallboardWorkloadsCard(props: {
  snapshot: () => WallboardSnapshot;
  show: () => boolean;
  hasWorkloads: () => boolean;
  hasPools: () => boolean;
}) {
  const s = props.snapshot;
  return (
    <Show when={props.show}>
      {() => (
        <div class="wallboard-card">
          <div class="wallboard-card-title">
            <span class="row" style="gap: 8px">
              <Server size={16} /> Running Apps &amp; VMs
            </span>
            <span class="wallboard-meta">
              {() => `${s().workloads_running} active • ${s().workloads_sleeping} sleeping`}
            </span>
          </div>
          <Show
            when={props.hasWorkloads}
            fallback={<div class="wallboard-meta">No apps or VMs created yet.</div>}
          >
            {() => (
              <div class="wallboard-workload-grid">
                <For<WallboardWorkloadSummary>
                  each={() => s().top_workloads}
                  by={(w) => w.id}
                >
                  {(w) => (
                    <div class="wallboard-mini-tile">
                      <div class="row" style="justify-content: space-between; gap: 6px">
                        <strong class="truncate" style="font-size: 13px">{w.id}</strong>
                        <span class={w.state === "running" ? "badge badge-ok" : "badge badge-muted"}>
                          {w.sleeping ? "Sleep" : w.state === "running" ? "On" : "Off"}
                        </span>
                      </div>
                      <div class="wallboard-meta">
                        {`${w.vcpus} CPU • ${formatBytes(w.memory_bytes)}`}
                      </div>
                    </div>
                  )}
                </For>
              </div>
            )}
          </Show>

          <Show when={props.hasPools}>
            {() => (
              <div class="col" style="gap: 6px; margin-top: 4px">
                <div class="wallboard-meta" style="font-weight: 700">Drives</div>
                <For<WallboardPoolSummary> each={() => s().pools} by={(p) => p.mountpoint}>
                  {(p) => (
                    <div class="row" style="justify-content: space-between; font-size: 12.5px">
                      <span class="truncate">{p.mountpoint || p.name}</span>
                      <span class="wallboard-meta">
                        {`${formatBytes(p.used_bytes)} / ${formatBytes(p.total_bytes)} (${Math.round(p.used_pct)}%)`}
                      </span>
                    </div>
                  )}
                </For>
              </div>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}
