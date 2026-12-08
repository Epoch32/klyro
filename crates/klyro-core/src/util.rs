use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
