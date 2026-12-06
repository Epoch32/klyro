export interface GamePort {
  port: number;
  protocol: "udp" | "tcp" | "both" | string;
  label: string;
  is_query?: boolean;
}

export interface GameMount {
  host_subdir: string;
  container_path: string;
}

export interface GameEnvField {
  key: string;
  label: string;
  default_value: string;
  secret: boolean;
  placeholder: string;
  help: string;
}

export interface GameArtwork {
  header_url: string;
  hero_url: string;
  logo_url: string;
}

export interface GamePreset {
  id: string;
  name: string;
  tagline: string;
  game_appid: number;
  server_appid: number;
  oci_image: string;
  runtime_badge: string;
  recommended_cpus: number;
  recommended_mem_mib: number;
  ports: GamePort[];
  mounts: GameMount[];
  env_fields: GameEnvField[];
  artwork: GameArtwork;
}

export interface A2sStatus {
  reachable: boolean;
  server_name: string;
  map: string;
  players: number;
  max_players: number;
  version: string;
}

export interface SteamProgress {
  phase: string;
  percent: number;
  bytes_done: number;
  bytes_total: number;
}

export interface GameServerView {
  id: string;
  name: string;
  preset_id: string;
  game_name: string;
  game_appid: number;
  server_appid: number;
  oci_image: string;
  runtime_badge: string;
  cpus: number;
  mem_mib: number;
  ports: GamePort[];
  mounts: GameMount[];
  env: Record<string, string>;
  startup_cmd: string;
  steam_branch: string;
  autostart: boolean;
  created_at_ms: number;
  state: "running" | "starting" | "stopped" | "failed" | string;
  artwork: GameArtwork;
  data_dir: string;
  primary_port: number | null;
  a2s: A2sStatus | null;
  steam_progress: SteamProgress | null;
}

export interface EditableFileEntry {
  rel_path: string;
  size_bytes: number;
}

export interface DiscoveredEnvVar {
  key: string;
  default_value: string;
  secret: boolean;
}

export interface SteamAppLookup {
  appid: number;
  parent_appid: number;
  name: string;
  app_type: string;
  description: string;
  os_list: string[];
  windows_only: boolean;
  branches: string[];
  suggested_launch: string;
  artwork: GameArtwork;
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    credentials: "include",
    headers: {
      "Content-Type": "application/json",
      ...(init?.headers ?? {})
    },
    ...init
  });
  const text = await res.text();
  let data: any = {};
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { error: text };
    }
  }
  if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
  return data as T;
}

export const gamesApi = {
  catalog: () =>
    req<{ containerd_installed: boolean; presets: GamePreset[] }>("/v1/games/catalog"),

  steamLookup: (appid: number) =>
    req<SteamAppLookup>(`/v1/games/steam/lookup?appid=${encodeURIComponent(String(appid))}`),

  list: () =>
    req<{ containerd_installed: boolean; servers: GameServerView[] }>("/v1/games"),

  create: (payload: {
    id: string;
    name: string;
    preset_id: string;
    game_name?: string;
    game_appid?: number;
    server_appid?: number;
    oci_image?: string;
    cpus?: number;
    mem_mib?: number;
    ports?: GamePort[];
    env?: Record<string, string>;
    startup_cmd?: string;
    steam_branch?: string;
    autostart?: boolean;
    auto_start_now?: boolean;
  }) =>
    req<{ ok: boolean; task_id: string; server: GameServerView }>("/v1/games", {
      method: "POST",
      body: JSON.stringify(payload)
    }),

  get: (id: string) =>
    req<{
      server: GameServerView;
      preset: GamePreset | null;
      files: EditableFileEntry[];
      discovered_env: DiscoveredEnvVar[];
      detected_launchers: string[];
      satisfactory_unclaimed: boolean | null;
    }>(`/v1/games/${encodeURIComponent(id)}`),

  satisfactoryClaim: (
    id: string,
    payload: { server_name?: string; admin_password: string; client_password?: string }
  ) =>
    req<{ ok: boolean; message: string }>(
      `/v1/games/${encodeURIComponent(id)}/satisfactory/claim`,
      {
        method: "POST",
        body: JSON.stringify(payload)
      }
    ),

  update: (
    id: string,
    payload: {
      name?: string;
      cpus?: number;
      mem_mib?: number;
      ports?: GamePort[];
      env?: Record<string, string>;
      startup_cmd?: string;
      steam_branch?: string;
      autostart?: boolean;
    }
  ) =>
    req<{ ok: boolean; server: GameServerView }>(`/v1/games/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload)
    }),

  remove: (id: string, purge = false) =>
    req<{ ok: boolean }>(`/v1/games/${encodeURIComponent(id)}?purge=${purge ? "true" : "false"}`, {
      method: "DELETE"
    }),

  action: (id: string, action: "start" | "stop" | "restart" | "update" | "open_ports") =>
    req<{ ok: boolean; message: string; task_id?: string | null }>(
      `/v1/games/${encodeURIComponent(id)}/action`,
      {
        method: "POST",
        body: JSON.stringify({ action })
      }
    ),

  logs: (id: string, lines = 160) =>
    req<{ state: string; logs: string; steam_progress: SteamProgress | null }>(
      `/v1/games/${encodeURIComponent(id)}/logs?lines=${lines}`
    ),

  readFile: (id: string, path: string) =>
    req<{ path: string; content: string }>(
      `/v1/games/${encodeURIComponent(id)}/files?path=${encodeURIComponent(path)}`
    ),

  writeFile: (id: string, path: string, content: string) =>
    req<{ ok: boolean; path: string }>(`/v1/games/${encodeURIComponent(id)}/files`, {
      method: "PUT",
      body: JSON.stringify({ path, content })
    })
};
