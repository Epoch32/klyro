use crate::engine::{MAX_DELEGATION_TTL_MS, RbacError, RbacManager, delegation_chain_active};
use crate::types::{
    AccessCheckRequest, AccessRequest, AccessRequestStatus, DelegationGrant, Principal,
    ProjectRecord, ResourceKind, RoleBinding, RoleDefinition, Scope, Subject, TimeGate,
};
use klyro_host_ops::now_unix_ms;
use std::collections::BTreeSet;

fn validate_slug(raw: &str, label: &str) -> Result<String, RbacError> {
    let clean = raw.trim().to_ascii_lowercase();
    if clean.len() < 2
        || clean.len() > 48
        || !clean
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || clean.starts_with('-')
        || clean.ends_with('-')
    {
        return Err(RbacError::Invalid(format!(
            "{label} must be 2..=48 lowercase letters, digits, or '-'"
        )));
    }
    Ok(clean)
}

pub struct CreateDelegationInput {
    pub grantor: Subject,
    pub grantee: Principal,
    pub permissions: Vec<String>,
    pub scope: Scope,
    pub expires_at_ms: u64,
    pub time_gate: Option<TimeGate>,
    pub allowed_cidrs: Vec<String>,
    pub max_uses: Option<u32>,
    pub max_depth: Option<u8>,
    pub reason: String,
    pub now_ms: Option<u64>,
}

impl RbacManager {
    pub fn upsert_project(&self, mut proj: ProjectRecord) -> Result<ProjectRecord, RbacError> {
        proj.id = validate_slug(&proj.id, "project id")?;
        if proj.name.trim().is_empty() {
            proj.name = proj.id.clone();
        }
        let mut state = self.state.write().expect("rbac lock");
        if proj.created_at_ms == 0 {
            proj.created_at_ms = state
                .projects
                .get(&proj.id)
                .map(|p| p.created_at_ms)
                .unwrap_or_else(now_unix_ms);
        }
        state.projects.insert(proj.id.clone(), proj.clone());
        self.save_policy(&state)?;
        Ok(proj)
    }

    pub fn delete_project(&self, id: &str) -> Result<(), RbacError> {
        if id == "default" {
            return Err(RbacError::Invalid("cannot delete the default project".into()));
        }
        let mut state = self.state.write().expect("rbac lock");
        if state.projects.remove(id).is_none() {
            return Err(RbacError::NotFound(format!("project '{id}' not found")));
        }
        state
            .bindings
            .retain(|b| !matches!(&b.scope, Scope::Project { project_id } if project_id == id));
        self.save_policy(&state)?;
        Ok(())
    }

    pub fn assign_resource(
        &self,
        project_id: &str,
        kind: ResourceKind,
        resource_id: &str,
    ) -> Result<ProjectRecord, RbacError> {
        let rid = resource_id.trim();
        if rid.is_empty() {
            return Err(RbacError::Invalid("resource id cannot be empty".into()));
        }
        let mut state = self.state.write().expect("rbac lock");
        if !state.projects.contains_key(project_id) {
            return Err(RbacError::NotFound(format!("project '{project_id}' not found")));
        }
        // Detach from any other project first so resource belongs to exactly one workspace.
        for proj in state.projects.values_mut() {
            let list = match kind {
                ResourceKind::Workload => &mut proj.resources.workloads,
                ResourceKind::Database => &mut proj.resources.databases,
                ResourceKind::Route => &mut proj.resources.routes,
                ResourceKind::Secret => &mut proj.resources.secret_prefixes,
                _ => {
                    return Err(RbacError::Invalid(format!(
                        "resource kind '{}' cannot be assigned to a project",
                        kind.as_str()
                    )));
                }
            };
            list.retain(|x| x != rid);
        }
        let proj = state.projects.get_mut(project_id).expect("checked");
        let list = match kind {
            ResourceKind::Workload => &mut proj.resources.workloads,
            ResourceKind::Database => &mut proj.resources.databases,
            ResourceKind::Route => &mut proj.resources.routes,
            ResourceKind::Secret => &mut proj.resources.secret_prefixes,
            _ => unreachable!(),
        };
        list.push(rid.to_string());
        let out = proj.clone();
        self.save_policy(&state)?;
        Ok(out)
    }

    pub fn upsert_role(&self, mut role: RoleDefinition) -> Result<RoleDefinition, RbacError> {
        role.id = validate_slug(&role.id, "role id")?;
        if role.name.trim().is_empty() {
            role.name = role.id.clone();
        }
        let mut state = self.state.write().expect("rbac lock");
        if state.roles.get(&role.id).is_some_and(|r| r.builtin) {
            return Err(RbacError::Invalid(format!(
                "built-in role '{}' cannot be modified",
                role.id
            )));
        }
        role.builtin = false;
        if role.created_at_ms == 0 {
            role.created_at_ms = now_unix_ms();
        }
        state.roles.insert(role.id.clone(), role.clone());
        self.save_policy(&state)?;
        Ok(role)
    }

    pub fn delete_role(&self, id: &str) -> Result<(), RbacError> {
        let mut state = self.state.write().expect("rbac lock");
        let Some(existing) = state.roles.get(id) else {
            return Err(RbacError::NotFound(format!("role '{id}' not found")));
        };
        if existing.builtin {
            return Err(RbacError::Invalid(format!(
                "built-in role '{id}' cannot be deleted"
            )));
        }
        state.roles.remove(id);
        state.bindings.retain(|b| b.role_id != id);
        self.save_policy(&state)?;
        Ok(())
    }

    pub fn create_binding(&self, mut binding: RoleBinding) -> Result<RoleBinding, RbacError> {
        let mut state = self.state.write().expect("rbac lock");
        if !state.roles.contains_key(&binding.role_id) {
            return Err(RbacError::NotFound(format!(
                "role '{}' not found",
                binding.role_id
            )));
        }
        if let Scope::Project { project_id } = &binding.scope
            && project_id != "*"
            && !state.projects.contains_key(project_id)
        {
            return Err(RbacError::NotFound(format!(
                "project '{project_id}' not found"
            )));
        }
        let ts = now_unix_ms();
        if binding.id.trim().is_empty() {
            binding.id = format!("bnd-{ts}-{}", state.bindings.len());
        }
        binding.created_at_ms = ts;
        state.bindings.push(binding.clone());
        self.save_policy(&state)?;
        Ok(binding)
    }

    pub fn update_binding(&self, id: &str, enabled: Option<bool>, time_gate: Option<Option<TimeGate>>) -> Result<RoleBinding, RbacError> {
        let mut state = self.state.write().expect("rbac lock");
        let Some(b) = state.bindings.iter_mut().find(|x| x.id == id) else {
            return Err(RbacError::NotFound(format!("binding '{id}' not found")));
        };
        if let Some(en) = enabled {
            b.enabled = en;
        }
        if let Some(tg) = time_gate {
            b.time_gate = tg;
        }
        let out = b.clone();
        self.save_policy(&state)?;
        Ok(out)
    }

    pub fn delete_binding(&self, id: &str) -> Result<(), RbacError> {
        let mut state = self.state.write().expect("rbac lock");
        let before = state.bindings.len();
        state.bindings.retain(|b| b.id != id);
        if state.bindings.len() == before {
            return Err(RbacError::NotFound(format!("binding '{id}' not found")));
        }
        self.save_policy(&state)?;
        Ok(())
    }

    pub fn create_delegation(
        &self,
        input: CreateDelegationInput,
    ) -> Result<DelegationGrant, RbacError> {
        let now = input.now_ms.unwrap_or_else(now_unix_ms);
        if input.permissions.is_empty() {
            return Err(RbacError::Invalid("at least one permission is required".into()));
        }
        if input.expires_at_ms <= now {
            return Err(RbacError::Invalid("expiration must be in the future".into()));
        }
        if input.expires_at_ms - now > MAX_DELEGATION_TTL_MS {
            return Err(RbacError::Invalid("delegation TTL cannot exceed 30 days".into()));
        }

        // Verify grantor holds every requested permission on the target scope (attenuation).
        let (target_proj, target_kind, target_id) = match &input.scope {
            Scope::Global => (None, ResourceKind::Any, None),
            Scope::Project { project_id } => (Some(project_id.clone()), ResourceKind::Any, None),
            Scope::Resource {
                resource_kind,
                resource_id,
            } => (None, *resource_kind, Some(resource_id.clone())),
        };
        for perm in &input.permissions {
            let dec = self.evaluate(&AccessCheckRequest {
                subject: input.grantor.clone(),
                permission: perm.clone(),
                resource_kind: target_kind,
                resource_id: target_id.clone(),
                project_id: target_proj.clone(),
                now_ms: Some(now),
                consume_use: false,
            });
            if !dec.allowed {
                return Err(RbacError::Forbidden(format!(
                    "cannot delegate '{perm}': grantor does not currently hold it on this scope"
                )));
            }
        }

        let mut state = self.state.write().expect("rbac lock");
        let parent = Self::find_matching_delegation_for_subgrant(
            &state,
            &input.grantor,
            &input.scope,
            &input.permissions,
            now,
        );
        let (parent_id, depth, max_depth, capped_exp) = if let Some(p) = parent {
            delegation_chain_active(&state, &p, now).map_err(RbacError::Forbidden)?;
            if p.depth >= p.max_depth {
                return Err(RbacError::Forbidden(format!(
                    "delegation depth limit ({}) reached on parent grant '{}'",
                    p.max_depth, p.id
                )));
            }
            (
                Some(p.id),
                p.depth + 1,
                p.max_depth,
                input.expires_at_ms.min(p.expires_at_ms),
            )
        } else {
            (None, 0, input.max_depth.unwrap_or(1).min(3), input.expires_at_ms)
        };

        let id = format!("del-{now}-{}", state.delegations.len());
        let grant = DelegationGrant {
            id,
            grantor: input.grantor.username,
            grantee: input.grantee,
            permissions: input.permissions,
            scope: input.scope,
            parent_delegation_id: parent_id,
            depth,
            max_depth,
            expires_at_ms: capped_exp,
            time_gate: input.time_gate,
            allowed_cidrs: input.allowed_cidrs,
            max_uses: input.max_uses,
            uses_count: 0,
            revoked: false,
            revoked_by: None,
            revoked_at_ms: None,
            reason: input.reason,
            created_at_ms: now,
        };
        state.delegations.insert(0, grant.clone());
        self.save_policy(&state)?;
        Ok(grant)
    }

    /// Revokes a delegation grant AND cascades revocation to all descendant sub-delegations.
    pub fn revoke_delegation(&self, id: &str, actor: &str) -> Result<usize, RbacError> {
        let now = now_unix_ms();
        let mut state = self.state.write().expect("rbac lock");
        if !state.delegations.iter().any(|d| d.id == id) {
            return Err(RbacError::NotFound(format!("delegation '{id}' not found")));
        }
        let mut to_revoke = BTreeSet::new();
        to_revoke.insert(id.to_string());
        loop {
            let mut added = false;
            for d in &state.delegations {
                if let Some(pid) = &d.parent_delegation_id
                    && to_revoke.contains(pid)
                    && to_revoke.insert(d.id.clone())
                {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        let mut count = 0usize;
        for d in &mut state.delegations {
            if to_revoke.contains(&d.id) && !d.revoked {
                d.revoked = true;
                d.revoked_by = Some(actor.to_string());
                d.revoked_at_ms = Some(now);
                count += 1;
            }
        }
        self.save_policy(&state)?;
        Ok(count)
    }

    pub fn create_request(&self, mut req: AccessRequest) -> Result<AccessRequest, RbacError> {
        if req.permissions.is_empty() {
            return Err(RbacError::Invalid("at least one permission is required".into()));
        }
        if req.ttl_minutes == 0 || req.ttl_minutes > 7 * 24 * 60 {
            return Err(RbacError::Invalid("ttl_minutes must be 1..=10080".into()));
        }
        let ts = now_unix_ms();
        let mut state = self.state.write().expect("rbac lock");
        req.id = format!("req-{ts}-{}", state.requests.len());
        req.status = AccessRequestStatus::Pending;
        req.created_at_ms = ts;
        state.requests.insert(0, req.clone());
        self.save_policy(&state)?;
        Ok(req)
    }

    pub fn approve_request(
        &self,
        id: &str,
        approver: &Subject,
        note: String,
    ) -> Result<(AccessRequest, DelegationGrant), RbacError> {
        let req = {
            let state = self.state.read().expect("rbac lock");
            state
                .requests
                .iter()
                .find(|r| r.id == id)
                .cloned()
                .ok_or_else(|| RbacError::NotFound(format!("request '{id}' not found")))?
        };
        if req.status != AccessRequestStatus::Pending {
            return Err(RbacError::Invalid("request is already decided".into()));
        }
        let now = now_unix_ms();
        let grant = self.create_delegation(CreateDelegationInput {
            grantor: approver.clone(),
            grantee: Principal::User(req.requester.clone()),
            permissions: req.permissions.clone(),
            scope: req.scope.clone(),
            expires_at_ms: now.saturating_add(req.ttl_minutes.saturating_mul(60_000)),
            time_gate: None,
            allowed_cidrs: Vec::new(),
            max_uses: None,
            max_depth: Some(0),
            reason: format!("JIT request {}: {}", req.id, req.reason),
            now_ms: Some(now),
        })?;
        let mut state = self.state.write().expect("rbac lock");
        let item = state.requests.iter_mut().find(|r| r.id == id).expect("checked");
        item.status = AccessRequestStatus::Approved;
        item.decided_by = Some(approver.username.clone());
        item.decided_at_ms = Some(now);
        item.decision_note = note;
        item.grant_id = Some(grant.id.clone());
        let out = item.clone();
        self.save_policy(&state)?;
        Ok((out, grant))
    }

    pub fn deny_request(&self, id: &str, decider: &str, note: String) -> Result<AccessRequest, RbacError> {
        let mut state = self.state.write().expect("rbac lock");
        let Some(item) = state.requests.iter_mut().find(|r| r.id == id) else {
            return Err(RbacError::NotFound(format!("request '{id}' not found")));
        };
        if item.status != AccessRequestStatus::Pending {
            return Err(RbacError::Invalid("request is already decided".into()));
        }
        item.status = AccessRequestStatus::Denied;
        item.decided_by = Some(decider.to_string());
        item.decided_at_ms = Some(now_unix_ms());
        item.decision_note = note;
        let out = item.clone();
        self.save_policy(&state)?;
        Ok(out)
    }
}
