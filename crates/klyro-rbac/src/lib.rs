//! Fine-grained RBAC, Projects/Quotas, attenuated Delegated Access,
//! JIT access requests, Time Gates, and Decision Trace auditing for Klyro.

pub mod catalog;
pub mod engine;
pub mod matcher;
pub mod mutations;
#[cfg(test)]
mod tests;
pub mod types;

pub use catalog::{builtin_permissions, builtin_roles, default_project};
pub use engine::{RbacError, RbacManager};
pub use matcher::{
    cidr_matches, evaluate_time_gate, glob_matches, permission_matches, scope_is_subset,
    scope_matches,
};
pub use mutations::CreateDelegationInput;
pub use types::{
    AccessCheckRequest, AccessRequest, AccessRequestStatus, Decision, DelegationGrant, LegacyRole,
    PermissionDef, Principal, ProjectRecord, ProjectResources, RbacAuditEntry, RbacPolicyState,
    ResourceKind, ResourceQuota, RoleBinding, RoleDefinition, ScheduleWindow, Scope, Subject,
    TimeGate, TimeGateMode, TraceEntry,
};
