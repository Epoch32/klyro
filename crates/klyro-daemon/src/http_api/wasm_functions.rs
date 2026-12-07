use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::wasm_functions::WasmFunctionSpec;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use klyro_auth::Role;
use klyro_wasm_host::{EdgeRequest, starter_templates};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(crate) struct UpsertFunctionBody {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source_wat: String,
    #[serde(default)]
    pub public_edge: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub vault_bindings: BTreeMap<String, String>,
}

#[derive(Deserialize, Default)]
pub(crate) struct InvokeFunctionBody {
    #[serde(default = "default_get")]
    pub method: String,
    #[serde(default = "default_root")]
    pub path: String,
    #[serde(default)]
    pub body: String,
}

fn default_true() -> bool {
    true
}
fn default_get() -> String {
    "GET".into()
}
fn default_root() -> String {
    "/".into()
}

fn resolve_vault_bindings(svc: &ControlService, spec: &WasmFunctionSpec) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if spec.vault_bindings.is_empty() {
        return out;
    }
    let st = svc.raft.state();
    for (env_key, uri) in &spec.vault_bindings {
        let path = uri.trim().trim_start_matches("vault://");
        if let Some(sealed) = st.secrets.get(path)
            && let Ok(raw) = svc.vault.unseal(path, sealed)
            && let Ok(val) = String::from_utf8(raw)
        {
            out.insert(env_key.clone(), val);
        }
    }
    out
}

pub(crate) async fn http_list_functions(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let functions = svc.wasm_functions.list();
    let templates: Vec<_> = starter_templates()
        .iter()
        .map(|t| {
            serde_json::json!({
                "id": t.id,
                "name": t.name,
                "description": t.description,
                "wat": t.wat,
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "functions": functions,
        "templates": templates,
    })))
}

pub(crate) async fn http_upsert_function(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertFunctionBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let existing = svc.wasm_functions.get(body.id.trim());
    let spec = WasmFunctionSpec {
        id: body.id,
        name: body.name,
        description: body.description,
        source_wat: body.source_wat,
        public_edge: body.public_edge,
        enabled: body.enabled,
        env: body.env,
        vault_bindings: body.vault_bindings,
        kv: existing.as_ref().map(|e| e.kv.clone()).unwrap_or_default(),
        invocations: existing.as_ref().map(|e| e.invocations).unwrap_or(0),
        avg_duration_us: existing.as_ref().map(|e| e.avg_duration_us).unwrap_or(0),
        last_status: existing.as_ref().and_then(|e| e.last_status),
        last_error: None,
        created_at_ms: existing.as_ref().map(|e| e.created_at_ms).unwrap_or(0),
        updated_at_ms: 0,
    };
    let saved = svc
        .wasm_functions
        .upsert(spec)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "wasm.deploy",
        format!("Deploy WASM function '{}'", saved.id),
        &saved.id,
        true,
        format!(
            "Compiled & deployed ({})",
            if saved.public_edge { "public /edge" } else { "authenticated" }
        ),
    );
    Ok(Json(serde_json::to_value(saved).unwrap_or_default()))
}

pub(crate) async fn http_delete_function(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let deleted = svc
        .wasm_functions
        .delete(&id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !deleted {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("edge function '{id}' not found"),
        ));
    }
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_invoke_function(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<InvokeFunctionBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let req_in = body.map(|b| b.0).unwrap_or_default();
    let spec = svc
        .wasm_functions
        .get(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("edge function '{id}' not found")))?;
    let vault_env = resolve_vault_bindings(&svc, &spec);
    let edge_req = EdgeRequest {
        method: req_in.method,
        path: req_in.path,
        query: String::new(),
        headers: BTreeMap::new(),
        body: req_in.body.into_bytes(),
    };
    let resp = svc
        .wasm_functions
        .invoke(&id, edge_req, vault_env)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({
        "status": resp.status,
        "content_type": resp.content_type,
        "body": String::from_utf8_lossy(&resp.body),
        "duration_us": resp.duration_us,
        "fuel_consumed": resp.fuel_consumed,
    })))
}

pub(crate) async fn http_edge_gateway(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let Some(spec) = svc.wasm_functions.get(&id) else {
        return api_err(StatusCode::NOT_FOUND, format!("edge function '{id}' not found"))
            .into_response();
    };
    if !spec.public_edge && svc.auth.authorize(&headers, Role::Viewer).is_err() {
        return api_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    }
    let vault_env = resolve_vault_bindings(&svc, &spec);
    let edge_req = EdgeRequest {
        method: method.as_str().to_string(),
        path: uri.path().to_string(),
        query: uri.query().unwrap_or("").to_string(),
        headers: BTreeMap::new(),
        body: body.into_bytes(),
    };
    match svc.wasm_functions.invoke(&id, edge_req, vault_env) {
        Ok(res) => {
            let status = StatusCode::from_u16(res.status).unwrap_or(StatusCode::OK);
            let mut resp = Response::new(Body::from(res.body));
            *resp.status_mut() = status;
            if let Ok(ct) = HeaderValue::from_str(&res.content_type) {
                resp.headers_mut().insert(CONTENT_TYPE, ct);
            }
            if let Ok(dur) = HeaderValue::from_str(&format!("{}us", res.duration_us)) {
                resp.headers_mut().insert(
                    axum::http::header::HeaderName::from_static("x-klyro-wasm-duration"),
                    dur,
                );
            }
            resp
        }
        Err(err) => api_err(StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}
