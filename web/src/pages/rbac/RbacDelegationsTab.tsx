import { For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Check, KeyRound, X } from "lucide-react";
import {
  formatPrincipal,
  formatScope,
  rbacApi,
  type AccessRequest,
  type DelegationGrant,
  type PermissionDef,
  type ProjectRecord,
  type Scope
} from "../../api/rbac";
import { bindSelectValue } from "../../utils/selectSync";

interface Props {
  delegations: WritableSignal<DelegationGrant[]>;
  requests: WritableSignal<AccessRequest[]>;
  projects: WritableSignal<ProjectRecord[]>;
  permissions: WritableSignal<PermissionDef[]>;
  canManage: WritableSignal<boolean>;
  onChanged: () => Promise<void>;
}

function fmtRemaining(expMs: number): string {
  const diffMin = Math.round((expMs - Date.now()) / 60_000);
  if (diffMin <= 0) return "expired";
  if (diffMin >= 1440) return `${Math.round(diffMin / 1440)}d left`;
  if (diffMin >= 60) return `${Math.round(diffMin / 60)}h left`;
  return `${diffMin}m left`;
}

export function RbacDelegationsTab(props: Props) {
  const granteeKind = signal<"user" | "group" | "token">("user");
  const granteeId = signal("");
  const permsText = signal("databases:credentials.read");
  const scopeProject = signal("default");
  const ttlMinutes = signal("60");
  const maxUses = signal("1");
  const reason = signal("");
  const busy = signal(false);

  // JIT Access Request state
  const reqPerms = signal("databases:credentials.read");
  const reqProject = signal("default");
  const reqTtl = signal("30");
  const reqReason = signal("");

  async function delegate(e: Event) {
    e.preventDefault();
    const gid = granteeId().trim();
    const perms = permsText()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (!gid || perms.length === 0) return;
    const scope: Scope = { kind: "project", project_id: scopeProject() };
    const mu = maxUses().trim() ? Number(maxUses().trim()) : null;
    busy.set(true);
    try {
      await rbacApi.createDelegation({
        grantee: { kind: granteeKind(), id: gid },
        permissions: perms,
        scope,
        ttl_minutes: Number(ttlMinutes()) || 60,
        max_uses: mu && mu > 0 ? mu : null,
        reason: reason().trim()
      });
      toast.success(`Delegated access to ${granteeKind()}:${gid}`);
      granteeId.set("");
      reason.set("");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Delegation failed");
    } finally {
      busy.set(false);
    }
  }

  async function revoke(id: string) {
    busy.set(true);
    try {
      const res = await rbacApi.revokeDelegation(id);
      toast.success(`Revoked ${res.revoked} grant(s) (including descendants)`);
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to revoke delegation");
    } finally {
      busy.set(false);
    }
  }

  async function submitRequest(e: Event) {
    e.preventDefault();
    const perms = reqPerms()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (perms.length === 0) return;
    busy.set(true);
    try {
      await rbacApi.createRequest({
        permissions: perms,
        scope: { kind: "project", project_id: reqProject() },
        ttl_minutes: Number(reqTtl()) || 30,
        reason: reqReason().trim()
      });
      toast.success("Submitted JIT access request");
      reqReason.set("");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to submit request");
    } finally {
      busy.set(false);
    }
  }

  async function approve(id: string) {
    busy.set(true);
    try {
      await rbacApi.approveRequest(id, "Approved via console");
      toast.success("Approved — time-gated grant issued");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Approval failed");
    } finally {
      busy.set(false);
    }
  }

  async function deny(id: string) {
    busy.set(true);
    try {
      await rbacApi.denyRequest(id, "Denied via console");
      toast.success("Denied JIT request");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to deny request");
    } finally {
      busy.set(false);
    }
  }

  return (
    <div style="display: grid; gap: 14px">
      <section class="panel" style="gap: 10px">
        <div class="row" style="gap: 8px">
          <KeyRound size={15} color="#8b7cf6" />
          <div class="panel-title">Delegated Access Grants</div>
        </div>
        <Show
          when={() => props.delegations().length > 0}
          fallback={<div class="panel-sub">No delegated access grants issued yet.</div>}
        >
          {() => (
            <div style="display: grid; gap: 8px">
              <For<DelegationGrant> each={props.delegations} by={(d) => d.id}>
                {(d) => {
                  const expired = () => d.expires_at_ms <= Date.now();
                  return (
                    <div
                      class="row"
                      style="justify-content: space-between; align-items: center; gap: 10px; padding: 10px 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface-raised); flex-wrap: wrap"
                    >
                      <div style="display: grid; gap: 4px">
                        <div class="row" style="gap: 8px; flex-wrap: wrap">
                          <span class="mono">{d.grantor}</span>
                          <span>→</span>
                          <span class="badge mono">{formatPrincipal(d.grantee)}</span>
                          <span class="badge mono">{formatScope(d.scope)}</span>
                          <span
                            class={
                              d.revoked
                                ? "badge badge-rose"
                                : expired()
                                  ? "badge"
                                  : "badge badge-sage"
                            }
                          >
                            {d.revoked ? "revoked" : fmtRemaining(d.expires_at_ms)}
                          </span>
                          <span class="panel-sub mono" style="font-size: 11px">
                            depth {d.depth}/{d.max_depth} · uses{" "}
                            {d.max_uses ? `${d.uses_count}/${d.max_uses}` : d.uses_count}
                          </span>
                        </div>
                        <div class="row" style="gap: 5px; flex-wrap: wrap">
                          <For<string> each={() => d.permissions} by={(x) => x}>
                            {(x) => <span class="badge badge-accent mono">{x}</span>}
                          </For>
                        </div>
                        <Show when={() => Boolean(d.reason)}>
                          {() => <div class="panel-sub" style="font-size: 11.5px">{d.reason}</div>}
                        </Show>
                      </div>
                      <Show when={() => !d.revoked}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-sm"
                            style="border-color: var(--rose); color: var(--rose)"
                            disabled={busy}
                            onClick={() => void revoke(d.id)}
                          >
                            Revoke
                          </button>
                        )}
                      </Show>
                    </div>
                  );
                }}
              </For>
            </div>
          )}
        </Show>
      </section>

      <div class="form-grid">
        <Show when={props.canManage}>
          {() => (
            <form class="panel" style="gap: 10px" onSubmit={(e) => void delegate(e)}>
              <div class="panel-title">Delegate Attenuated Access</div>
              <div class="panel-sub">
                You can only delegate permissions you already hold — revocation cascades to sub-grants.
              </div>
              <div class="form-grid">
                <label class="field">
                  <span>Grantee Type</span>
                  <select
                    class="input"
                    value={granteeKind}
                    onChange={(e) => granteeKind.set((e.target as HTMLSelectElement).value as any)}
                  >
                    <option value="user">User</option>
                    <option value="group">Group</option>
                    <option value="token">Token ID</option>
                  </select>
                </label>
                <label class="field">
                  <span>Grantee ID</span>
                  <input
                    class="input mono"
                    placeholder="alice"
                    required
                    value={granteeId}
                    onInput={(e) => granteeId.set((e.target as HTMLInputElement).value)}
                  />
                </label>
                <label class="field">
                  <span>Project Scope</span>
                  <select
                    class="input mono"
                    ref={bindSelectValue(scopeProject, props.projects)}
                    onChange={(e) => scopeProject.set((e.target as HTMLSelectElement).value)}
                  >
                    <For<ProjectRecord> each={props.projects} by={(p) => p.id}>
                      {(p) => <option value={p.id}>{p.id}</option>}
                    </For>
                  </select>
                </label>
                <label class="field">
                  <span>TTL</span>
                  <select
                    class="input"
                    value={ttlMinutes}
                    onChange={(e) => ttlMinutes.set((e.target as HTMLSelectElement).value)}
                  >
                    <option value="15">15 minutes</option>
                    <option value="60">1 hour</option>
                    <option value="240">4 hours</option>
                    <option value="1440">24 hours</option>
                    <option value="10080">7 days</option>
                  </select>
                </label>
                <label class="field">
                  <span>Max Uses (blank = unlimited)</span>
                  <input
                    class="input mono"
                    type="number"
                    min="1"
                    value={maxUses}
                    onInput={(e) => maxUses.set((e.target as HTMLInputElement).value)}
                  />
                </label>
                <label class="field">
                  <span>Reason / Incident</span>
                  <input
                    class="input"
                    placeholder="INC-412 hotfix"
                    value={reason}
                    onInput={(e) => reason.set((e.target as HTMLInputElement).value)}
                  />
                </label>
              </div>
              <label class="field">
                <span>Permissions (comma-separated)</span>
                <input
                  class="input mono"
                  value={permsText}
                  onInput={(e) => permsText.set((e.target as HTMLInputElement).value)}
                />
              </label>
              <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
                Issue Delegated Grant
              </button>
            </form>
          )}
        </Show>

        <form class="panel" style="gap: 10px" onSubmit={(e) => void submitRequest(e)}>
          <div class="panel-title">Request JIT Elevation</div>
          <div class="panel-sub">
            Request temporary break-glass permissions for approval by an admin or delegator.
          </div>
          <label class="field">
            <span>Permissions Needed</span>
            <input
              class="input mono"
              value={reqPerms}
              onInput={(e) => reqPerms.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <div class="form-grid">
            <label class="field">
              <span>Project</span>
              <select
                class="input mono"
                ref={bindSelectValue(reqProject, props.projects)}
                onChange={(e) => reqProject.set((e.target as HTMLSelectElement).value)}
              >
                <For<ProjectRecord> each={props.projects} by={(p) => p.id}>
                  {(p) => <option value={p.id}>{p.id}</option>}
                </For>
              </select>
            </label>
            <label class="field">
              <span>Duration (minutes)</span>
              <input
                class="input mono"
                type="number"
                min="1"
                max="10080"
                value={reqTtl}
                onInput={(e) => reqTtl.set((e.target as HTMLInputElement).value)}
              />
            </label>
          </div>
          <label class="field">
            <span>Justification</span>
            <input
              class="input"
              placeholder="Investigating slow query"
              value={reqReason}
              onInput={(e) => reqReason.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
            Submit JIT Request
          </button>
        </form>
      </div>

      <section class="panel" style="gap: 10px">
        <div class="panel-title">JIT Access Queue</div>
        <Show
          when={() => props.requests().length > 0}
          fallback={<div class="panel-sub">No JIT access requests.</div>}
        >
          {() => (
            <div style="display: grid; gap: 8px">
              <For<AccessRequest> each={props.requests} by={(r) => r.id}>
                {(r) => (
                  <div
                    class="row"
                    style="justify-content: space-between; align-items: center; gap: 10px; padding: 10px 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface-raised); flex-wrap: wrap"
                  >
                    <div style="display: grid; gap: 4px">
                      <div class="row" style="gap: 8px; flex-wrap: wrap">
                        <span class="mono">{r.requester}</span>
                        <span class="badge mono">{formatScope(r.scope)}</span>
                        <span class="badge mono">{r.ttl_minutes}m</span>
                        <span
                          class={
                            r.status === "approved"
                              ? "badge badge-sage"
                              : r.status === "denied"
                                ? "badge badge-rose"
                                : "badge badge-peach"
                          }
                        >
                          {r.status}
                        </span>
                      </div>
                      <div class="row" style="gap: 5px; flex-wrap: wrap">
                        <For<string> each={() => r.permissions} by={(x) => x}>
                          {(x) => <span class="badge badge-accent mono">{x}</span>}
                        </For>
                      </div>
                      <div class="panel-sub" style="font-size: 11.5px">{r.reason}</div>
                    </div>
                    <Show when={() => r.status === "pending" && props.canManage()}>
                      {() => (
                        <div class="row" style="gap: 6px">
                          <button type="button" class="btn btn-primary btn-sm" disabled={busy} onClick={() => void approve(r.id)}>
                            <Check size={12} /> Approve
                          </button>
                          <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void deny(r.id)}>
                            <X size={12} /> Deny
                          </button>
                        </div>
                      )}
                    </Show>
                  </div>
                )}
              </For>
            </div>
          )}
        </Show>
      </section>
    </div>
  );
}
