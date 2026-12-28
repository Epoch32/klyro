use crate::service::ControlService;
use crate::system::nas::shares::load_shares;
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use dav_server::DavHandler;
use dav_server::localfs::LocalFs;
use dav_server::memls::MemLs;

pub(crate) fn webdav_router() -> Router<ControlService> {
    Router::new()
        .route("/webdav/{share_id}", any(http_webdav_root))
        .route("/webdav/{share_id}/{*rel}", any(http_webdav_path))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
}

async fn http_webdav_root(
    State(svc): State<ControlService>,
    Path(share_id): Path<String>,
    req: Request,
) -> Response {
    handle_webdav(svc, share_id, req).await
}

async fn http_webdav_path(
    State(svc): State<ControlService>,
    Path((share_id, _rel)): Path<(String, String)>,
    req: Request,
) -> Response {
    handle_webdav(svc, share_id, req).await
}

async fn handle_webdav(svc: ControlService, share_id: String, req: Request) -> Response {
    let is_write = !matches!(req.method().as_str(), "OPTIONS" | "GET" | "HEAD" | "PROPFIND");
    let perm = if is_write {
        "storage:manage"
    } else {
        "storage:read"
    };
    if let Err((status, body)) = super::authorize_permission(
        &svc,
        req.headers(),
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

    let handler = DavHandler::builder()
        .filesystem(LocalFs::new(&share.path, false, false, false))
        .locksystem(MemLs::new())
        .strip_prefix(format!("/webdav/{share_id}"))
        .build_handler();

    let resp = handler.handle(req).await;
    let (parts, body) = resp.into_parts();
    Response::from_parts(parts, Body::new(body))
}
