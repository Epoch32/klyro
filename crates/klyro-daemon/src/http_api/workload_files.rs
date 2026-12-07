use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use klyro_auth::Role;
use klyro_core::manifest::{MountMode, Workload};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path as StdPath, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_READ_BYTES: u64 = 1024 * 1024; // 1 MiB text editor cap

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileRootInfo {
    pub id: String,
    pub label: String,
    pub kind: String, // "rootfs" | "mount" | "logs"
    pub host_path: String,
    pub writable: bool,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileEntryInfo {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_epoch: u64,
    pub mode: String,
}

#[derive(Deserialize)]
pub(crate) struct FilePathQuery {
    pub root: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Deserialize)]
pub(crate) struct WriteFileBody {
    pub root: String,
    pub path: String,
    pub content: String,
}

#[derive(Deserialize)]
pub(crate) struct MkdirBody {
    pub root: String,
    pub path: String,
}

fn collect_workload_roots(svc: &ControlService, id: &str, wk: &Workload) -> Vec<FileRootInfo> {
    let mut roots = Vec::new();
    match wk {
        Workload::Lxc(lxc) => {
            let rootfs = svc.data_dir.join("lxc").join(id).join("rootfs");
            roots.push(FileRootInfo {
                id: "rootfs".into(),
                label: "LXC Root Filesystem (/)".into(),
                kind: "rootfs".into(),
                host_path: rootfs.display().to_string(),
                writable: true,
                exists: rootfs.is_dir(),
            });
            append_mount_roots(&mut roots, &lxc.mounts);
        }
        Workload::Vm(vm) => {
            append_mount_roots(&mut roots, &vm.mounts);
        }
        Workload::Oci(oci) => {
            append_mount_roots(&mut roots, &oci.mounts);
        }
        Workload::Kubernetes(_) => {}
    }

    let logs_dir = svc.data_dir.join("logs");
    roots.push(FileRootInfo {
        id: "logs".into(),
        label: "Host Workload Logs".into(),
        kind: "logs".into(),
        host_path: logs_dir.display().to_string(),
        writable: false,
        exists: logs_dir.is_dir(),
    });
    roots
}

fn append_mount_roots(
    roots: &mut Vec<FileRootInfo>,
    mounts: &klyro_core::types::MountMap<klyro_core::manifest::MountSpec>,
) {
    for (idx, (guest_path, spec)) in mounts.iter().enumerate() {
        let host_path = if let Some(offload_id) = spec.source.strip_prefix("offload.") {
            format!("/run/klyro/fuse/{offload_id}")
        } else if let Some(p) = spec.source.strip_prefix("host://") {
            p.to_string()
        } else if spec.source.starts_with('/') {
            spec.source.clone()
        } else {
            continue;
        };
        let p = StdPath::new(&host_path);
        roots.push(FileRootInfo {
            id: format!("mount:{idx}"),
            label: format!("Mount {}", guest_path.as_str()),
            kind: "mount".into(),
            host_path: host_path.clone(),
            writable: !matches!(spec.mode, MountMode::Ro),
            exists: p.is_dir(),
        });
    }
}

/// Resolves a relative path safely inside `root_dir`, blocking `..` traversal and symlink escapes.
pub(crate) fn resolve_safe_path(
    root_dir: &StdPath,
    rel: &str,
    allow_missing_leaf: bool,
) -> Result<(PathBuf, String), String> {
    if rel.contains('\0') {
        return Err("path contains NUL byte".into());
    }
    let canon_root = fs::canonicalize(root_dir)
        .map_err(|_| format!("root directory '{}' does not exist", root_dir.display()))?;

    let mut clean_parts: Vec<String> = Vec::new();
    for comp in StdPath::new(rel.trim().trim_start_matches('/')).components() {
        match comp {
            Component::CurDir | Component::RootDir => {}
            Component::Normal(s) => {
                let piece = s.to_string_lossy().to_string();
                if piece.contains('\0') {
                    return Err("invalid path segment".into());
                }
                clean_parts.push(piece);
            }
            Component::ParentDir | Component::Prefix(_) => {
                return Err("path traversal ('..') is not allowed".into());
            }
        }
    }

    let mut candidate = canon_root.clone();
    for part in &clean_parts {
        candidate.push(part);
    }

    let resolved = if candidate.exists() {
        let c = fs::canonicalize(&candidate).map_err(|e| format!("resolve path: {e}"))?;
        if !c.starts_with(&canon_root) {
            return Err("symlink escapes workload root directory".into());
        }
        c
    } else if allow_missing_leaf {
        let parent = candidate
            .parent()
            .ok_or_else(|| "invalid target path".to_string())?;
        let c_parent =
            fs::canonicalize(parent).map_err(|_| "parent directory does not exist".to_string())?;
        if !c_parent.starts_with(&canon_root) {
            return Err("parent directory escapes workload root".into());
        }
        let leaf = candidate
            .file_name()
            .ok_or_else(|| "filename is required".to_string())?;
        c_parent.join(leaf)
    } else {
        return Err("file or directory not found".into());
    };

    let norm_rel = clean_parts.join("/");
    Ok((resolved, norm_rel))
}

fn find_root(
    svc: &ControlService,
    id: &str,
    root_id: &str,
    require_write: bool,
) -> Result<FileRootInfo, ApiErr> {
    let st = svc.raft.state();
    let wk = st
        .workloads
        .get(id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let root = collect_workload_roots(svc, id, wk)
        .into_iter()
        .find(|r| r.id == root_id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("file root '{root_id}' not found")))?;
    if require_write && !root.writable {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            format!("root '{}' is read-only", root.label),
        ));
    }
    Ok(root)
}

pub(crate) async fn http_workload_file_roots(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let st = svc.raft.state();
    let wk = st
        .workloads
        .get(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let roots = collect_workload_roots(&svc, &id, wk);
    Ok(Json(serde_json::json!({ "roots": roots })))
}

pub(crate) async fn http_list_workload_files(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &q.root, false)?;
    let (target, norm_rel) = resolve_safe_path(StdPath::new(&root.host_path), &q.path, false)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if !target.is_dir() {
        return Err(api_err(StatusCode::BAD_REQUEST, "path is not a directory"));
    }

    let mut entries = Vec::new();
    let rd = fs::read_dir(&target)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("read dir: {e}")))?;
    for item in rd.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        let sym_meta = item.metadata();
        let lmeta = fs::symlink_metadata(item.path()).ok();
        let is_symlink = lmeta
            .as_ref()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let meta = sym_meta.ok().or(lmeta);
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified_epoch = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            meta.as_ref()
                .map(|m| format!("{:04o}", m.permissions().mode() & 0o7777))
                .unwrap_or_else(|| "----".into())
        };
        #[cfg(not(unix))]
        let mode = "----".to_string();

        let entry_path = if norm_rel.is_empty() {
            name.clone()
        } else {
            format!("{norm_rel}/{name}")
        };
        entries.push(FileEntryInfo {
            name,
            path: entry_path,
            is_dir,
            is_symlink,
            size,
            modified_epoch,
            mode,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    Ok(Json(serde_json::json!({
        "root": root,
        "path": norm_rel,
        "entries": entries,
    })))
}

pub(crate) async fn http_read_workload_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &q.root, false)?;
    let (target, norm_rel) = resolve_safe_path(StdPath::new(&root.host_path), &q.path, false)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if target.is_dir() {
        return Err(api_err(StatusCode::BAD_REQUEST, "cannot open directory as file"));
    }
    let meta = fs::metadata(&target)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, format!("stat failed: {e}")))?;
    if meta.len() > MAX_READ_BYTES {
        return Err(api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file exceeds 1 MiB editor limit — use Download instead",
        ));
    }
    let bytes = fs::read(&target)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("read failed: {e}")))?;
    let content = String::from_utf8(bytes).map_err(|_| {
        api_err(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "binary file cannot be edited as text — use Download instead",
        )
    })?;
    Ok(Json(serde_json::json!({
        "path": norm_rel,
        "size": meta.len(),
        "writable": root.writable,
        "content": content,
    })))
}

pub(crate) async fn http_write_workload_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<WriteFileBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &body.root, true)?;
    let (target, norm_rel) = resolve_safe_path(StdPath::new(&root.host_path), &body.path, true)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if norm_rel.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "file path is required"));
    }
    fs::write(&target, body.content.as_bytes())
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("write failed: {e}")))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "path": norm_rel,
        "size": body.content.len(),
    })))
}

pub(crate) async fn http_mkdir_workload_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<MkdirBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &body.root, true)?;
    let (target, norm_rel) = resolve_safe_path(StdPath::new(&root.host_path), &body.path, true)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if norm_rel.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "folder name is required"));
    }
    fs::create_dir(&target)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("mkdir failed: {e}")))?;
    Ok(Json(serde_json::json!({ "ok": true, "path": norm_rel })))
}

pub(crate) async fn http_delete_workload_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &q.root, true)?;
    let (target, norm_rel) = resolve_safe_path(StdPath::new(&root.host_path), &q.path, false)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if norm_rel.is_empty() {
        return Err(api_err(StatusCode::FORBIDDEN, "cannot delete root directory"));
    }
    if target.is_dir() {
        fs::remove_dir_all(&target)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("delete dir: {e}")))?;
    } else {
        fs::remove_file(&target)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("delete file: {e}")))?;
    }
    Ok(Json(serde_json::json!({ "ok": true, "deleted": norm_rel })))
}

pub(crate) async fn http_download_workload_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &q.root, false)?;
    let (target, _) = resolve_safe_path(StdPath::new(&root.host_path), &q.path, false)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if target.is_dir() {
        return Err(api_err(StatusCode::BAD_REQUEST, "cannot download a directory"));
    }
    let bytes = tokio::fs::read(&target)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("read failed: {e}")))?;
    let fname = target
        .file_name()
        .map(|s| s.to_string_lossy().replace('"', "_"))
        .unwrap_or_else(|| "download".into());
    let mut resp = Response::new(Body::from(bytes));
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{fname}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, disp);
    }
    Ok(resp.into_response())
}

pub(crate) async fn http_upload_workload_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<FilePathQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let root = find_root(&svc, &id, &q.root, true)?;
    let (target, norm_rel) = resolve_safe_path(StdPath::new(&root.host_path), &q.path, true)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if norm_rel.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "upload target path is required"));
    }
    tokio::fs::write(&target, &body)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("upload failed: {e}")))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "path": norm_rel,
        "size": body.len(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_path_traversal_and_resolves_nested_files() {
        let dir = std::env::temp_dir().join(format!("klyro-wkfiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("etc")).unwrap();
        fs::write(dir.join("etc/test.conf"), "hello").unwrap();

        let (p, norm) = resolve_safe_path(&dir, "/etc/test.conf", false).unwrap();
        assert_eq!(norm, "etc/test.conf");
        assert!(p.ends_with("etc/test.conf"));

        assert!(resolve_safe_path(&dir, "../../etc/passwd", false).is_err());
        assert!(resolve_safe_path(&dir, "etc/../../passwd", true).is_err());

        let (new_p, new_norm) = resolve_safe_path(&dir, "etc/new.conf", true).unwrap();
        assert_eq!(new_norm, "etc/new.conf");
        assert!(new_p.ends_with("etc/new.conf"));
        let _ = fs::remove_dir_all(&dir);
    }
}
