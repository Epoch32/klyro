use axum::body::Body;
use axum::http::{Request as HttpRequest, StatusCode, header};
use http_body_util::BodyExt;
use klyro_auth::{AuthState, Role};
use klyro_daemon::{DaemonConfig, build_http_router, init_control_service};
use tower::ServiceExt;

async fn read_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn rbac_project_scoping_single_use_delegation_deny_and_jit() {
    let base_dir = std::env::temp_dir().join(format!("klyro_rbac_http_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base_dir);
    let cfg = DaemonConfig {
        node_id: 1,
        data_dir: base_dir.clone(),
        grpc_listen: "127.0.0.1:0".parse().unwrap(),
        insecure: true,
        bootstrap_self: true,
        demo_nodes: 0,
    };
    let (mut svc, _) = init_control_service(&cfg).await.unwrap();
    let auth = AuthState::new(b"rbac-test-master-key", None, true);
    let (viewer_tok, _) = auth.tokens.create("alice", Role::Viewer);
    let (op_tok, _) = auth.tokens.create("bob", Role::Operator);
    let (admin_tok, _) = auth.tokens.create("admin", Role::Admin);
    svc.auth = auth;
    let app = build_http_router(svc.clone());

    // 1. Admin creates 'prod' project and operator creates 'orders-pg' database
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/projects")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "id": "prod",
                        "name": "Production",
                        "environment": "production",
                        "protected": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/databases")
                .header(header::AUTHORIZATION, format!("Bearer {op_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "id": "orders-pg",
                        "name": "Orders DB",
                        "engine": "postgres"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/projects/prod/assign")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "kind": "database",
                        "resource_id": "orders-pg"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 2. Viewer token initially forbidden from reading credentials
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/v1/databases/orders-pg/credentials")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 3. Admin grants single-use delegated credential read to token:alice on project:prod
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/delegations")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "grantee": { "kind": "user", "id": "token:alice" },
                        "permissions": ["databases:credentials.read"],
                        "scope": { "kind": "project", "project_id": "prod" },
                        "ttl_minutes": 30,
                        "max_uses": 1,
                        "reason": "break-glass incident"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // 4. First use succeeds (200), second use fails (403 — max uses exhausted)
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/v1/databases/orders-pg/credentials")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/v1/databases/orders-pg/credentials")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 5. Explicit deny blocks operator from deleting prod database
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/roles")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "id": "no-delete-prod",
                        "name": "No Delete Prod",
                        "allow": [],
                        "deny": ["databases:delete"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/bindings")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "principal": { "kind": "user", "id": "token:bob" },
                        "role_id": "no-delete-prod",
                        "scope": { "kind": "project", "project_id": "prod" },
                        "reason": "freeze prod deletions"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("DELETE")
                .uri("/v1/databases/orders-pg?purge=true")
                .header(header::AUTHORIZATION, format!("Bearer {op_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 6. Simulator returns decision trace
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/simulate")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "subject": {
                            "username": "token:bob",
                            "groups": [],
                            "legacy_role": "operator"
                        },
                        "permission": "databases:delete",
                        "resource_kind": "database",
                        "resource_id": "orders-pg"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sim = read_json(resp).await;
    assert_eq!(sim["allowed"], false);
    assert!(!sim["trace"].as_array().unwrap().is_empty());

    // 7. JIT access request -> approve mints grant
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/rbac/requests")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "permissions": ["databases:backup"],
                        "scope": { "kind": "project", "project_id": "prod" },
                        "ttl_minutes": 15,
                        "reason": "before release"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let req_json = read_json(resp).await;
    let req_id = req_json["id"].as_str().unwrap();

    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(format!("/v1/rbac/requests/{req_id}/approve"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let approved = read_json(resp).await;
    assert!(approved["grant"]["id"].as_str().is_some());

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[tokio::test]
async fn rbac_middleware_enforces_workloads_secrets_routes_and_admin_endpoints() {
    let base_dir = std::env::temp_dir().join(format!(
        "klyro_rbac_mw_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    let cfg = DaemonConfig {
        node_id: 1,
        data_dir: base_dir.clone(),
        grpc_listen: "127.0.0.1:0".parse().unwrap(),
        insecure: true,
        bootstrap_self: true,
        demo_nodes: 0,
    };
    let (mut svc, _) = init_control_service(&cfg).await.unwrap();
    let auth = AuthState::new(b"rbac-mw-test-master-key", None, true);
    let (viewer_tok, _) = auth.tokens.create("viewer1", Role::Viewer);
    let (op_tok, _) = auth.tokens.create("op1", Role::Operator);
    let (admin_tok, _) = auth.tokens.create("admin1", Role::Admin);
    svc.auth = auth;
    let app = build_http_router(svc.clone());

    let call = |method: &str, uri: &str, token: Option<&str>, body: Option<serde_json::Value>| {
        let app = app.clone();
        let method = method.to_string();
        let uri = uri.to_string();
        let token = token.map(ToString::to_string);
        async move {
            let mut builder = HttpRequest::builder().method(method.as_str()).uri(&uri);
            if let Some(t) = token {
                builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
            }
            let req = if let Some(b) = body {
                builder
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(b.to_string()))
                    .unwrap()
            } else {
                builder.body(Body::empty()).unwrap()
            };
            app.oneshot(req).await.unwrap()
        }
    };

    // 1. Public healthz vs authenticated status
    assert_eq!(call("GET", "/healthz", None, None).await.status(), StatusCode::OK);
    assert_eq!(call("GET", "/v1/status", None, None).await.status(), StatusCode::UNAUTHORIZED);

    // 2. Viewer baseline permissions
    assert_eq!(call("GET", "/v1/status", Some(&viewer_tok), None).await.status(), StatusCode::OK);
    assert_eq!(call("GET", "/v1/host", Some(&viewer_tok), None).await.status(), StatusCode::OK);
    assert_eq!(call("POST", "/v1/host/power", Some(&viewer_tok), None).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(call("GET", "/v1/tokens", Some(&viewer_tok), None).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(call("GET", "/v1/secrets", Some(&viewer_tok), None).await.status(), StatusCode::FORBIDDEN);

    // 3. Operator cannot hit admin-only host power or tokens
    assert_eq!(call("POST", "/v1/host/power", Some(&op_tok), None).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(call("GET", "/v1/tokens", Some(&op_tok), None).await.status(), StatusCode::FORBIDDEN);

    // 4. Admin creates project 'prod' with workloads: ["app-*"] and secret_prefixes: ["prod/*"]
    let resp = call(
        "POST",
        "/v1/rbac/projects",
        Some(&admin_tok),
        Some(serde_json::json!({
            "id": "prod",
            "name": "Production",
            "environment": "production",
            "protected": true,
            "resources": {
                "workloads": ["app-*"],
                "secret_prefixes": ["prod/*"]
            }
        })),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // 5. Viewer initially forbidden from starting app-1; delegation unlocks app-1 (404 missing) but not other-1 (403)
    assert_eq!(
        call("POST", "/v1/workloads/app-1/start", Some(&viewer_tok), None).await.status(),
        StatusCode::FORBIDDEN
    );
    let resp = call(
        "POST",
        "/v1/rbac/delegations",
        Some(&admin_tok),
        Some(serde_json::json!({
            "grantee": { "kind": "user", "id": "token:viewer1" },
            "permissions": ["workloads:power"],
            "scope": { "kind": "project", "project_id": "prod" },
            "ttl_minutes": 30,
            "reason": "oncall restart"
        })),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);

    let delegated_status = call("POST", "/v1/workloads/app-1/start", Some(&viewer_tok), None)
        .await
        .status();
    assert_ne!(delegated_status, StatusCode::FORBIDDEN);
    assert_ne!(delegated_status, StatusCode::UNAUTHORIZED);
    assert_eq!(delegated_status, StatusCode::NOT_FOUND);
    assert_eq!(
        call("POST", "/v1/workloads/other-1/start", Some(&viewer_tok), None).await.status(),
        StatusCode::FORBIDDEN
    );

    // 6. Operator with explicit deny on workloads:delete for prod is blocked and audited
    let resp = call(
        "POST",
        "/v1/rbac/roles",
        Some(&admin_tok),
        Some(serde_json::json!({
            "id": "no-wk-delete-prod",
            "name": "No Workload Delete Prod",
            "allow": [],
            "deny": ["workloads:delete"]
        })),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let resp = call(
        "POST",
        "/v1/rbac/bindings",
        Some(&admin_tok),
        Some(serde_json::json!({
            "principal": { "kind": "user", "id": "token:op1" },
            "role_id": "no-wk-delete-prod",
            "scope": { "kind": "project", "project_id": "prod" },
            "reason": "protect prod workloads"
        })),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(
        call("DELETE", "/v1/workloads/app-1", Some(&op_tok), None).await.status(),
        StatusCode::FORBIDDEN
    );
    let audit = svc.rbac.list_audit(20);
    assert!(
        audit.iter().any(|e| e.actor == "token:op1"
            && e.action == "workloads:delete"
            && e.decision == "deny"),
        "expected deny audit entry for token:op1 workloads:delete"
    );

    // 7. Viewer delegated vault:write on project prod can write/delete prod/api-key but not other/api-key
    let resp = call(
        "POST",
        "/v1/rbac/delegations",
        Some(&admin_tok),
        Some(serde_json::json!({
            "grantee": { "kind": "user", "id": "token:viewer1" },
            "permissions": ["vault:write"],
            "scope": { "kind": "project", "project_id": "prod" },
            "ttl_minutes": 30,
            "reason": "rotate prod secret"
        })),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);

    let ok_put = call(
        "POST",
        "/v1/secrets",
        Some(&viewer_tok),
        Some(serde_json::json!({ "path": "prod/api-key", "value": "s3cr3t" })),
    )
    .await;
    assert_eq!(ok_put.status(), StatusCode::OK);

    let denied_put = call(
        "POST",
        "/v1/secrets",
        Some(&viewer_tok),
        Some(serde_json::json!({ "path": "other/api-key", "value": "nope" })),
    )
    .await;
    assert_eq!(denied_put.status(), StatusCode::FORBIDDEN);

    let ok_del = call("DELETE", "/v1/secrets/prod/api-key", Some(&viewer_tok), None).await;
    assert_eq!(ok_del.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&base_dir);
}
