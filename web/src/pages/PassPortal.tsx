import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, FolderUp, Gamepad2, KeyRound, Play, RefreshCw, Upload } from "lucide-react";
import {
  getPassPublicInfo,
  type GuestPassPublicInfo,
  listPassFiles,
  listPassGames,
  passFileDownloadUrl,
  type PassFolderFile,
  type PassGameView,
  redeemGuestPass,
  uploadFileToPassFolder,
  wakePassGame
} from "../api/passes";
import { formatBytes } from "../api/party";
import { CopyChip } from "../components/CopyChip";

export function PassPortalPage(props: { passId: string; passKey: string }) {
  const info = signal<GuestPassPublicInfo | null>(null);
  const infoErr = signal("");
  const loading = signal(true);
  const sessionToken = signal("");
  const pin = signal("");
  const joining = signal(false);

  const games = signal<PassGameView[]>([]);
  const files = signal<PassFolderFile[]>([]);
  const allowUpload = signal(false);
  const maxFileBytes = signal(0);
  const uploadNote = signal("");
  const uploadLoaded = signal(0);
  const uploadTotal = signal(0);
  const uploading = signal(false);

  async function loadPortalData(tok: string, kind: GuestPassPublicInfo["kind"]) {
    if (kind === "game_server") {
      const res = await listPassGames(props.passId, tok);
      games.set(res.games);
    } else if (kind === "nas_folder") {
      const res = await listPassFiles(props.passId, tok);
      files.set(res.files);
      allowUpload.set(res.allow_upload);
      maxFileBytes.set(res.max_file_bytes);
    }
  }

  async function redeemWithPin(pinVal?: string) {
    joining.set(true);
    try {
      const res = await redeemGuestPass(props.passId, {
        key: props.passKey,
        pin: pinVal
      });
      if (res.redirect_path) {
        window.location.replace(res.redirect_path);
        return;
      }
      sessionToken.set(res.session_token);
      info.set(res.pass);
      await loadPortalData(res.session_token, res.pass.kind);
    } catch (err: any) {
      toast.error(err?.message || "Could not open guest pass");
    } finally {
      joining.set(false);
    }
  }

  async function bootstrap() {
    if (!props.passKey) {
      infoErr.set("Missing pass key in link.");
      loading.set(false);
      return;
    }
    try {
      const inf = await getPassPublicInfo(props.passId, props.passKey);
      info.set(inf);
      if (inf.active && !inf.requires_pin) {
        await redeemWithPin(undefined);
      }
    } catch (err: any) {
      infoErr.set(err?.message || "Guest pass not found or expired");
    } finally {
      loading.set(false);
    }
  }

  void bootstrap();

  async function handleWake(serverId: string) {
    try {
      const res = await wakePassGame(props.passId, serverId, sessionToken());
      toast.success(res.message || "Starting server…");
      await loadPortalData(sessionToken(), "game_server");
    } catch (err: any) {
      toast.error(err?.message || "Could not start server");
    }
  }

  async function handleFilePick(e: Event) {
    const file = (e.target as HTMLInputElement).files?.[0];
    (e.target as HTMLInputElement).value = "";
    if (!file) return;
    if (maxFileBytes() > 0 && file.size > maxFileBytes()) {
      toast.error(`File exceeds limit (${formatBytes(maxFileBytes())})`);
      return;
    }
    uploading.set(true);
    uploadLoaded.set(0);
    uploadTotal.set(file.size);
    uploadNote.set(`Uploading ${file.name}…`);
    try {
      await uploadFileToPassFolder(props.passId, sessionToken(), file, (loaded, total) => {
        uploadLoaded.set(loaded);
        uploadTotal.set(total);
      });
      toast.success(`Uploaded ${file.name}`);
      await loadPortalData(sessionToken(), "nas_folder");
    } catch (err: any) {
      toast.error(err?.message || "Upload failed");
    } finally {
      uploading.set(false);
      uploadNote.set("");
    }
  }

  const hasSession = computed(() => Boolean(sessionToken()));
  const isLoaded = computed(() => !loading());
  const hasInfo = computed(() => Boolean(info()) && !infoErr());
  const isInactive = computed(() => Boolean(info()) && !info()!.active);
  const showPinPrompt = computed(() => Boolean(info()?.active) && !hasSession());
  const isGamePass = computed(() => hasSession() && info()?.kind === "game_server");
  const isNasPass = computed(() => hasSession() && info()?.kind === "nas_folder");
  const hasFiles = computed(() => files().length > 0);
  const hasGames = computed(() => games().length > 0);

  return (
    <div class="auth-gate" style="padding: 20px">
      <div class="auth-card" style="max-width: 760px; width: 100%; gap: 16px">
        <Show
          when={isLoaded}
          fallback={<div class="panel-sub">Checking your guest pass…</div>}
        >
          {() => (
            <Show
              when={hasInfo}
              fallback={
                <div class="col" style="gap: 10px">
                  <div class="brand" style="padding: 0"><span>klyro</span></div>
                  <h1 class="page-title">Pass Unavailable</h1>
                  <div class="panel-sub">{() => infoErr() || "This link is invalid or expired."}</div>
                </div>
              }
            >
              {() => (
                <>
                  <div class="row" style="justify-content: space-between; gap: 10px; flex-wrap: wrap">
                    <div class="row" style="gap: 10px">
                      {info()!.kind === "game_server" ? <Gamepad2 size={20} /> : <FolderUp size={20} />}
                      <div>
                        <h1 class="page-title" style="font-size: 22px">{() => info()!.label}</h1>
                        <div class="panel-sub">Shared via Klyro Guest Pass</div>
                      </div>
                    </div>
                    <Show when={hasSession}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-sm"
                          onClick={() => void loadPortalData(sessionToken(), info()!.kind)}
                        >
                          <RefreshCw size={13} />
                          <span>Refresh</span>
                        </button>
                      )}
                    </Show>
                  </div>

                  <Show when={isInactive}>
                    {() => (
                      <div class="badge badge-warn">
                        This guest pass is paused, expired, or reached its use limit.
                      </div>
                    )}
                  </Show>

                  <Show when={showPinPrompt}>
                    {() => (
                      <form
                        class="col"
                        style="gap: 10px"
                        onSubmit={(e: Event) => {
                          e.preventDefault();
                          void redeemWithPin(pin());
                        }}
                      >
                        <label class="field-label row" style="gap: 6px">
                          <KeyRound size={14} /> Enter PIN to open
                        </label>
                        <input
                          class="input"
                          type="password"
                          placeholder="PIN"
                          value={pin}
                          onInput={(e: Event) => pin.set((e.target as HTMLInputElement).value)}
                        />
                        <button type="submit" class="btn btn-primary" disabled={joining}>
                          Open Pass
                        </button>
                      </form>
                    )}
                  </Show>

                  <Show when={isGamePass}>
                    {() => (
                      <Show
                        when={hasGames}
                        fallback={<div class="panel-sub">No game servers matched this pass.</div>}
                      >
                        {() => (
                          <div class="col" style="gap: 10px">
                            <For<PassGameView> each={games} by={(g) => g.id}>
                              {(g) => (
                                <div class="panel" style="gap: 10px">
                                  <div class="row" style="justify-content: space-between; gap: 10px; flex-wrap: wrap">
                                    <div class="row" style="gap: 12px">
                                      <Show when={() => Boolean(g.artwork_url)}>
                                        {() => (
                                          <img
                                            src={g.artwork_url}
                                            alt={g.game_name}
                                            style="width: 92px; height: 44px; object-fit: cover; border-radius: 6px"
                                          />
                                        )}
                                      </Show>
                                      <div>
                                        <div style="font-weight: 700">{g.name}</div>
                                        <div class="panel-sub">
                                          {g.game_name || "Game Server"}
                                          {g.primary_port ? ` • Port ${g.primary_port}` : ""}
                                        </div>
                                      </div>
                                    </div>
                                    <div class="row" style="gap: 8px">
                                      <span class={g.state === "running" ? "badge badge-ok" : "badge badge-muted"}>
                                        {g.state === "running"
                                          ? g.players !== null
                                            ? `${g.players}${g.max_players ? `/${g.max_players}` : ""} online`
                                            : "Online"
                                          : g.state === "starting"
                                            ? "Starting…"
                                            : "Sleeping / Off"}
                                      </span>
                                      <Show when={() => g.primary_port !== null}>
                                        {() => (
                                          <CopyChip
                                            value={`${window.location.hostname}:${g.primary_port}`}
                                            label="Copy Address"
                                          />
                                        )}
                                      </Show>
                                      <Show when={() => g.allow_wake && g.state !== "running" && g.state !== "starting"}>
                                        {() => (
                                          <button
                                            type="button"
                                            class="btn btn-primary btn-sm"
                                            onClick={() => void handleWake(g.id)}
                                          >
                                            <Play size={13} />
                                            <span>Start Server</span>
                                          </button>
                                        )}
                                      </Show>
                                    </div>
                                  </div>
                                </div>
                              )}
                            </For>
                          </div>
                        )}
                      </Show>
                    )}
                  </Show>

                  <Show when={isNasPass}>
                    {() => (
                      <div class="col" style="gap: 12px">
                        <Show when={allowUpload}>
                          {() => (
                            <div class="row" style="justify-content: space-between; gap: 10px; flex-wrap: wrap">
                              <label class="btn btn-primary" style="cursor: pointer">
                                <Upload size={14} />
                                <span>Upload File</span>
                                <input type="file" style="display: none" onChange={handleFilePick} />
                              </label>
                              <span class="panel-sub">
                                {() => `Max file size: ${formatBytes(maxFileBytes())}`}
                              </span>
                            </div>
                          )}
                        </Show>

                        <Show when={uploading}>
                          {() => (
                            <div class="panel" style="gap: 6px">
                              <div class="panel-sub">{uploadNote}</div>
                              <div class="party-progress-track">
                                <div
                                  class="party-progress-fill"
                                  style={() =>
                                    `width: ${Math.min(100, Math.round((uploadLoaded() / Math.max(1, uploadTotal())) * 100))}%`
                                  }
                                />
                              </div>
                              <div class="mono" style="font-size: 11px; color: var(--text-dim)">
                                {() => `${formatBytes(uploadLoaded())} / ${formatBytes(uploadTotal())}`}
                              </div>
                            </div>
                          )}
                        </Show>

                        <Show
                          when={hasFiles}
                          fallback={<div class="panel-sub">This shared folder is currently empty.</div>}
                        >
                          {() => (
                            <div class="col" style="gap: 8px">
                              <For<PassFolderFile> each={files} by={(f) => f.name}>
                                {(f) => (
                                  <div class="panel row" style="justify-content: space-between; gap: 10px">
                                    <div class="col" style="gap: 2px; min-width: 0">
                                      <strong class="truncate">{f.name}</strong>
                                      <span class="panel-sub">{formatBytes(f.size_bytes)}</span>
                                    </div>
                                    <a
                                      class="btn btn-sm"
                                      href={passFileDownloadUrl(props.passId, f.name, sessionToken())}
                                    >
                                      <Download size={13} />
                                      <span>Download</span>
                                    </a>
                                  </div>
                                )}
                              </For>
                            </div>
                          )}
                        </Show>
                      </div>
                    )}
                  </Show>
                </>
              )}
            </Show>
          )}
        </Show>
      </div>
    </div>
  );
}
