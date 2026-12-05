import type {
  CloudMountsResponse,
  CloudMountStatus,
  LocalSnapshotRecord,
  WorkloadMount
} from "./apiExtraTypes";

type FetchFn = <T>(path: string, init?: RequestInit) => Promise<T>;

export function createExtraApi(apiFetch: FetchFn) {
  return {
    listCloudMounts: () => apiFetch<CloudMountsResponse>("/v1/cloud-mounts"),
    createCloudMount: (payload: {
      route_id: string;
      mount_path?: string;
      cache_max_size?: string;
      read_only?: boolean;
      auto_mount?: boolean;
      mount_now?: boolean;
    }) =>
      apiFetch<CloudMountStatus>("/v1/cloud-mounts", {
        method: "POST",
        body: JSON.stringify(payload)
      }),
    mountCloudRoute: (routeId: string) =>
      apiFetch<CloudMountStatus>(`/v1/cloud-mounts/${encodeURIComponent(routeId)}/mount`, {
        method: "POST"
      }),
    unmountCloudRoute: (routeId: string) =>
      apiFetch<{ unmounted: boolean; route_id: string }>(
        `/v1/cloud-mounts/${encodeURIComponent(routeId)}/unmount`,
        { method: "POST" }
      ),
    deleteCloudMount: (routeId: string) =>
      apiFetch<{ deleted: boolean; route_id: string }>(
        `/v1/cloud-mounts/${encodeURIComponent(routeId)}`,
        { method: "DELETE" }
      ),
    updateWorkload: (
      id: string,
      payload: {
        vcpus?: number;
        memory?: string;
        start_on_boot?: boolean;
        dns_name?: string;
        restart?: string;
        env?: Record<string, string>;
        mounts?: WorkloadMount[];
        disk_grow_gib?: number | null;
        restart_now?: boolean;
      }
    ) =>
      apiFetch<{ ok: boolean; message: string }>(`/v1/workloads/${encodeURIComponent(id)}`, {
        method: "PUT",
        body: JSON.stringify(payload)
      }),
    listWorkloadSnapshots: (id: string) =>
      apiFetch<{ workload_id: string; snapshots: LocalSnapshotRecord[] }>(
        `/v1/workloads/${encodeURIComponent(id)}/snapshots`
      ),
    createWorkloadSnapshot: (id: string, note = "") =>
      apiFetch<LocalSnapshotRecord>(`/v1/workloads/${encodeURIComponent(id)}/snapshots`, {
        method: "POST",
        body: JSON.stringify({ note })
      }),
    rollbackWorkloadSnapshot: (id: string, snapId: string, restart = true) =>
      apiFetch<{ ok: boolean }>(
        `/v1/workloads/${encodeURIComponent(id)}/snapshots/${encodeURIComponent(snapId)}/rollback`,
        {
          method: "POST",
          body: JSON.stringify({ restart })
        }
      ),
    deleteWorkloadSnapshot: (id: string, snapId: string) =>
      apiFetch<{ deleted: boolean }>(
        `/v1/workloads/${encodeURIComponent(id)}/snapshots/${encodeURIComponent(snapId)}`,
        { method: "DELETE" }
      )
  };
}
