import { apiFetch as req } from "../api";

export interface WasmFunctionSpec {
  id: string;
  name: string;
  description: string;
  source_wat: string;
  public_edge: boolean;
  enabled: boolean;
  env: Record<string, string>;
  vault_bindings: Record<string, string>;
  kv: Record<string, string>;
  invocations: number;
  avg_duration_us: number;
  last_status: number | null;
  last_error: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface WasmTemplateInfo {
  id: string;
  name: string;
  description: string;
  wat: string;
}

export interface WasmInvokeResponse {
  status: number;
  content_type: string;
  body: string;
  duration_us: number;
  fuel_consumed: number;
}

export const wasmFunctionsApi = {
  list: () =>
    req<{ functions: WasmFunctionSpec[]; templates: WasmTemplateInfo[] }>("/v1/functions"),
  upsert: (payload: {
    id: string;
    name: string;
    description: string;
    source_wat: string;
    public_edge: boolean;
    enabled: boolean;
    env: Record<string, string>;
    vault_bindings: Record<string, string>;
  }) =>
    req<WasmFunctionSpec>("/v1/functions", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  remove: (id: string) =>
    req<{ deleted: boolean }>(`/v1/functions/${encodeURIComponent(id)}`, { method: "DELETE" }),
  invoke: (id: string, payload: { method: string; path: string; body: string }) =>
    req<WasmInvokeResponse>(`/v1/functions/${encodeURIComponent(id)}/invoke`, {
      method: "POST",
      body: JSON.stringify(payload)
    })
};
