//! Safe log tailing and config file inspection/editing inside a game server's data directory.

use super::{EditableFileEntry, SteamProgress, server_dir};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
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
    let tmp = dest.with_extension("klyro-tmp");
    fs::write(&tmp, content).map_err(|e| format!("write config file: {e}"))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("commit config file: {e}"))?;
    Ok(())
}

fn strip_ansi(input: &str) -> String {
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

fn read_log_tail_bytes(path: &Path, max_bytes: u64) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len > max_bytes {
        let _ = f.seek(SeekFrom::Start(len - max_bytes));
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn friendly_steam_phase(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("downloading") {
        "Downloading".into()
    } else if lower.contains("verifying") {
        "Verifying".into()
    } else if lower.contains("preallocating") {
        "Preallocating".into()
    } else if lower.contains("committing") {
        "Committing".into()
    } else if lower.contains("reconfiguring") {
        "Reconfiguring".into()
    } else if lower.is_empty() {
        "Updating".into()
    } else {
        let mut chars = lower.chars();
        match chars.next() {
            Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
            None => "Updating".into(),
        }
    }
}

/// Parses universal SteamCMD `Update state (0x..) <phase>, progress: <pct> (<done> / <total>)`
/// lines from the tail of `server.log`. Returns `None` once SteamCMD reports completion or error.
pub fn parse_steam_progress_str(raw: &str) -> Option<SteamProgress> {
    let clean = strip_ansi(raw);
    for line in clean.lines().rev() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("Success! App ")
            || t.contains("fully installed.")
            || t.contains("already up to date")
            || t.starts_with("ERROR! Failed to install app")
            || t.starts_with("[klyro] SteamCMD install complete")
        {
            return None;
        }
        // e.g. `Update state (0x61) downloading, progress: 0.95 (673737713 / 71088487154)`
        if let Some(rest) = t.strip_prefix("Update state (")
            && let Some((_, after_hex)) = rest.split_once(')')
            && let Some((phase_raw, prog_part)) = after_hex.split_once(", progress:")
        {
            let prog = prog_part.trim();
            let (pct_str, parens) = prog.split_once('(').unwrap_or((prog, ""));
            let percent = pct_str.trim().parse::<f64>().unwrap_or(0.0).clamp(0.0, 100.0);
            let inner = parens.trim_end_matches(')').trim();
            let (bytes_done, bytes_total) = inner
                .split_once('/')
                .map(|(a, b)| {
                    (
                        a.trim().parse::<u64>().unwrap_or(0),
                        b.trim().parse::<u64>().unwrap_or(0),
                    )
                })
                .unwrap_or((0, 0));
            return Some(SteamProgress {
                phase: friendly_steam_phase(phase_raw),
                percent,
                bytes_done,
                bytes_total,
            });
        }
    }
    None
}

pub fn parse_steam_progress_from_log(data_dir: &Path, id: &str) -> Option<SteamProgress> {
    let path = server_dir(data_dir, id).join("server.log");
    let tail = read_log_tail_bytes(&path, 16 * 1024)?;
    parse_steam_progress_str(&tail)
}

pub fn tail_server_logs(data_dir: &Path, id: &str, max_lines: usize) -> String {
    let path = server_dir(data_dir, id).join("server.log");
    let Some(raw) = read_log_tail_bytes(&path, 256 * 1024) else {
        return String::new();
    };
    let lines: Vec<&str> = raw.lines().collect();
    let keep = max_lines.clamp(10, 1000);
    let start = lines.len().saturating_sub(keep);
    strip_ansi(&lines[start..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steamcmd_progress_and_clears_on_completion() {
        let active = "Loading Steam API...\x1b[0mOK\n Update state (0x61) downloading, progress: 0.95 (673737713 / 71088487154)\n";
        let p = parse_steam_progress_str(active).expect("active progress");
        assert_eq!(p.phase, "Downloading");
        assert!((p.percent - 0.95).abs() < 0.001);
        assert_eq!(p.bytes_done, 673_737_713);
        assert_eq!(p.bytes_total, 71_088_487_154);

        let done = format!("{active}Success! App '730' fully installed.\n");
        assert!(parse_steam_progress_str(&done).is_none());

        let failed = format!("{active}ERROR! Failed to install app '730' (Missing file permissions)\n");
        assert!(parse_steam_progress_str(&failed).is_none());
    }
}
