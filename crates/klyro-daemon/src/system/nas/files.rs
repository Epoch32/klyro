use super::mergerfs::load_mergerfs_specs;
use super::shares::load_shares;
use crate::system::{now_unix_ms, probe_storage_pools};
use klyro_vault::{SealedSecret, Vault};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct NasFileRoot {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NasFileEntry {
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub mode_octal: String,
    pub mime: String,
    pub is_archive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedLinkClaims {
    pub root_id: String,
    pub rel_path: String,
    pub expires_ms: u64,
}

const LINK_AAD: &str = "nas/signed-download-link";

pub fn discover_nas_roots(data_dir: &Path) -> Vec<NasFileRoot> {
    let mut roots = Vec::new();
    let mut seen_paths = HashSet::new();

    for share in load_shares(data_dir) {
        if Path::new(&share.path).is_dir() && seen_paths.insert(share.path.clone()) {
            roots.push(NasFileRoot {
                id: format!("share:{}", share.id),
                label: format!("Share: {}", share.name),
                kind: "share".into(),
                path: share.path,
            });
        }
    }

    for pool in load_mergerfs_specs(data_dir) {
        if Path::new(&pool.mountpoint).is_dir() && seen_paths.insert(pool.mountpoint.clone()) {
            roots.push(NasFileRoot {
                id: format!("mfs:{}", pool.id),
                label: format!("Pool: {}", pool.name),
                kind: "mergerfs".into(),
                path: pool.mountpoint,
            });
        }
    }

    for fs in probe_storage_pools() {
        let mp = fs.mountpoint;
        let is_user_mount = mp.starts_with("/mnt/")
            || mp.starts_with("/srv/")
            || fs.fstype == "zfs"
            || fs.fstype == "fuse.mergerfs";
        if is_user_mount && Path::new(&mp).is_dir() && seen_paths.insert(mp.clone()) {
            let slug = mp
                .trim_start_matches('/')
                .replace('/', "_");
            roots.push(NasFileRoot {
                id: format!("fs:{slug}"),
                label: format!("{mp} ({})", fs.fstype),
                kind: fs.fstype,
                path: mp,
            });
        }
    }

    let images_dir = data_dir.join("images");
    if images_dir.is_dir() {
        let p = images_dir.to_string_lossy().to_string();
        if seen_paths.insert(p.clone()) {
            roots.push(NasFileRoot {
                id: "klyro:images".into(),
                label: "Klyro Image Store".into(),
                kind: "images".into(),
                path: p,
            });
        }
    }

    let shares_base = data_dir.join("shares");
    let _ = std::fs::create_dir_all(&shares_base);
    let sb = shares_base.to_string_lossy().to_string();
    if seen_paths.insert(sb.clone()) {
        roots.push(NasFileRoot {
            id: "klyro:shares".into(),
            label: "Klyro Local Shares".into(),
            kind: "local".into(),
            path: sb,
        });
    }

    roots
}

pub fn find_root_path(data_dir: &Path, root_id: &str) -> Result<PathBuf, String> {
    discover_nas_roots(data_dir)
        .into_iter()
        .find(|r| r.id == root_id)
        .map(|r| PathBuf::from(r.path))
        .ok_or_else(|| format!("storage root '{root_id}' not found"))
}

pub fn resolve_safe_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let canon_root = std::fs::canonicalize(root)
        .map_err(|e| format!("root '{}' unavailable: {e}", root.display()))?;
    let clean = rel.trim().trim_start_matches('/');
    let mut joined = canon_root.clone();
    for comp in Path::new(clean).components() {
        match comp {
            Component::Normal(seg) => joined.push(seg),
            Component::CurDir => {}
            _ => return Err("path traversal is not allowed".into()),
        }
    }
    if joined.exists() {
        let canon_target = std::fs::canonicalize(&joined).map_err(|e| e.to_string())?;
        if !canon_target.starts_with(&canon_root) {
            return Err("symlink escapes storage root".into());
        }
        Ok(canon_target)
    } else {
        // Verify nearest existing ancestor stays inside root
        let mut anc = joined.parent();
        while let Some(p) = anc {
            if p.exists() {
                let cp = std::fs::canonicalize(p).map_err(|e| e.to_string())?;
                if !cp.starts_with(&canon_root) {
                    return Err("target path escapes storage root".into());
                }
                break;
            }
            anc = p.parent();
        }
        Ok(joined)
    }
}

pub fn guess_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("txt" | "log" | "md" | "conf" | "cfg" | "ini" | "toml" | "yaml" | "yml" | "env") => {
            "text/plain; charset=utf-8"
        }
        Some("json") => "application/json; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "ts" | "tsx" | "jsx" | "rs" | "py" | "sh") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("gz" | "tgz") => "application/gzip",
        _ => "application/octet-stream",
    }
}

pub fn is_archive_name(name: &str) -> bool {
    let lc = name.to_ascii_lowercase();
    lc.ends_with(".zip")
        || lc.ends_with(".tar")
        || lc.ends_with(".tar.gz")
        || lc.ends_with(".tgz")
        || lc.ends_with(".tar.xz")
        || lc.ends_with(".tar.bz2")
}

#[cfg(unix)]
fn format_mode(meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    format!("{:04o}", meta.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn format_mode(_meta: &std::fs::Metadata) -> String {
    "0644".into()
}

pub fn list_directory(root: &Path, rel: &str) -> Result<Vec<NasFileEntry>, String> {
    let target = resolve_safe_path(root, rel)?;
    if !target.is_dir() {
        return Err("target path is not a directory".into());
    }
    let prefix = rel.trim().trim_matches('/');
    let mut entries = Vec::new();
    let rd = std::fs::read_dir(&target).map_err(|e| format!("read_dir failed: {e}"))?;
    for item in rd.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let rel_path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let mime = if is_dir {
            "inode/directory".to_string()
        } else {
            guess_mime(&item.path()).to_string()
        };
        entries.push(NasFileEntry {
            is_archive: !is_dir && is_archive_name(&name),
            name,
            rel_path,
            is_dir,
            size_bytes: if is_dir { 0 } else { meta.len() },
            modified_ms,
            mode_octal: format_mode(&meta),
            mime,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    Ok(entries)
}

pub async fn extract_archive_safe(root: &Path, archive_rel: &str, dest_rel: &str) -> Result<String, String> {
    let archive = resolve_safe_path(root, archive_rel)?;
    if !archive.is_file() {
        return Err("archive file not found".into());
    }
    let dest = resolve_safe_path(root, dest_rel)?;
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let lc = archive.to_string_lossy().to_ascii_lowercase();
    let out = if lc.ends_with(".zip") {
        Command::new("unzip")
            .args(["-o", "-q"])
            .arg(&archive)
            .arg("-d")
            .arg(&dest)
            .output()
            .await
            .map_err(|e| format!("unzip failed: {e}"))?
    } else {
        Command::new("tar")
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&dest)
            .output()
            .await
            .map_err(|e| format!("tar failed: {e}"))?
    };
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Extracted '{}' into '{}'", archive_rel, dest_rel))
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    #[allow(clippy::manual_is_multiple_of)]
    if s.len() % 2 != 0 {
        return Err("invalid token length".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| "invalid hex token".into()))
        .collect()
}

pub fn create_signed_download_token(
    vault: &Vault,
    root_id: &str,
    rel_path: &str,
    ttl_seconds: u64,
) -> Result<(String, u64), String> {
    let clamped_ttl = ttl_seconds.clamp(60, 7 * 24 * 3600);
    let expires_ms = now_unix_ms().saturating_add(clamped_ttl * 1000);
    let claims = SignedLinkClaims {
        root_id: root_id.to_string(),
        rel_path: rel_path.to_string(),
        expires_ms,
    };
    let payload = serde_json::to_vec(&claims).map_err(|e| e.to_string())?;
    let sealed = vault
        .seal(LINK_AAD, &payload)
        .map_err(|e| format!("failed to seal download token: {e}"))?;
    let wrapped = serde_json::to_vec(&sealed).map_err(|e| e.to_string())?;
    Ok((hex_encode(&wrapped), expires_ms))
}

pub fn verify_signed_download_token(vault: &Vault, token: &str) -> Result<SignedLinkClaims, String> {
    let raw = hex_decode(token.trim())?;
    let sealed: SealedSecret =
        serde_json::from_slice(&raw).map_err(|_| "malformed download token".to_string())?;
    let plain = vault
        .unseal(LINK_AAD, &sealed)
        .map_err(|_| "invalid or tampered download link".to_string())?;
    let claims: SignedLinkClaims =
        serde_json::from_slice(&plain).map_err(|_| "corrupt download link claims".to_string())?;
    if now_unix_ms() > claims.expires_ms {
        return Err("download link has expired".into());
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_vault::MasterKey;

    #[test]
    fn guards_path_traversal_and_signs_download_links() {
        let dir = std::env::temp_dir().join(format!("klyro-nas-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/hello.txt"), "hi").unwrap();

        assert!(resolve_safe_path(&dir, "../etc/passwd").is_err());
        let ok = resolve_safe_path(&dir, "sub/hello.txt").unwrap();
        assert!(ok.ends_with("sub/hello.txt"));

        let list = list_directory(&dir, "").unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].is_dir);

        let vault = Vault::new(MasterKey::generate());
        let (tok, exp) = create_signed_download_token(&vault, "share:docs", "sub/hello.txt", 3600).unwrap();
        assert!(exp > now_unix_ms());
        let claims = verify_signed_download_token(&vault, &tok).unwrap();
        assert_eq!(claims.root_id, "share:docs");
        assert_eq!(claims.rel_path, "sub/hello.txt");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
