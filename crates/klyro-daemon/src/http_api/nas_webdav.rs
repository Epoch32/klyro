use crate::service::ControlService;
use crate::system::nas::shares::load_shares;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::header::{ALLOW, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use klyro_core::util::MissingPathPolicy;
use std::path::{Path as StdPath, PathBuf};

pub(crate) fn webdav_router() -> Router<ControlService> {
    Router::new()
        .route("/webdav/{share_id}", any(http_webdav_root))
        .route("/webdav/{share_id}/{*rel}", any(http_webdav_path))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
}

async fn http_webdav_root(
    State(svc): State<ControlService>,
    Path(share_id): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    handle_webdav(svc, share_id, String::new(), method, headers, body).await
}

async fn http_webdav_path(
    State(svc): State<ControlService>,
    Path((share_id, rel)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    handle_webdav(svc, share_id, rel, method, headers, body).await
}

fn safe_join(base: &StdPath, rel: &str) -> Result<PathBuf, StatusCode> {
    klyro_core::util::resolve_safe_path(base, rel, MissingPathPolicy::AllowMissingAncestors)
        .map(|(resolved, _)| resolved)
        .map_err(|_| StatusCode::BAD_REQUEST)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_propfind_item(href: &str, is_dir: bool, size: u64) -> String {
    let res_type = if is_dir {
        "<D:resourcetype><D:collection/></D:resourcetype>"
    } else {
        "<D:resourcetype/>"
    };
    let len = if is_dir {
        String::new()
    } else {
        format!("<D:getcontentlength>{size}</D:getcontentlength>")
    };
    format!(
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>{res_type}{len}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        xml_escape(href)
    )
}

async fn handle_webdav(
    svc: ControlService,
    share_id: String,
    rel: String,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let is_write = !matches!(method.as_str(), "OPTIONS" | "GET" | "HEAD" | "PROPFIND");
    let perm = if is_write {
        "storage:manage"
    } else {
        "storage:read"
    };
    if let Err((status, body)) = super::authorize_permission(
        &svc,
        &headers,
        perm,
        klyro_rbac::ResourceKind::Storage,
        Some(&share_id),
        false,
    ) {
        if status == StatusCode::UNAUTHORIZED {
            return (
                StatusCode::UNAUTHORIZED,
                [("WWW-Authenticate", "Bearer realm=\"Klyro WebDAV\"")],
                "Unauthorized",
            )
                .into_response();
        }
        return (status, body).into_response();
    }

    let Some(share) = load_shares(&svc.data_dir)
        .into_iter()
        .find(|s| s.id == share_id && s.enabled && s.webdav_enabled)
    else {
        return (StatusCode::NOT_FOUND, "WebDAV share not found").into_response();
    };

    if is_write && share.webdav_read_only {
        return (StatusCode::FORBIDDEN, "WebDAV share is read-only").into_response();
    }

    let base = PathBuf::from(&share.path);
    let target = match safe_join(&base, &rel) {
        Ok(p) => p,
        Err(code) => return code.into_response(),
    };

    match method.as_str() {
        "OPTIONS" => {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::OK;
            resp.headers_mut().insert("DAV", HeaderValue::from_static("1, 2"));
            resp.headers_mut().insert(
                ALLOW,
                HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, DELETE, MKCOL, PROPFIND, MOVE"),
            );
            resp
        }
        "PROPFIND" => {
            let Ok(meta) = tokio::fs::metadata(&target).await else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let depth = headers
                .get("depth")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("1");
            let base_href = if rel.is_empty() {
                format!("/webdav/{share_id}/")
            } else if meta.is_dir() {
                format!("/webdav/{share_id}/{}/", rel.trim_end_matches('/'))
            } else {
                format!("/webdav/{share_id}/{}", rel.trim_end_matches('/'))
            };

            let mut items = vec![render_propfind_item(&base_href, meta.is_dir(), meta.len())];
            if meta.is_dir() && depth != "0"
                && let Ok(mut rd) = tokio::fs::read_dir(&target).await
            {
                while let Ok(Some(ent)) = rd.next_entry().await {
                    if let Ok(em) = ent.metadata().await {
                        let name = ent.file_name().to_string_lossy().to_string();
                        let child_href = if em.is_dir() {
                            format!("{base_href}{name}/")
                        } else {
                            format!("{base_href}{name}")
                        };
                        items.push(render_propfind_item(&child_href, em.is_dir(), em.len()));
                    }
                }
            }
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
                items.join("")
            );
            let mut resp = Response::new(Body::from(xml));
            *resp.status_mut() = StatusCode::MULTI_STATUS;
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/xml; charset=utf-8"),
            );
            resp
        }
        "GET" | "HEAD" => {
            let Ok(meta) = tokio::fs::metadata(&target).await else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if meta.is_dir() {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            if method == Method::HEAD {
                let mut resp = Response::new(Body::empty());
                if let Ok(hv) = HeaderValue::from_str(&meta.len().to_string()) {
                    resp.headers_mut().insert(CONTENT_LENGTH, hv);
                }
                return resp;
            }
            match super::stream_file_body(&target).await {
                Ok((stream_body, len)) => {
                    let mut resp = Response::new(stream_body);
                    resp.headers_mut()
                        .insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
                    if let Some(len) = len
                        && let Ok(hv) = HeaderValue::from_str(&len.to_string())
                    {
                        resp.headers_mut().insert(CONTENT_LENGTH, hv);
                    }
                    resp
                }
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
        "PUT" => {
            if let Some(parent) = target.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            let existed = target.exists();
            match tokio::fs::write(&target, &body).await {
                Ok(()) => if existed {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::CREATED
                }
                .into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
        "MKCOL" => match tokio::fs::create_dir(&target).await {
            Ok(()) => StatusCode::CREATED.into_response(),
            Err(_) => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        },
        "DELETE" => {
            let res = if target.is_dir() {
                tokio::fs::remove_dir_all(&target).await
            } else {
                tokio::fs::remove_file(&target).await
            };
            match res {
                Ok(()) => StatusCode::NO_CONTENT.into_response(),
                Err(_) => StatusCode::NOT_FOUND.into_response(),
            }
        }
        "MOVE" => {
            let Some(dest_hdr) = headers.get("destination").and_then(|v| v.to_str().ok()) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let prefix = format!("/webdav/{share_id}/");
            let Some(idx) = dest_hdr.find(&prefix) else {
                return StatusCode::FORBIDDEN.into_response();
            };
            let dest_rel = &dest_hdr[idx + prefix.len()..];
            let Ok(dest_path) = safe_join(&base, dest_rel) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            match tokio::fs::rename(&target, &dest_path).await {
                Ok(()) => StatusCode::CREATED.into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}
