import { apiFetch } from "../api";

export interface IscsiTargetView {
  id: string;
  iqn: string;
  backstore_kind: "block" | "fileio";
  backing_path: string;
  size_gb: number;
  portal_ip: string;
  portal_port: number;
  allowed_initiators: string[];
  chap_enabled: boolean;
  chap_user: string;
  read_only: boolean;
  enabled: boolean;
  active_in_kernel: boolean;
}

export interface IscsiOverview {
  targetcli_installed: boolean;
  targets: IscsiTargetView[];
}

export const nasIscsiApi = {
  overview: () => apiFetch<IscsiOverview>("/v1/nas/iscsi"),
  upsertTarget: (payload: {
    id: string;
    iqn?: string;
    backstore_kind: "block" | "fileio";
    backing_path?: string;
    size_gb?: number;
    portal_ip?: string;
    portal_port?: number;
    allowed_initiators?: string[];
    chap_enabled?: boolean;
    chap_user?: string;
    chap_password?: string;
    read_only?: boolean;
    enabled?: boolean;
  }) =>
    apiFetch<{ ok: boolean; target: IscsiTargetView; message: string }>("/v1/nas/iscsi/targets", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteTarget: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/iscsi/targets/${encodeURIComponent(id)}`,
      { method: "DELETE" }
    ),
  applyAll: () =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/iscsi/apply", { method: "POST" })
};
