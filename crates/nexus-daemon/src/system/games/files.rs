//! Safe log tailing and config file inspection/editing inside a game server's data directory.

use super::{EditableFileEntry, server_dir};
use std::fs;
use std::path::{Component, Path, PathBuf};

const MAX_EDITABLE_BYTES: u64 = 1024 * 1024; // 1 MiB

fn is_editable_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "ini" | "cfg" | "xml" | "json" | "txt" | "yaml" | "yml" | "toml" | "properties" | "env" | "sh"
    )
}

fn sanitize_rel_path(rel: &str) -> Result<PathBuf, String> {
    let clean = rel.trim().trim_start_matches('/');
    if clean.is_empty() {
        return Err("file path is required".into());
    }
    let pb = PathBuf::from(clean);
    for comp in pb.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err("invalid path component".into()),
        }
    }
    Ok(pb)
}

fn walk_editable(root: &Path, dir: &Path, depth: usize, out: &mut Vec<EditableFileEntry>) {
    if depth > 4 || out.len() >= 120 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            // Skip huge Steam depot/binary cache dirs
            if matches!(
                name.as_str(),
                "steamapps" | "package" | "steamcmd" | "Binaries" | "Content" | "Engine" | ".steam"
            ) {
                continue;
            }
            walk_editable(root, &path, depth + 1, out);
        } else if meta.is_file() && meta.len() <= MAX_EDITABLE_BYTES && is_editable_ext(&path) {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = rel.to_string_lossy().to_string();
                if rel_str == "server.env" {
                    continue;
                }
                out.push(EditableFileEntry {
                    rel_path: rel_str,
                    size_bytes: meta.len(),
                });
            }
        }
    }
}

pub fn list_editable_files(data_dir: &Path, id: &str) -> Vec<EditableFileEntry> {
    let root = server_dir(data_dir, id);
    let mut out = Vec::new();
    walk_editable(&root, &root, 0, &mut out);
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

pub fn read_editable_file(data_dir: &Path, id: &str, rel_path: &str) -> Result<String, String> {
    let rel = sanitize_rel_path(rel_path)?;
    if rel == Path::new("server.env") {
        return Err("edit environment variables via the Settings tab".into());
    }
    let root = server_dir(data_dir, id);
    let root_canon = fs::canonicalize(&root).map_err(|_| "server directory not found".to_string())?;
    let target = fs::canonicalize(root.join(&rel)).map_err(|_| "config file not found".to_string())?;
    if !target.starts_with(&root_canon) {
        return Err("path escapes server directory".into());
    }
    let meta = fs::metadata(&target).map_err(|e| e.to_string())?;
    if meta.len() > MAX_EDITABLE_BYTES {
        return Err("file exceeds 1 MiB editor limit".into());
    }
    fs::read_to_string(&target).map_err(|e| format!("failed to read file as UTF-8: {e}"))
}

pub fn write_editable_file(
    data_dir: &Path,
    id: &str,
    rel_path: &str,
    content: &str,
) -> Result<(), String> {
    let rel = sanitize_rel_path(rel_path)?;
    if rel == Path::new("server.env") {
        return Err("edit environment variables via the Settings tab".into());
    }
    if content.len() as u64 > MAX_EDITABLE_BYTES {
        return Err("file exceeds 1 MiB editor limit".into());
    }
    let root = server_dir(data_dir, id);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let root_canon = fs::canonicalize(&root).map_err(|e| e.to_string())?;
    let dest = root.join(&rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let parent_canon = fs::canonicalize(parent).map_err(|e| e.to_string())?;
        if !parent_canon.starts_with(&root_canon) {
            return Err("path escapes server directory".into());
        }
    }
    let tmp = dest.with_extension("nexus-tmp");
    fs::write(&tmp, content).map_err(|e| format!("write config file: {e}"))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("commit config file: {e}"))?;
    Ok(())
}

pub fn tail_server_logs(data_dir: &Path, id: &str, max_lines: usize) -> String {
    let path = server_dir(data_dir, id).join("server.log");
    let Ok(raw) = fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = raw.lines().collect();
    let keep = max_lines.clamp(10, 1000);
    let start = lines.len().saturating_sub(keep);
    lines[start..].join("\n")
}
