//! `file://` URI construction and parsing.
//!
//! Done properly with percent-encoding, unlike the reference termfilechooser
//! backend which simply concatenates `"file://"` onto the raw path -- any name
//! containing a space, `#`, `?` or `%` produces a URI that the caller then
//! mis-parses.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Bytes that may appear literally in a URI path segment: the RFC 3986
/// unreserved set, plus `/` because we are encoding a whole path at once.
fn is_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if is_safe(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(char::from_digit((b >> 4) as u32, 16).unwrap().to_ascii_uppercase());
            out.push(char::from_digit((b & 0xf) as u32, 16).unwrap().to_ascii_uppercase());
        }
    }
    out
}

pub fn decode(s: &str) -> Vec<u8> {
    let raw = s.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hi = (raw[i + 1] as char).to_digit(16);
            let lo = (raw[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// Turn an absolute path into a `file://` URI.
pub fn path_to_uri(path: &Path) -> String {
    format!("file://{}", encode(path.as_os_str().as_bytes()))
}

/// Turn a `file://` URI (or a bare path) back into a `PathBuf`.
///
/// Returns `None` for URIs with a non-empty authority (e.g. `file://host/p`)
/// or a scheme other than `file:`, since neither can name a local file.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = match uri.strip_prefix("file://") {
        Some(rest) => rest,
        None => {
            if uri.starts_with('/') {
                return Some(PathBuf::from(uri));
            }
            // Some other scheme entirely.
            if uri.contains("://") {
                return None;
            }
            return Some(PathBuf::from(uri));
        }
    };
    // An authority component would mean a remote file.
    if !rest.starts_with('/') {
        let (authority, path) = rest.split_once('/')?;
        if !authority.is_empty() && authority != "localhost" {
            return None;
        }
        return Some(PathBuf::from(OsString::from_vec(decode(&format!("/{path}")))));
    }
    Some(PathBuf::from(OsString::from_vec(decode(rest))))
}

/// Read a NUL-terminated byte array as delivered in the `current_folder` and
/// `files` portal options. The trailing NUL is part of the wire format and must
/// be stripped or it ends up inside the filename.
pub fn bytes_to_path(bytes: &[u8]) -> PathBuf {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    PathBuf::from(OsString::from_vec(bytes[..end].to_vec()))
}

/// Serialise a path for a portal option expecting a NUL-terminated byte array.
pub fn path_to_bytes(path: &Path) -> Vec<u8> {
    let mut v = path.as_os_str().as_bytes().to_vec();
    v.push(0);
    v
}

/// Expand a leading `~` against `$HOME`.
pub fn expand_tilde(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if s == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_awkward_names() {
        let p = Path::new("/home/j/my notes #1 (50%).txt");
        let uri = path_to_uri(p);
        assert_eq!(uri, "file:///home/j/my%20notes%20%231%20%2850%25%29.txt");
        assert_eq!(uri_to_path(&uri).unwrap(), p);
    }

    #[test]
    fn plain_paths_round_trip() {
        let p = Path::new("/tmp/simple.txt");
        assert_eq!(uri_to_path(&path_to_uri(p)).unwrap(), p);
    }

    #[test]
    fn rejects_remote_uris() {
        assert!(uri_to_path("file://example.com/etc/passwd").is_none());
        assert!(uri_to_path("https://example.com/").is_none());
        assert_eq!(
            uri_to_path("file://localhost/etc/hosts").unwrap(),
            Path::new("/etc/hosts")
        );
    }

    #[test]
    fn strips_trailing_nul() {
        assert_eq!(bytes_to_path(b"/home/j\0"), Path::new("/home/j"));
        assert_eq!(bytes_to_path(b"/home/j"), Path::new("/home/j"));
    }
}
