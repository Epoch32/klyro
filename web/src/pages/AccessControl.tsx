import { computed, effect, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { RefreshCw, ShieldCheck } from "lucide-react";
import {
  rbacApi,
  type AccessRequest,
  type DelegationGrant,
  type PermissionDef,
  type ProjectRecord,
  type RbacAuditEntry,
  type RoleBinding,
  type RoleDefinition
} from "../api/rbac";
import { rbacRev } from "../store";
import { createUrlTab } from "../utils/urlTab";
import { RbacBindingsTab } from "./rbac/RbacBindingsTab";
import { RbacDelegationsTab } from "./rbac/RbacDelegationsTab";
import { RbacProjectsTab } from "./rbac/RbacProjectsTab";
import { RbacRolesTab } from "./rbac/RbacRolesTab";
import { RbacSimulatorTab } from "./rbac/RbacSimulatorTab";

export function AccessControlPage() {
  const { tab, setTab } = createUrlTab("projects", [
    "projects",
    "roles",
    "bindings",
    "delegations",
    "simulator"
  ]);

  const permissions = signal<PermissionDef[]>([]);
  const projects = signal<ProjectRecord[]>([]);
  const roles = signal<RoleDefinition[]>([]);
  const bindings = signal<RoleBinding[]>([]);
  const delegations = signal<DelegationGrant[]>([]);
  const requests = signal<AccessRequest[]>([]);
  const auditEntries = signal<RbacAuditEntry[]>([]);
  const loading = signal(true);
  const canReadOverview = signal(true);

  async function refresh() {
    loading.set(true);
    try {
      const ov = await rbacApi.overview();
      permissions.set(ov.permissions);
      projects.set(ov.projects);
      roles.set(ov.roles);
      bindings.set(ov.bindings);
      delegations.set(ov.delegations);
      requests.set(ov.requests);
      canReadOverview.set(true);
      try {
        const aud = await rbacApi.audit(80);
        auditEntries.set(aud.entries);
      } catch {
        auditEntries.set([]);
      }
    } catch {
      canReadOverview.set(false);
      try {
        const [me, reqs] = await Promise.all([rbacApi.me(), rbacApi.listRequests()]);
        projects.set(me.projects);
        delegations.set(me.active_delegations);
        requests.set(reqs.requests);
      } catch (err: any) {
        toast.error(err?.message || "Failed to load RBAC state");
      }
    } finally {
      loading.set(false);
    }
  }

  const customRolesCount = computed(() => roles().filter((r) => !r.builtin).length);
  const activeBindingsCount = computed(() => bindings().filter((b) => b.enabled).length);
  const activeDelegationsCount = computed(
    () => delegations().filter((d) => !d.revoked && d.expires_at_ms > Date.now()).length
  );
  const pendingRequestsCount = computed(
    () => requests().filter((r) => r.status === "pending").length
  );

  void refresh();
  let lastRev = rbacRev();
  effect(() => {
    const cur = rbacRev();
    if (cur !== lastRev) {
      lastRev = cur;
      void refresh();
    }
  });

  return (
    <>
      <header class="page-top" style="flex-wrap: wrap; gap: 10px">
        <div class="row" style="gap: 10px">
          <ShieldCheck size={22} color="#8b7cf6" />
          <h1 class="page-title">Access &amp; RBAC</h1>
        </div>
        <div class="row" style="gap: 8px; flex-wrap: wrap">
          <span class="badge mono">{() => projects().length} projects</span>
          <span class="badge mono">{customRolesCount} custom roles</span>
          <span class="badge mono">{activeBindingsCount} bindings</span>
          <span class="badge badge-accent mono">{activeDelegationsCount} delegations</span>
          <Show when={() => pendingRequestsCount() > 0}>
            {() => <span class="badge badge-peach mono">{pendingRequestsCount} pending JIT</span>}
          </Show>
          <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
            <RefreshCw size={12} /> Refresh
          </button>
        </div>
      </header>

      <div class="v-tabs-list" role="tablist">
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "projects" ? "active" : "inactive")}
          onClick={() => setTab("projects")}
        >
          Projects &amp; Quotas
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "roles" ? "active" : "inactive")}
          onClick={() => setTab("roles")}
        >
          Roles &amp; Permissions
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "bindings" ? "active" : "inactive")}
          onClick={() => setTab("bindings")}
        >
          Bindings &amp; Time Gates
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "delegations" ? "active" : "inactive")}
          onClick={() => setTab("delegations")}
        >
          Delegated Access &amp; JIT
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "simulator" ? "active" : "inactive")}
          onClick={() => setTab("simulator")}
        >
          Simulator &amp; Audit
        </button>
      </div>

      <Show when={() => tab() === "projects"}>
        {() => <RbacProjectsTab projects={projects} onChanged={refresh} />}
      </Show>
      <Show when={() => tab() === "roles"}>
        {() => <RbacRolesTab roles={roles} permissions={permissions} onChanged={refresh} />}
      </Show>
      <Show when={() => tab() === "bindings"}>
        {() => (
          <RbacBindingsTab
            bindings={bindings}
            roles={roles}
            projects={projects}
            onChanged={refresh}
          />
        )}
      </Show>
      <Show when={() => tab() === "delegations"}>
        {() => (
          <RbacDelegationsTab
            delegations={delegations}
            requests={requests}
            projects={projects}
            permissions={permissions}
            canManage={canReadOverview}
            onChanged={refresh}
          />
        )}
      </Show>
      <Show when={() => tab() === "simulator"}>
        {() => (
          <RbacSimulatorTab
            projects={projects}
            permissions={permissions}
            auditEntries={auditEntries}
          />
        )}
      </Show>
    </>
  );
}
