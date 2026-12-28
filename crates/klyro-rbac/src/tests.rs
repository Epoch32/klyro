use crate::matcher::{cidr_matches, evaluate_time_gate, glob_matches, permission_matches};
use crate::mutations::CreateDelegationInput;
use crate::types::{
    AccessCheckRequest, AccessRequest, LegacyRole, Principal, ProjectRecord, ResourceKind,
    RoleBinding, RoleDefinition, ScheduleWindow, Scope, Subject, TimeGate, TimeGateMode,
};
use crate::RbacManager;

fn subj(username: &str, legacy_role: LegacyRole) -> Subject {
    Subject {
        username: username.into(),
        groups: vec![],
        legacy_role,
        token_id: None,
        source_ip: Some("10.0.0.5".into()),
    }
}

#[test]
fn glob_permission_and_cidr_matchers_work() {
    assert!(glob_matches("orders-*", "orders-pg"));
    assert!(!glob_matches("orders-*", "billing-pg"));
    assert!(permission_matches("databases:*", "databases:credentials.read"));
    assert!(permission_matches("databases:credentials.*", "databases:credentials.rotate"));
    assert!(!permission_matches("databases:read", "databases:delete"));

    assert!(cidr_matches(&["10.0.0.0/8".into()], Some("10.42.1.2")));
    assert!(!cidr_matches(&["10.0.0.0/8".into()], Some("192.168.1.5")));
    assert!(cidr_matches(&["fd00::/8".into()], Some("fd00::1234")));
    assert!(cidr_matches(&[], None));
}

#[test]
fn time_gates_enforce_bounds_business_hours_overnight_and_freeze() {
    // 2026-12-28T16:00:00Z = Monday (dow=1), 16:00 UTC (minute=960)
    let mon_1600_utc_ms: u64 = 1_798_473_600_000;
    let mon_0200_utc_ms: u64 = mon_1600_utc_ms - (14 * 3_600_000);
    let fri_2200_utc_ms: u64 = mon_1600_utc_ms + (4 * 86_400_000) + (6 * 3_600_000);

    let business = TimeGate {
        not_before_ms: Some(mon_1600_utc_ms - 60_000),
        expires_at_ms: Some(mon_1600_utc_ms + 3_600_000),
        schedule: Some(ScheduleWindow {
            days_of_week: vec![1, 2, 3, 4, 5],
            start_minute: 9 * 60,
            end_minute: 17 * 60,
            tz_offset_minutes: 0,
            mode: TimeGateMode::AllowDuring,
        }),
        label: "business hours".into(),
    };
    assert!(evaluate_time_gate(&business, mon_1600_utc_ms).is_ok());
    assert!(evaluate_time_gate(&business, mon_0200_utc_ms).is_err());

    // Overnight maintenance window: Sun-Thu 22:00 -> 06:00 UTC
    let overnight = TimeGate {
        schedule: Some(ScheduleWindow {
            days_of_week: vec![0, 1, 2, 3, 4],
            start_minute: 22 * 60,
            end_minute: 6 * 60,
            tz_offset_minutes: 0,
            mode: TimeGateMode::AllowDuring,
        }),
        label: "overnight window".into(),
        ..Default::default()
    };
    assert!(evaluate_time_gate(&overnight, mon_0200_utc_ms).is_ok());
    assert!(evaluate_time_gate(&overnight, mon_1600_utc_ms).is_err());

    // Friday-night freeze window (DenyDuring)
    let freeze = TimeGate {
        schedule: Some(ScheduleWindow {
            days_of_week: vec![5],
            start_minute: 18 * 60,
            end_minute: 24 * 60,
            tz_offset_minutes: 0,
            mode: TimeGateMode::DenyDuring,
        }),
        label: "friday freeze".into(),
        ..Default::default()
    };
    assert!(evaluate_time_gate(&freeze, fri_2200_utc_ms).is_err());
    assert!(evaluate_time_gate(&freeze, mon_1600_utc_ms).is_ok());
}

#[test]
fn explicit_deny_and_project_scoping_override_allows() {
    let rbac = RbacManager::in_memory();
    rbac.upsert_project(ProjectRecord {
        id: "prod".into(),
        name: "Production".into(),
        description: String::new(),
        environment: "production".into(),
        protected: true,
        quota: Default::default(),
        resources: Default::default(),
        default_time_gate: None,
        created_at_ms: 0,
    })
    .unwrap();
    rbac.assign_resource("prod", ResourceKind::Database, "orders-pg").unwrap();

    rbac.upsert_role(RoleDefinition {
        id: "no-prod-delete".into(),
        name: "No Prod Delete".into(),
        description: String::new(),
        builtin: false,
        allow: vec![],
        deny: vec!["databases:delete".into()],
        max_delegation_depth: 0,
        created_at_ms: 0,
    })
    .unwrap();
    rbac.create_binding(RoleBinding {
        id: "b1".into(),
        principal: Principal::User("alice".into()),
        role_id: "no-prod-delete".into(),
        scope: Scope::Project {
            project_id: "prod".into(),
        },
        time_gate: None,
        allowed_cidrs: vec![],
        enabled: true,
        reason: "protect prod".into(),
        created_by: "admin".into(),
        created_at_ms: 0,
    })
    .unwrap();

    // Operator normally deletes databases, but explicit deny blocks prod orders-pg
    let prod_del = rbac.evaluate(&AccessCheckRequest {
        subject: subj("alice", LegacyRole::Operator),
        permission: "databases:delete".into(),
        resource_kind: ResourceKind::Database,
        resource_id: Some("orders-pg".into()),
        project_id: None,
        now_ms: Some(1_000_000),
        consume_use: false,
    });
    assert!(!prod_del.allowed);
    assert!(prod_del.denied_by.is_some());

    // Staging / default DB still allowed for Operator
    let dev_del = rbac.evaluate(&AccessCheckRequest {
        subject: subj("alice", LegacyRole::Operator),
        permission: "databases:delete".into(),
        resource_kind: ResourceKind::Database,
        resource_id: Some("dev-pg".into()),
        project_id: None,
        now_ms: Some(1_000_000),
        consume_use: false,
    });
    assert!(dev_del.allowed);
}

#[test]
fn attenuated_delegation_single_use_and_cascade_revocation() {
    let rbac = RbacManager::in_memory();
    let now = 1_700_000_000_000u64;

    // Escalation rejected: viewer cannot delegate vault:write
    let esc = rbac.create_delegation(CreateDelegationInput {
        grantor: subj("bob", LegacyRole::Viewer),
        grantee: Principal::User("carol".into()),
        permissions: vec!["vault:write".into()],
        scope: Scope::Global,
        expires_at_ms: now + 3_600_000,
        time_gate: None,
        allowed_cidrs: vec![],
        max_uses: None,
        max_depth: Some(0),
        reason: "nope".into(),
        now_ms: Some(now),
    });
    assert!(esc.is_err());

    // Admin grants single-use credential read on orders-pg to bob
    let g1 = rbac
        .create_delegation(CreateDelegationInput {
            grantor: subj("admin", LegacyRole::Admin),
            grantee: Principal::User("bob".into()),
            permissions: vec!["databases:credentials.read".into()],
            scope: Scope::Resource {
                resource_kind: ResourceKind::Database,
                resource_id: "orders-pg".into(),
            },
            expires_at_ms: now + 3_600_000,
            time_gate: None,
            allowed_cidrs: vec![],
            max_uses: Some(1),
            max_depth: Some(1),
            reason: "on-call incident".into(),
            now_ms: Some(now),
        })
        .unwrap();

    // First use allowed and consumes the grant
    let first = rbac.evaluate(&AccessCheckRequest {
        subject: subj("bob", LegacyRole::Viewer),
        permission: "databases:credentials.read".into(),
        resource_kind: ResourceKind::Database,
        resource_id: Some("orders-pg".into()),
        project_id: None,
        now_ms: Some(now + 1000),
        consume_use: true,
    });
    assert!(first.allowed);

    // Second use denied (exhausted max_uses)
    let second = rbac.evaluate(&AccessCheckRequest {
        subject: subj("bob", LegacyRole::Viewer),
        permission: "databases:credentials.read".into(),
        resource_kind: ResourceKind::Database,
        resource_id: Some("orders-pg".into()),
        project_id: None,
        now_ms: Some(now + 2000),
        consume_use: true,
    });
    assert!(!second.allowed);

    // Cascade revocation: revoking parent revokes child
    let parent = rbac
        .create_delegation(CreateDelegationInput {
            grantor: subj("admin", LegacyRole::Admin),
            grantee: Principal::User("lead".into()),
            permissions: vec!["databases:query".into()],
            scope: Scope::Project {
                project_id: "default".into(),
            },
            expires_at_ms: now + 7_200_000,
            time_gate: None,
            allowed_cidrs: vec![],
            max_uses: None,
            max_depth: Some(2),
            reason: "lead".into(),
            now_ms: Some(now),
        })
        .unwrap();
    let child = rbac
        .create_delegation(CreateDelegationInput {
            grantor: subj("lead", LegacyRole::Viewer),
            grantee: Principal::User("dev".into()),
            permissions: vec!["databases:query".into()],
            scope: Scope::Project {
                project_id: "default".into(),
            },
            expires_at_ms: now + 7_200_000,
            time_gate: None,
            allowed_cidrs: vec![],
            max_uses: None,
            max_depth: Some(1),
            reason: "sub".into(),
            now_ms: Some(now + 10),
        })
        .unwrap();
    assert_eq!(child.parent_delegation_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(rbac.revoke_delegation(&parent.id, "admin").unwrap(), 2);
    assert!(!rbac.evaluate(&AccessCheckRequest {
        subject: subj("dev", LegacyRole::Viewer),
        permission: "databases:query".into(),
        resource_kind: ResourceKind::Database,
        resource_id: Some("any".into()),
        project_id: None,
        now_ms: Some(now + 100),
        consume_use: false,
    }).allowed);
    let _ = g1;
}

#[test]
fn jit_access_request_approval_mints_grant() {
    let rbac = RbacManager::in_memory();
    let req = rbac
        .create_request(AccessRequest {
            id: String::new(),
            requester: "eve".into(),
            permissions: vec!["databases:backup".into()],
            scope: Scope::Project {
                project_id: "default".into(),
            },
            ttl_minutes: 30,
            reason: "pre-deploy backup".into(),
            status: Default::default(),
            decided_by: None,
            decided_at_ms: None,
            decision_note: String::new(),
            grant_id: None,
            created_at_ms: 0,
        })
        .unwrap();
    let (approved, grant) = rbac
        .approve_request(&req.id, &subj("admin", LegacyRole::Admin), "ok".into())
        .unwrap();
    assert_eq!(approved.grant_id.as_deref(), Some(grant.id.as_str()));
    let dec = rbac.evaluate(&AccessCheckRequest {
        subject: subj("eve", LegacyRole::Viewer),
        permission: "databases:backup".into(),
        resource_kind: ResourceKind::Database,
        resource_id: Some("app".into()),
        project_id: None,
        now_ms: None,
        consume_use: false,
    });
    assert!(dec.allowed);
}
