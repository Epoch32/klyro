import { apiFetch } from "../api";

export interface NasShare {
  id: string;
  name: string;
  path: string;
  comment: string;
  enabled: boolean;
  smb_enabled: boolean;
  smb_guest_ok: boolean;
  smb_read_only: boolean;
  smb_time_machine: boolean;
  smb_valid_users: string[];
  nfs_enabled: boolean;
  nfs_allowed_cidrs: string[];
  nfs_read_only: boolean;
  nfs_root_squash: boolean;
  webdav_enabled: boolean;
  webdav_read_only: boolean;
}

export interface SmbSessionInfo {
  pid: string;
  username: string;
  machine: string;
  ip: string;
  protocol: string;
}

export interface SharesOverview {
  samba_installed: boolean;
  nfs_installed: boolean;
  shares: NasShare[];
  smb_users: string[];
  sessions: SmbSessionInfo[];
}

export const nasSharesApi = {
  overview: () => apiFetch<SharesOverview>("/v1/nas/shares"),
  upsertShare: (share: NasShare) =>
    apiFetch<{ ok: boolean; share: NasShare; message: string }>("/v1/nas/shares", {
      method: "POST",
      body: JSON.stringify(share)
    }),
  deleteShare: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/nas/shares/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  apply: () =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/shares/apply", { method: "POST" }),
  upsertSmbUser: (username: string, password: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/shares/smb-users", {
      method: "POST",
      body: JSON.stringify({ username, password })
    }),
  deleteSmbUser: (username: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/shares/smb-users/${encodeURIComponent(username)}`,
      { method: "DELETE" }
    )
};
