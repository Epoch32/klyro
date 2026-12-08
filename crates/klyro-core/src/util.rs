use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// System configuration files included in Reincarnation backup/restore bundles,
/// paired with whether each file contains secrets (requiring `0600` permissions).
pub const REINCARNATION_SYSTEM_PATHS: &[(&str, bool)] = &[
    ("/etc/caddy/Caddyfile", false),
    ("/etc/caddy/conf.d/klyro-routes.caddy", false),
    ("/etc/authelia/configuration.yml", true),
    ("/etc/authelia/users_database.yml", true),
    ("/etc/klyro/oidc.env", true),
    ("/etc/lldap/lldap_config.toml", true),
];

/// Encodes raw bytes as lowercase hexadecimal without intermediate per-byte allocations.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Decodes a hexadecimal string (leading/trailing whitespace trimmed).
pub fn hex_decode(raw: &str) -> Result<Vec<u8>, &'static str> {
    let s = raw.trim();
    let chunks = s.as_bytes().chunks_exact(2);
    if !chunks.remainder().is_empty() {
        return Err("odd hex length");
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for chunk in chunks {
        let pair = std::str::from_utf8(chunk).map_err(|_| "invalid utf8 hex")?;
        let byte = u8::from_str_radix(pair, 16).map_err(|_| "invalid hex byte")?;
        out.push(byte);
    }
    Ok(out)
}

/// Percent-encodes a query component (RFC 3986 unreserved characters kept literal).
pub fn url_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Writes `bytes` to `path` atomically via a sibling `.tmp` file and `rename`,
/// optionally applying Unix file permissions (`mode`) before renaming into place.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);
    fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(m))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    fs::rename(&tmp, path)
}

/// Loads a JSON file into `T`, returning `T::default()` if missing or unparseable.
pub fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Serializes `value` as pretty JSON and writes it atomically to `path`.
pub fn save_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
    mode: Option<u32>,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    write_atomic(path, json.as_bytes(), mode).map_err(|e| e.to_string())
}

/// Reads at most the trailing `max_bytes` of `path` as lossy UTF-8, dropping any leading
/// partial line if the file exceeded `max_bytes`.
pub fn read_tail_string(path: &Path, max_bytes: u64) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let truncated = len > max_bytes;
    if truncated {
        f.seek(SeekFrom::Start(len - max_bytes)).ok()?;
    }
    let mut buf = Vec::with_capacity(len.min(max_bytes) as usize);
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    if truncated
        && let Some(idx) = text.find('\n')
    {
        return Some(text[idx + 1..].to_string());
    }
    Some(text.into_owned())
}

/// Controls how [`resolve_safe_path`] handles paths whose leaf does not yet exist on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingPathPolicy {
    /// Reject missing paths (`not found`).
    RequireExists,
    /// Allow a missing leaf only when its immediate parent directory already exists inside root.
    RequireParentExists,
    /// Allow missing intermediate directories as long as the nearest existing ancestor is inside root.
    AllowMissingAncestors,
}

/// Resolves `rel` safely inside `root`, rejecting NUL bytes, traversal (`..`), and symlink escapes.
/// Returns `(resolved_host_path, normalized_relative_path)`.
pub fn resolve_safe_path(
    root: &Path,
    rel: &str,
    policy: MissingPathPolicy,
) -> Result<(PathBuf, String), String> {
    if rel.contains('\0') {
        return Err("path contains NUL byte".into());
    }
    let canon_root = fs::canonicalize(root)
        .map_err(|e| format!("root directory '{}' unavailable: {e}", root.display()))?;

    let mut clean_parts: Vec<String> = Vec::new();
    let mut candidate = canon_root.clone();
    for comp in Path::new(rel.trim().trim_start_matches('/')).components() {
        match comp {
            Component::CurDir | Component::RootDir => {}
            Component::Normal(seg) => {
                let piece = seg.to_string_lossy();
                if piece.contains('\0') {
                    return Err("invalid path segment".into());
                }
                clean_parts.push(piece.into_owned());
                candidate.push(seg);
            }
            Component::ParentDir | Component::Prefix(_) => {
                return Err("path traversal ('..') is not allowed".into());
            }
        }
    }

    let resolved = if candidate.symlink_metadata().is_ok() {
        let canon = fs::canonicalize(&candidate).map_err(|e| format!("resolve path: {e}"))?;
        if !canon.starts_with(&canon_root) {
            return Err("symlink escapes root directory".into());
        }
        canon
    } else {
        match policy {
            MissingPathPolicy::RequireExists => {
                return Err("file or directory not found".into());
            }
            MissingPathPolicy::RequireParentExists => {
                let parent = candidate
                    .parent()
                    .ok_or_else(|| "invalid target path".to_string())?;
                let c_parent = fs::canonicalize(parent)
                    .map_err(|_| "parent directory does not exist".to_string())?;
                if !c_parent.starts_with(&canon_root) {
                    return Err("parent directory escapes root directory".into());
                }
                let leaf = candidate
                    .file_name()
                    .ok_or_else(|| "filename is required".to_string())?;
                c_parent.join(leaf)
            }
            MissingPathPolicy::AllowMissingAncestors => {
                let mut tail = Vec::new();
                let mut cur = candidate.as_path();
                let canon_anc = loop {
                    if cur.exists() {
                        let cp = fs::canonicalize(cur).map_err(|e| format!("resolve path: {e}"))?;
                        if !cp.starts_with(&canon_root) {
                            return Err("target path escapes root directory".into());
                        }
                        break cp;
                    }
                    let Some(name) = cur.file_name() else {
                        return Err("target path escapes root directory".into());
                    };
                    tail.push(name.to_os_string());
                    let Some(parent) = cur.parent() else {
                        return Err("target path escapes root directory".into());
                    };
                    cur = parent;
                };
                let mut out = canon_anc;
                for seg in tail.into_iter().rev() {
                    out.push(seg);
                }
                out
            }
        }
    };

    Ok((resolved, clean_parts.join("/")))
}

/// Resolves a workload mount source URI (`offload.<id>`, `host://<path>`, `zfs://<dataset>`)
/// to its host filesystem path, or `None` when the scheme is unrecognized.
pub fn resolve_host_mount_source(source: &str, fuse_mount_root: &Path) -> Option<String> {
    if let Some(offload_id) = source.strip_prefix("offload.") {
        return Some(fuse_mount_root.join(offload_id).display().to_string());
    }
    if let Some(host_path) = source.strip_prefix("host://") {
        return Some(host_path.to_string());
    }
    if let Some(dataset) = source.strip_prefix("zfs://") {
        return Some(format!("/{dataset}"));
    }
    None
}

/// Strips ANSI CSI escape sequences and carriage returns from console/tool output.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_and_errors() {
        let raw = b"\x00\x0f\xab\xff";
        let enc = hex_encode(raw);
        assert_eq!(enc, "000fabff");
        assert_eq!(hex_decode(&enc).unwrap(), raw);
        assert!(hex_decode("abc").is_err());
        assert!(hex_decode("zz").is_err());
    }

    #[test]
    fn url_encode_escapes_reserved_bytes() {
        assert_eq!(url_encode("hello world/1"), "hello%20world%2F1");
        assert_eq!(url_encode("a-b_c.d~1"), "a-b_c.d~1");
    }
}
