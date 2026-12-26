import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Film,
  FolderUp,
  Gamepad2,
  KeyRound,
  PauseCircle,
  PlayCircle,
  Plus,
  QrCode,
  RefreshCw,
  Trash2,
  Tv
} from "lucide-react";
import {
  approveCarPairing,
  type CarPairRequest,
  createGuestPass,
  deleteGuestPass,
  denyCarPairing,
  type GuestPassSummary,
  listCarPairings,
  listGuestPasses,
  type PassGameOption,
  type PassScope,
  passShareUrl,
  rotateGuestPass,
  updateGuestPass
} from "../api/passes";
import { formatBytes } from "../api/party";
import { CopyChip } from "../components/CopyChip";
import { Modal } from "../components/Modal";
import { buildQrSvg } from "../utils/qrSvg";

const GIB = 1024 * 1024 * 1024;

function scopeLabel(scope: PassScope): string {
  switch (scope.kind) {
    case "watch_party":
      return "Watch Party";
    case "wallboard":
      return "TV Wallboard";
    case "game_server":
      return scope.server_id === "*" ? "All Game Servers" : `Game: ${scope.server_id}`;
    case "nas_folder":
      return `Folder: ${scope.path}`;
    case "car_device":
      return "Car Companion";
  }
}

export function GuestPassesPage() {
  const passes = signal<GuestPassSummary[]>([]);
  const carPairings = signal<CarPairRequest[]>([]);
  const gameOptions = signal<PassGameOption[]>([]);
  const folderOptions = signal<string[]>([]);
  const loading = signal(true);
  const busy = signal(false);

  const createOpen = signal(false);
  const qrPass = signal<GuestPassSummary | null>(null);
  const qrModalOpen = computed(() => Boolean(qrPass()));

  const kind = signal<"nas_folder" | "game_server">("nas_folder");
  const label = signal("");
  const folderPath = signal("");
  const allowUpload = signal(true);
  const maxFileGb = signal("20");
  const gameId = signal("*");
  const allowWake = signal(true);
  const pin = signal("");
  const expiresHours = signal("48");
  const maxUses = signal("");

  async function refresh() {
    try {
      const [res, pairRes] = await Promise.all([
        listGuestPasses(),
        listCarPairings().catch(() => ({ requests: [] }))
      ]);
      passes.set(res.passes);
      carPairings.set(pairRes.requests || []);
      gameOptions.set(res.games);
      folderOptions.set(res.folder_suggestions);
      if (!folderPath() && res.folder_suggestions.length > 0) {
        folderPath.set(res.folder_suggestions[0]);
      }
    } catch (err: any) {
      toast.error(err?.message || "Could not load guest passes");
    } finally {
      loading.set(false);
    }
  }

  void refresh();

  async function handleApproveCar(req: CarPairRequest) {
    busy.set(true);
    try {
      await approveCarPairing(req.id);
      toast.success(`Approved ${req.device_name}`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Approve failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDenyCar(req: CarPairRequest) {
    busy.set(true);
    try {
      await denyCarPairing(req.id);
      toast.info(`Denied ${req.device_name}`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Deny failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleCreate(e: Event) {
    e.preventDefault();
    const lbl = label().trim();
    if (!lbl) {
      toast.error("Please enter a name for this pass");
      return;
    }
    const maxBytes = Math.max(0.1, Number(maxFileGb()) || 20) * GIB;
    const scope: PassScope =
      kind() === "nas_folder"
        ? {
            kind: "nas_folder",
            path: folderPath().trim(),
            allow_upload: allowUpload(),
            max_file_bytes: Math.round(maxBytes)
          }
        : {
            kind: "game_server",
            server_id: gameId(),
            allow_wake: allowWake()
          };

    busy.set(true);
    try {
      const exp = Number(expiresHours());
      const uses = Number(maxUses());
      const { pass } = await createGuestPass({
        label: lbl,
        scope,
        pin: pin().trim() || undefined,
        expires_in_hours: Number.isFinite(exp) && exp > 0 ? Math.round(exp) : undefined,
        max_uses: Number.isFinite(uses) && uses > 0 ? Math.round(uses) : undefined
      });
      createOpen.set(false);
      label.set("");
      pin.set("");
      toast.success(`Created pass "${pass.label}"`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Could not create pass");
    } finally {
      busy.set(false);
    }
  }

  async function toggleRevoked(p: GuestPassSummary) {
    try {
      await updateGuestPass(p.id, { revoked: !p.revoked });
      toast.success(p.revoked ? "Pass re-enabled" : "Pass paused");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Could not update pass");
    }
  }

  async function handleRotate(p: GuestPassSummary) {
    try {
      await rotateGuestPass(p.id);
      toast.success("Generated a new link — old link stopped working");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Could not rotate link");
    }
  }

  async function handleDelete(p: GuestPassSummary) {
    try {
      await deleteGuestPass(p.id);
      toast.success(`Deleted "${p.label}"`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Could not delete pass");
    }
  }

  const qrSvg = computed(() => {
    const p = qrPass();
    return p ? buildQrSvg(passShareUrl(p)) : null;
  });

  const hasPasses = computed(() => passes().length > 0);
  const isNasCreate = computed(() => kind() === "nas_folder");
  const isGameCreate = computed(() => kind() === "game_server");

  return (
    <div class="party-page">
      <div class="page-header">
        <div>
          <h1 class="page-title">Guest Passes</h1>
          <div class="page-sub">
            Share safe, expiring links for folders, game servers, Watch Parties, and your TV Wallboard — no account needed.
          </div>
        </div>
        <button type="button" class="btn btn-primary" onClick={() => createOpen.set(true)}>
          <Plus size={14} />
          <span>New Guest Pass</span>
        </button>
      </div>

      <Show when={() => carPairings().length > 0}>
        {() => (
          <div class="panel" style="gap: 10px; border-color: var(--accent)">
            <div class="panel-title">Pending Car Pairing Requests</div>
            <For<CarPairRequest> each={carPairings} by={(r) => r.id}>
              {(r) => (
                <div class="row" style="justify-content: space-between; gap: 10px; flex-wrap: wrap">
                  <div>
                    <strong>{r.device_name}</strong>
                    <span class="muted" style="margin-left: 10px">Code: <code>{r.code}</code></span>
                  </div>
                  <div class="row" style="gap: 8px">
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      disabled={() => busy()}
                      onClick={() => void handleApproveCar(r)}
                    >
                      Approve
                    </button>
                    <button
                      type="button"
                      class="btn btn-sm btn-danger"
                      disabled={() => busy()}
                      onClick={() => void handleDenyCar(r)}
                    >
                      Deny
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        )}
      </Show>

      <Show when={() => !loading()} fallback={<div class="panel">Loading passes…</div>}>
        {() => (
          <Show
            when={hasPasses}
            fallback={
              <div class="panel" style="align-items: flex-start; gap: 10px">
                <div class="panel-title">No guest passes yet</div>
                <div class="panel-sub">
                  Create a File Drop link for friends, a Game Night pass so friends can check &amp; start game servers, or start a Watch Party.
                </div>
                <button type="button" class="btn btn-primary btn-sm" onClick={() => createOpen.set(true)}>
                  <Plus size={13} />
                  <span>New Guest Pass</span>
                </button>
              </div>
            }
          >
            {() => (
              <div class="grid-cards">
                <For<GuestPassSummary> each={passes} by={(p) => p.id}>
                  {(p) => {
                    const url = passShareUrl(p);
                    return (
                      <div class="panel" style="gap: 10px">
                        <div class="row" style="justify-content: space-between; gap: 8px">
                          <div class="row" style="gap: 8px; min-width: 0">
                            {p.scope.kind === "watch_party" ? (
                              <Film size={16} />
                            ) : p.scope.kind === "wallboard" ? (
                              <Tv size={16} />
                            ) : p.scope.kind === "game_server" ? (
                              <Gamepad2 size={16} />
                            ) : (
                              <FolderUp size={16} />
                            )}
                            <span class="truncate" style="font-weight: 700">{p.label}</span>
                          </div>
                          <span class={p.active ? "badge badge-ok" : "badge badge-warn"}>
                            {p.revoked
                              ? "Paused"
                              : p.expired
                                ? "Expired"
                                : p.exhausted
                                  ? "Limit hit"
                                  : "Active"}
                          </span>
                        </div>

                        <div class="panel-sub truncate" style="font-size: 12.5px">
                          {scopeLabel(p.scope)}
                          {p.scope.kind === "nas_folder" && p.scope.allow_upload
                            ? ` • Upload up to ${formatBytes(p.scope.max_file_bytes)}`
                            : ""}
                          {p.scope.kind === "game_server" && p.scope.allow_wake
                            ? " • Friends can start server"
                            : ""}
                        </div>

                        <div class="row" style="gap: 8px; flex-wrap: wrap; font-size: 12px; color: var(--text-dim)">
                          <span>
                            {p.max_uses ? `${p.uses} / ${p.max_uses} uses` : `${p.uses} uses`}
                          </span>
                          <Show when={() => p.has_pin}>
                            {() => <span class="badge badge-muted">PIN</span>}
                          </Show>
                          <Show when={() => p.expires_ms !== null}>
                            {() => (
                              <span>
                                {`Expires ${new Date(p.expires_ms!).toLocaleString([], {
                                  month: "short",
                                  day: "numeric",
                                  hour: "2-digit",
                                  minute: "2-digit"
                                })}`}
                              </span>
                            )}
                          </Show>
                        </div>

                        <div class="row" style="gap: 6px; flex-wrap: wrap">
                          <CopyChip value={url} label="Copy Link" />
                          <button type="button" class="btn btn-sm" onClick={() => qrPass.set(p)}>
                            <QrCode size={13} />
                            <span>QR</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-sm"
                            title={p.revoked ? "Resume pass" : "Pause pass"}
                            onClick={() => void toggleRevoked(p)}
                          >
                            {p.revoked ? <PlayCircle size={13} /> : <PauseCircle size={13} />}
                            <span>{p.revoked ? "Resume" : "Pause"}</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-sm"
                            title="Replace link secret"
                            onClick={() => void handleRotate(p)}
                          >
                            <RefreshCw size={13} />
                          </button>
                          <button
                            type="button"
                            class="btn btn-sm btn-danger"
                            title="Delete pass"
                            onClick={() => void handleDelete(p)}
                          >
                            <Trash2 size={13} />
                          </button>
                        </div>
                      </div>
                    );
                  }}
                </For>
              </div>
            )}
          </Show>
        )}
      </Show>

      <Modal open={createOpen} onOpenChange={(v) => createOpen.set(v)}>
        {() => (
          <form class="col" style="gap: 12px" onSubmit={handleCreate}>
            <div class="v-dialog-title row" style="gap: 8px">
              <KeyRound size={16} /> Create Guest Pass
            </div>

            <div>
              <label class="field-label">What are you sharing?</label>
              <select
                class="input"
                value={kind}
                onChange={(e: Event) =>
                  kind.set((e.target as HTMLSelectElement).value as "nas_folder" | "game_server")
                }
              >
                <option value="nas_folder">File Folder (Browse &amp; Upload Drop Box)</option>
                <option value="game_server">Game Night Portal (Status &amp; Start Server)</option>
              </select>
            </div>

            <div>
              <label class="field-label">Pass Name</label>
              <input
                class="input"
                placeholder={isNasCreate() ? "Trip Photos Drop" : "Weekend Minecraft Night"}
                value={label}
                onInput={(e: Event) => label.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <Show when={isNasCreate}>
              {() => (
                <>
                  <div>
                    <label class="field-label">Folder Path on Server</label>
                    <input
                      class="input"
                      placeholder="/var/lib/klyro/guest-drops/trip"
                      value={folderPath}
                      onInput={(e: Event) => folderPath.set((e.target as HTMLInputElement).value)}
                    />
                    <Show when={() => folderOptions().length > 0}>
                      {() => (
                        <div class="row" style="gap: 6px; flex-wrap: wrap; margin-top: 6px">
                          <For<string> each={folderOptions} by={(f) => f}>
                            {(opt) => (
                              <button
                                type="button"
                                class="btn btn-sm"
                                onClick={() => folderPath.set(opt)}
                              >
                                {opt}
                              </button>
                            )}
                          </For>
                        </div>
                      )}
                    </Show>
                  </div>
                  <label class="row" style="gap: 8px">
                    <input
                      type="checkbox"
                      checked={allowUpload}
                      onChange={(e: Event) => allowUpload.set((e.target as HTMLInputElement).checked)}
                    />
                    <span>Let guests upload files into this folder</span>
                  </label>
                  <Show when={allowUpload}>
                    {() => (
                      <div>
                        <label class="field-label">Max file size (GB)</label>
                        <input
                          class="input"
                          type="number"
                          step="1"
                          value={maxFileGb}
                          onInput={(e: Event) => maxFileGb.set((e.target as HTMLInputElement).value)}
                        />
                      </div>
                    )}
                  </Show>
                </>
              )}
            </Show>

            <Show when={isGameCreate}>
              {() => (
                <>
                  <div>
                    <label class="field-label">Game Server</label>
                    <select
                      class="input"
                      value={gameId}
                      onChange={(e: Event) => gameId.set((e.target as HTMLSelectElement).value)}
                    >
                      <option value="*">All Game Servers</option>
                      <For<PassGameOption> each={gameOptions} by={(g) => g.id}>
                        {(g) => <option value={g.id}>{`${g.name} (${g.game_name || "Game"})`}</option>}
                      </For>
                    </select>
                  </div>
                  <label class="row" style="gap: 8px">
                    <input
                      type="checkbox"
                      checked={allowWake}
                      onChange={(e: Event) => allowWake.set((e.target as HTMLInputElement).checked)}
                    />
                    <span>Let friends start a sleeping or stopped server</span>
                  </label>
                </>
              )}
            </Show>

            <div class="grid-2" style="gap: 10px">
              <div>
                <label class="field-label">PIN (optional)</label>
                <input
                  class="input"
                  placeholder="Optional PIN"
                  value={pin}
                  onInput={(e: Event) => pin.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div>
                <label class="field-label">Expires in (hours, 0 = never)</label>
                <input
                  class="input"
                  type="number"
                  value={expiresHours}
                  onInput={(e: Event) => expiresHours.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div>
              <label class="field-label">Max people who can open link (blank = unlimited)</label>
              <input
                class="input"
                type="number"
                placeholder="Unlimited"
                value={maxUses}
                onInput={(e: Event) => maxUses.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="row" style="justify-content: flex-end; gap: 8px">
              <button type="button" class="btn" onClick={() => createOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Create Pass
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={qrModalOpen} onOpenChange={(v) => !v && qrPass.set(null)} size="sm">
        {() => (
          <div class="col" style="gap: 12px; align-items: center; text-align: center">
            <div class="v-dialog-title">{() => qrPass()?.label}</div>
            <Show when={() => Boolean(qrSvg())}>
              {() => (
                <div style="background: #fff; padding: 12px; border-radius: 12px; width: 220px; height: 220px; margin: 0 auto">
                  <svg viewBox={qrSvg()!.viewBox} shape-rendering="crispEdges" style="width: 100%; height: 100%; display: block">
                    <path d={qrSvg()!.path} fill="#0b0f17" />
                  </svg>
                </div>
              )}
            </Show>
            <Show when={() => Boolean(qrPass())}>
              {() => <CopyChip value={passShareUrl(qrPass()!)} label="Copy Link" />}
            </Show>
          </div>
        )}
      </Modal>
    </div>
  );
}
