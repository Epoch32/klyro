import type {
  AutheliaAccessRule,
  AutheliaSnapshot,
  CloudMountsResponse,
  CloudMountStatus,
  CreatedOidcClientResult,
  CreatedWireGuardPeerBundle,
  HostPciSnapshot,
  LldapGroupView,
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
    getAuthelia: () => apiFetch<AutheliaSnapshot>("/v1/authelia"),
    enableLldap: (adminPassword: string, domain = "") =>
      apiFetch<{ ok: boolean; base_dn: string; message: string }>("/v1/authelia/lldap/enable", {
        method: "POST",
        body: JSON.stringify({ admin_password: adminPassword, domain })
      }),
    createLldapUser: (payload: {
      username: string;
      display_name: string;
      email: string;
      password: string;
      groups: string[];
    }) =>
      apiFetch<{ ok: boolean; username: string }>("/v1/authelia/users", {
        method: "POST",
        body: JSON.stringify(payload)
      }),
    updateLldapUser: (
      username: string,
      payload: {
        display_name?: string;
        email?: string;
        groups?: string[];
        new_password?: string;
      }
    ) =>
      apiFetch<{ ok: boolean; username: string }>(
        `/v1/authelia/users/${encodeURIComponent(username)}`,
        {
          method: "PUT",
          body: JSON.stringify(payload)
        }
      ),
    deleteLldapUser: (username: string) =>
      apiFetch<{ deleted: boolean; username: string }>(
        `/v1/authelia/users/${encodeURIComponent(username)}`,
        { method: "DELETE" }
      ),
    createLldapGroup: (name: string) =>
      apiFetch<LldapGroupView>("/v1/authelia/groups", {
        method: "POST",
        body: JSON.stringify({ name })
      }),
    deleteLldapGroup: (id: number) =>
      apiFetch<{ deleted: boolean; id: number }>(`/v1/authelia/groups/${id}`, {
        method: "DELETE"
      }),
    updateAutheliaConfig: (payload: {
      default_policy: string;
      totp_issuer: string;
      webauthn_display_name: string;
      regulation: { max_retries: number; find_time: string; ban_time: string };
      notifier: {
        mode: string;
        address: string;
        username: string;
        password: string;
        sender: string;
      };
      access_rules: AutheliaAccessRule[];
    }) =>
      apiFetch<{ ok: boolean }>("/v1/authelia/config", {
        method: "PUT",
        body: JSON.stringify(payload)
      }),
    createOidcClient: (payload: {
      client_id: string;
      client_name: string;
      redirect_uris: string[];
      public: boolean;
      authorization_policy: string;
      require_pkce: boolean;
    }) =>
      apiFetch<CreatedOidcClientResult>("/v1/authelia/oidc/clients", {
        method: "POST",
        body: JSON.stringify(payload)
      }),
    deleteOidcClient: (clientId: string) =>
      apiFetch<{ deleted: boolean; client_id: string }>(
        `/v1/authelia/oidc/clients/${encodeURIComponent(clientId)}`,
        { method: "DELETE" }
      ),
    clearAutheliaNotification: () =>
      apiFetch<{ cleared: boolean }>("/v1/authelia/notification/clear", { method: "POST" }),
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
