import type {
  CloudMountsResponse,
  CloudMountStatus,
  CreatedWireGuardPeerBundle,
  HostPciSnapshot,
  LocalSnapshotRecord,
  RegistrySearchResponse,
  WireGuardSnapshot,
  WorkloadDiskInfo,
  WorkloadMount
} from "./apiExtraTypes";
import type { CaddyRoutesStatus } from "./apiTypes";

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
        vmm?: string;
        image?: string;
        network?: string;
        extra_networks?: string[];
        start_on_boot?: boolean;
        dns_name?: string;
        restart?: string;
        env?: Record<string, string>;
        mounts?: WorkloadMount[];
        disks?: WorkloadDiskInfo[];
        pci_passthrough?: string[];
        target_node?: number | null;
        disk_grow_gib?: number | null;
        boot_order?: string;
        cdrom_iso?: string;
        mac_address?: string;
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
      ),
    getWireGuard: () => apiFetch<WireGuardSnapshot>("/v1/vpn/wireguard"),
    updateWireGuardConfig: (payload: {
      enabled: boolean;
      endpoint: string;
      listen_port: number;
      dns_server: string;
    }) =>
      apiFetch<WireGuardSnapshot>("/v1/vpn/wireguard/config", {
        method: "PUT",
        body: JSON.stringify(payload)
      }),
    createWireGuardPeer: (payload: { name: string; tunnel_mode: "split" | "full" }) =>
      apiFetch<CreatedWireGuardPeerBundle>("/v1/vpn/wireguard/peers", {
        method: "POST",
        body: JSON.stringify(payload)
      }),
    toggleWireGuardPeer: (id: string) =>
      apiFetch<{ id: string; enabled: boolean }>(
        `/v1/vpn/wireguard/peers/${encodeURIComponent(id)}/toggle`,
        { method: "POST" }
      ),
    deleteWireGuardPeer: (id: string) =>
      apiFetch<{ deleted: boolean; id: string }>(
        `/v1/vpn/wireguard/peers/${encodeURIComponent(id)}`,
        { method: "DELETE" }
      ),
    searchImageRegistry: (kind: "vm" | "lxc" | "oci", q = "") =>
      apiFetch<RegistrySearchResponse>(
        `/v1/images/registry?kind=${encodeURIComponent(kind)}&q=${encodeURIComponent(q)}`
      ),
    getOciTags: (repo: string) =>
      apiFetch<{ repo: string; tags: string[] }>(
        `/v1/images/oci-tags?repo=${encodeURIComponent(repo)}`
      ),
    updateRoutesTls: (payload: {
      enabled: boolean;
      wildcard_domain?: string | null;
      api_token?: string | null;
    }) =>
      apiFetch<{ ok: boolean; message: string; status: CaddyRoutesStatus }>("/v1/routes/tls", {
        method: "PUT",
        body: JSON.stringify(payload)
      }),
    listHostPci: () => apiFetch<HostPciSnapshot>("/v1/host/pci"),
    setHostPciVfio: (addr: string, bind: boolean) =>
      apiFetch<{ ok: boolean; message: string; pci: HostPciSnapshot }>(
        `/v1/host/pci/${encodeURIComponent(addr)}/vfio`,
        {
          method: "POST",
          body: JSON.stringify({ bind })
        }
      )
  };
}
