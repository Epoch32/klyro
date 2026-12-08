import { apiFetch } from "../api";

export interface NasFileRoot {
  id: string;
  label: string;
  kind: string;
  path: string;
}

export interface NasFileEntry {
  name: string;
  rel_path: string;
  is_dir: boolean;
  size_bytes: number;
  modified_ms: number;
  mode_octal: string;
  mime: string;
  is_archive: boolean;
}

export const nasFilesApi = {
  roots: () => apiFetch<{ roots: NasFileRoot[] }>("/v1/nas/files/roots"),
  list: (root: string, path: string) =>
    apiFetch<{ root: string; path: string; entries: NasFileEntry[] }>(
      `/v1/nas/files?root=${encodeURIComponent(root)}&path=${encodeURIComponent(path)}`
    ),
  read: (root: string, path: string) =>
    apiFetch<{ content: string; size_bytes: number }>(
      `/v1/nas/files/read?root=${encodeURIComponent(root)}&path=${encodeURIComponent(path)}`
    ),
  write: (root: string, path: string, content: string) =>
    apiFetch<{ ok: boolean }>("/v1/nas/files/write", {
      method: "PUT",
      body: JSON.stringify({ root, path, content })
    }),
  mkdir: (root: string, path: string) =>
    apiFetch<{ ok: boolean }>("/v1/nas/files/mkdir", {
      method: "POST",
      body: JSON.stringify({ root, path })
    }),
  rename: (root: string, from: string, to: string) =>
    apiFetch<{ ok: boolean }>("/v1/nas/files/rename", {
      method: "POST",
      body: JSON.stringify({ root, from, to })
    }),
  chmod: (root: string, path: string, mode: string) =>
    apiFetch<{ ok: boolean }>("/v1/nas/files/chmod", {
      method: "POST",
      body: JSON.stringify({ root, path, mode })
    }),
  extract: (root: string, path: string, dest: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/files/extract", {
      method: "POST",
      body: JSON.stringify({ root, path, dest })
    }),
  remove: (root: string, path: string) =>
    apiFetch<{ ok: boolean }>(
      `/v1/nas/files?root=${encodeURIComponent(root)}&path=${encodeURIComponent(path)}`,
      { method: "DELETE" }
    ),
  upload: async (root: string, path: string, file: File) => {
    const res = await fetch(
      `/v1/nas/files/upload?root=${encodeURIComponent(root)}&path=${encodeURIComponent(path)}`,
      {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/octet-stream" },
        body: file
      }
    );
    if (!res.ok) {
      const text = await res.text();
      throw new Error(text || `Upload failed (${res.status})`);
    }
    return (await res.json()) as { ok: boolean; bytes: number };
  },
  downloadUrl: (root: string, path: string, inline = false) =>
    `/v1/nas/files/download?root=${encodeURIComponent(root)}&path=${encodeURIComponent(path)}${inline ? "&inline=true" : ""}`,
  signLink: (root: string, path: string, ttlSeconds: number) =>
    apiFetch<{ ok: boolean; token: string; url_path: string; expires_ms: number }>(
      "/v1/nas/files/sign-link",
      {
        method: "POST",
        body: JSON.stringify({ root, path, ttl_seconds: ttlSeconds })
      }
    )
};
