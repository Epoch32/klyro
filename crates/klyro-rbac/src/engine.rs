use crate::catalog::{builtin_permissions, builtin_roles, default_project};
use crate::matcher::{
    cidr_matches, evaluate_time_gate, glob_matches, permission_matches, scope_matches,
};
use crate::types::{
    AccessCheckRequest, Decision, DelegationGrant, LegacyRole, RbacAuditEntry, RbacPolicyState,
    ResourceKind, RoleDefinition, Scope, Subject, TraceEntry,
};
use klyro_host_ops::now_unix_ms;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use thiserror::Error;

pub(crate) const MAX_AUDIT_ENTRIES: usize = 500;
pub(crate) const MAX_DELEGATION_TTL_MS: u64 = 30 * 24 * 3_600_000;

#[derive(Debug, Error)]
pub enum RbacError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid policy: {0}")]
    Invalid(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("storage error: {0}")]
    Storage(String),
}

#[derive(Clone)]
pub struct RbacManager {
    pub(crate) policy_path: Option<PathBuf>,
    pub(crate) audit_path: Option<PathBuf>,
    pub(crate) state: Arc<RwLock<RbacPolicyState>>,
    pub(crate) audit: Arc<RwLock<Vec<RbacAuditEntry>>>,
}

impl RbacManager {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("rbac");
        let policy_path = dir.join("policy.json");
        let audit_path = dir.join("audit.json");
        let mut state: RbacPolicyState = klyro_core::util::load_json_or_default(&policy_path);
        ensure_defaults(&mut state);
        let audit: Vec<RbacAuditEntry> = klyro_core::util::load_json_or_default(&audit_path);
        Self {
            policy_path: Some(policy_path),
            audit_path: Some(audit_path),
            state: Arc::new(RwLock::new(state)),
            audit: Arc::new(RwLock::new(audit)),
        }
    }

    pub fn in_memory() -> Self {
        let mut state = RbacPolicyState::default();
        ensure_defaults(&mut state);
        Self {
            policy_path: None,
            audit_path: None,
            state: Arc::new(RwLock::new(state)),
            audit: Arc::new(RwLock::new(Vec::new())),
        }
    }

    pub(crate) fn save_policy(&self, state: &RbacPolicyState) -> Result<(), RbacError> {
        if let Some(p) = &self.policy_path {
            klyro_core::util::save_json_atomic(p, state, None).map_err(RbacError::Storage)?;
        }
        Ok(())
    }

    pub(crate) fn save_audit(&self, audit: &[RbacAuditEntry]) {
        if let Some(p) = &self.audit_path {
            let _ = klyro_core::util::save_json_atomic(p, &audit, None);
        }
    }

    pub fn snapshot(&self) -> RbacPolicyState {
        self.state.read().expect("rbac lock").clone()
    }

    pub fn resolve_project_for(&self, kind: ResourceKind, resource_id: Option<&str>) -> String {
        let state = self.state.read().expect("rbac lock");
        resolve_project_in(&state, kind, resource_id)
    }

    pub fn list_audit(&self, limit: usize) -> Vec<RbacAuditEntry> {
        let audit = self.audit.read().expect("rbac audit lock");
        audit.iter().take(limit.clamp(1, MAX_AUDIT_ENTRIES)).cloned().collect()
    }

    pub fn record_audit(
        &self,
        actor: &str,
        action: &str,
        target: &str,
        decision: &str,
        reason: &str,
        source_ip: Option<&str>,
    ) {
        let ts = now_unix_ms();
        let entry = RbacAuditEntry {
            id: format!("aud-{ts}"),
            timestamp_ms: ts,
            actor: actor.to_string(),
            action: action.to_string(),
            target: target.to_string(),
            decision: decision.to_string(),
            reason: reason.to_string(),
            source_ip: source_ip.map(ToString::to_string),
        };
        let mut audit = self.audit.write().expect("rbac audit lock");
        audit.insert(0, entry);
        audit.truncate(MAX_AUDIT_ENTRIES);
        self.save_audit(&audit);
    }

    pub fn evaluate(&self, req: &AccessCheckRequest) -> Decision {
        let now = req.now_ms.unwrap_or_else(now_unix_ms);
        let mut consumed_grant_id: Option<String> = None;
        let decision = {
            let state = self.state.read().expect("rbac lock");
            evaluate_in(&state, req, now, &mut consumed_grant_id)
        };
        if let Some(gid) = consumed_grant_id {
            let mut state = self.state.write().expect("rbac lock");
            if let Some(g) = state.delegations.iter_mut().find(|d| d.id == gid) {
                g.uses_count = g.uses_count.saturating_add(1);
                let _ = self.save_policy(&state);
            }
        }
        decision
    }

    pub fn effective_permissions(
        &self,
        subject: &Subject,
        project_id: Option<&str>,
        now_ms: u64,
    ) -> Vec<String> {
        let state = self.state.read().expect("rbac lock");
        let mut out = Vec::new();
        for perm in builtin_permissions() {
            let check = AccessCheckRequest {
                subject: subject.clone(),
                permission: perm.id.clone(),
                resource_kind: ResourceKind::Any,
                resource_id: None,
                project_id: project_id.map(ToString::to_string),
                now_ms: Some(now_ms),
                consume_use: false,
            };
            let mut unused = None;
            if evaluate_in(&state, &check, now_ms, &mut unused).allowed {
                out.push(perm.id);
            }
        }
        out
    }

    /// True if grantor holds `permission` via a direct role/binding (not only a delegation).
    pub(crate) fn find_matching_delegation_for_subgrant(
        state: &RbacPolicyState,
        grantor: &Subject,
        scope: &Scope,
        permissions: &[String],
        now_ms: u64,
    ) -> Option<DelegationGrant> {
        let direct_has_all = permissions.iter().all(|perm| {
            subject_has_direct_permission(state, grantor, perm, scope, now_ms)
        });
        if direct_has_all {
            return None;
        }
        state
            .delegations
            .iter()
            .find(|g| {
                g.grantee.matches_subject(grantor)
                    && delegation_chain_active(state, g, now_ms).is_ok()
                    && g.time_gate
                        .as_ref()
                        .is_none_or(|tg| evaluate_time_gate(tg, now_ms).is_ok())
                    && crate::matcher::scope_is_subset(scope, &g.scope)
                    && permissions
                        .iter()
                        .all(|req_p| g.permissions.iter().any(|gp| permission_matches(gp, req_p)))
            })
            .cloned()
    }
}

pub(crate) fn ensure_defaults(state: &mut RbacPolicyState) {
    for role in builtin_roles() {
        state.roles.entry(role.id.clone()).or_insert(role);
    }
    state
        .projects
        .entry("default".into())
        .or_insert_with(default_project);
}

pub(crate) fn resolve_project_in(
    state: &RbacPolicyState,
    kind: ResourceKind,
    resource_id: Option<&str>,
) -> String {
    let Some(rid) = resource_id else {
        return "default".into();
    };
    if kind == ResourceKind::Project {
        return rid.to_string();
    }
    for proj in state.projects.values() {
        let list = match kind {
            ResourceKind::Workload => &proj.resources.workloads,
            ResourceKind::Database => &proj.resources.databases,
            ResourceKind::Route => &proj.resources.routes,
            ResourceKind::Secret => &proj.resources.secret_prefixes,
            _ => continue,
        };
        if list.iter().any(|pat| glob_matches(pat, rid)) {
            return proj.id.clone();
        }
    }
    "default".into()
}

pub(crate) fn delegation_chain_active(
    state: &RbacPolicyState,
    grant: &DelegationGrant,
    now_ms: u64,
) -> Result<(), String> {
    let mut visited = BTreeSet::new();
    let mut cur = Some(grant);
    while let Some(g) = cur {
        if !visited.insert(g.id.as_str()) {
            return Err("delegation chain cycle detected".into());
        }
        if g.revoked {
            return Err(format!("delegation '{}' has been revoked", g.id));
        }
        if now_ms >= g.expires_at_ms {
            return Err(format!("delegation '{}' has expired", g.id));
        }
        if let Some(max) = g.max_uses
            && g.uses_count >= max
        {
            return Err(format!(
                "delegation '{}' exhausted max uses ({max})",
                g.id
            ));
        }
        cur = g
            .parent_delegation_id
            .as_deref()
            .and_then(|pid| state.delegations.iter().find(|d| d.id == pid));
    }
    Ok(())
}

fn subject_has_direct_permission(
    state: &RbacPolicyState,
    subject: &Subject,
    permission: &str,
    scope: &Scope,
    now_ms: u64,
) -> bool {
    let (target_proj, target_kind, target_id) = match scope {
        Scope::Global => (None, ResourceKind::Any, None),
        Scope::Project { project_id } => (Some(project_id.as_str()), ResourceKind::Any, None),
        Scope::Resource {
            resource_kind,
            resource_id,
        } => (None, *resource_kind, Some(resource_id.as_str())),
    };
    let legacy_role_def = state.roles.get(subject.legacy_role.as_str());
    let legacy_allow = legacy_role_def
        .is_some_and(|r| r.allow.iter().any(|p| permission_matches(p, permission)));
    let binding_allow = state.bindings.iter().any(|b| {
        b.enabled
            && b.principal.matches_subject(subject)
            && scope_matches(&b.scope, target_proj, target_kind, target_id)
            && cidr_matches(&b.allowed_cidrs, subject.source_ip.as_deref())
            && b.time_gate
                .as_ref()
                .is_none_or(|tg| evaluate_time_gate(tg, now_ms).is_ok())
            && state
                .roles
                .get(&b.role_id)
                .is_some_and(|r| r.allow.iter().any(|p| permission_matches(p, permission)))
    });
    legacy_allow || binding_allow
}

fn evaluate_role_allow_deny(
    role: &RoleDefinition,
    permission: &str,
) -> (bool, bool) {
    let denied = role.deny.iter().any(|p| permission_matches(p, permission));
    let allowed = role.allow.iter().any(|p| permission_matches(p, permission));
    (allowed, denied)
}

fn evaluate_in(
    state: &RbacPolicyState,
    req: &AccessCheckRequest,
    now_ms: u64,
    consumed_grant_id: &mut Option<String>,
) -> Decision {
    let mut trace = Vec::new();
    let mut matched_bindings = Vec::new();
    let mut matched_delegations = Vec::new();
    let mut denied_by: Option<String> = None;
    let mut time_gate_reason: Option<String> = None;

    let project_id = req
        .project_id
        .clone()
        .unwrap_or_else(|| resolve_project_in(state, req.resource_kind, req.resource_id.as_deref()));

    // 1. Evaluate project-level default time gate for mutating permissions on non-admins.
    let is_read_only = req.permission.ends_with(":read") || req.permission == "vault:status";
    if !is_read_only
        && req.subject.legacy_role != LegacyRole::Admin
        && let Some(proj) = state.projects.get(&project_id)
        && let Some(tg) = &proj.default_time_gate
        && let Err(reason) = evaluate_time_gate(tg, now_ms)
    {
        trace.push(TraceEntry {
            source: format!("project:{project_id}"),
            outcome: "time_gated".into(),
            detail: reason.clone(),
        });
        return Decision {
            allowed: false,
            effect: "deny".into(),
            reason,
            matched_bindings,
            matched_delegations,
            denied_by: Some(format!("project:{project_id}")),
            time_gate_blocked: true,
            trace,
        };
    }

    // 2. Evaluate explicit RoleBindings
    for b in &state.bindings {
        if !b.enabled || !b.principal.matches_subject(&req.subject) {
            continue;
        }
        if !scope_matches(&b.scope, Some(&project_id), req.resource_kind, req.resource_id.as_deref()) {
            continue;
        }
        if !cidr_matches(&b.allowed_cidrs, req.subject.source_ip.as_deref()) {
            trace.push(TraceEntry {
                source: format!("binding:{}", b.id),
                outcome: "skipped".into(),
                detail: "source IP outside allowed CIDRs".into(),
            });
            continue;
        }
        let Some(role) = state.roles.get(&b.role_id) else {
            continue;
        };
        let (allow, deny) = evaluate_role_allow_deny(role, &req.permission);
        if deny {
            if b.time_gate.as_ref().is_none_or(|tg| evaluate_time_gate(tg, now_ms).is_ok()) {
                let src = format!("binding:{} (role:{})", b.id, role.id);
                trace.push(TraceEntry {
                    source: src.clone(),
                    outcome: "deny".into(),
                    detail: format!("explicitly denied '{}' by role '{}'", req.permission, role.id),
                });
                denied_by = Some(src);
            }
            continue;
        }
        if allow {
            if let Some(tg) = &b.time_gate
                && let Err(reason) = evaluate_time_gate(tg, now_ms)
            {
                trace.push(TraceEntry {
                    source: format!("binding:{} (role:{})", b.id, role.id),
                    outcome: "time_gated".into(),
                    detail: reason.clone(),
                });
                if time_gate_reason.is_none() {
                    time_gate_reason = Some(reason);
                }
                continue;
            }
            trace.push(TraceEntry {
                source: format!("binding:{} (role:{})", b.id, role.id),
                outcome: "allow".into(),
                detail: format!("granted '{}' via role '{}'", req.permission, role.id),
            });
            matched_bindings.push(b.id.clone());
        }
    }

    // 3. Evaluate legacy coarse global role for backwards compatibility
    let legacy_id = req.subject.legacy_role.as_str();
    if let Some(role) = state.roles.get(legacy_id) {
        let (allow, deny) = evaluate_role_allow_deny(role, &req.permission);
        if deny {
            let src = format!("legacy:{legacy_id}");
            trace.push(TraceEntry {
                source: src.clone(),
                outcome: "deny".into(),
                detail: format!("denied by built-in role '{legacy_id}'"),
            });
            if denied_by.is_none() {
                denied_by = Some(src);
            }
        } else if allow {
            trace.push(TraceEntry {
                source: format!("legacy:{legacy_id}"),
                outcome: "allow".into(),
                detail: format!("granted '{}' via legacy role '{legacy_id}'", req.permission),
            });
            matched_bindings.push(format!("legacy:{legacy_id}"));
        }
    }

    // 4. Evaluate Delegated Access grants
    for g in &state.delegations {
        if !g.grantee.matches_subject(&req.subject) {
            continue;
        }
        if !scope_matches(&g.scope, Some(&project_id), req.resource_kind, req.resource_id.as_deref()) {
            continue;
        }
        if !g.permissions.iter().any(|p| permission_matches(p, &req.permission)) {
            continue;
        }
        if let Err(reason) = delegation_chain_active(state, g, now_ms) {
            trace.push(TraceEntry {
                source: format!("delegation:{}", g.id),
                outcome: "skipped".into(),
                detail: reason,
            });
            continue;
        }
        if !cidr_matches(&g.allowed_cidrs, req.subject.source_ip.as_deref()) {
            trace.push(TraceEntry {
                source: format!("delegation:{}", g.id),
                outcome: "skipped".into(),
                detail: "source IP outside allowed CIDRs".into(),
            });
            continue;
        }
        if let Some(tg) = &g.time_gate
            && let Err(reason) = evaluate_time_gate(tg, now_ms)
        {
            trace.push(TraceEntry {
                source: format!("delegation:{}", g.id),
                outcome: "time_gated".into(),
                detail: reason.clone(),
            });
            if time_gate_reason.is_none() {
                time_gate_reason = Some(reason);
            }
            continue;
        }
        trace.push(TraceEntry {
            source: format!("delegation:{}", g.id),
            outcome: "allow".into(),
            detail: format!("granted '{}' via delegation from {}", req.permission, g.grantor),
        });
        matched_delegations.push(g.id.clone());
        if req.consume_use && g.max_uses.is_some() && consumed_grant_id.is_none() {
            *consumed_grant_id = Some(g.id.clone());
        }
    }

    if let Some(denier) = denied_by {
        return Decision {
            allowed: false,
            effect: "deny".into(),
            reason: format!("explicitly denied by {denier}"),
            matched_bindings,
            matched_delegations,
            denied_by: Some(denier),
            time_gate_blocked: false,
            trace,
        };
    }
    if !matched_bindings.is_empty() || !matched_delegations.is_empty() {
        let via = matched_bindings
            .first()
            .or_else(|| matched_delegations.first())
            .cloned()
            .unwrap_or_default();
        return Decision {
            allowed: true,
            effect: "allow".into(),
            reason: format!("allowed via {via}"),
            matched_bindings,
            matched_delegations,
            denied_by: None,
            time_gate_blocked: false,
            trace,
        };
    }
    if let Some(tg_reason) = time_gate_reason {
        return Decision {
            allowed: false,
            effect: "deny".into(),
            reason: tg_reason,
            matched_bindings,
            matched_delegations,
            denied_by: None,
            time_gate_blocked: true,
            trace,
        };
    }
    Decision {
        allowed: false,
        effect: "deny".into(),
        reason: format!("no binding or delegation grants '{}' on project '{project_id}'", req.permission),
        matched_bindings,
        matched_delegations,
        denied_by: None,
        time_gate_blocked: false,
        trace,
    }
}
