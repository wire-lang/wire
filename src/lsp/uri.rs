//! File paths as the protocol's URIs.

use std::path::{Path, PathBuf};

use lsp_types::Uri;
use serde_json::Value;

/// The URI of the file at `path`, which must be absolute.
pub fn from_path(path: &Path) -> Option<Uri> {
    if !path.is_absolute() {
        return None;
    }

    let bytes = path.as_os_str().as_encoded_bytes();
    let text = match cfg!(windows) {
        true => from_windows(path.to_str()?),
        false => format!("file://{}", encoded(bytes, "")),
    };
    text.parse().ok()
}

/// The path `uri` names, if it is a `file` URI.
pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    if !uri.scheme()?.eq_lowercase("file") {
        return None;
    }

    let host = uri
        .authority()
        .map_or("", |authority| authority.host().as_str());
    let host = match host.eq_ignore_ascii_case("localhost") {
        true => "",
        false => host,
    };
    let path = uri.path().as_estr().decode().into_bytes().into_owned();

    if cfg!(windows) {
        return to_windows(host, &String::from_utf8(path).ok()?).map(PathBuf::from);
    }
    (host.is_empty() && path.starts_with(b"/"))
        .then(|| native(path))
        .flatten()
}

/// Escapes what `Uri` rejects in the URIs of a message's `params`: some
/// clients leave characters such as brackets as they are.
pub fn escape(params: &mut Value) {
    match params {
        Value::Array(items) => items.iter_mut().for_each(escape),
        Value::Object(fields) => {
            for (name, value) in fields.iter_mut() {
                match value {
                    Value::String(text) if name == "uri" || name == "rootUri" => {
                        if text.parse::<Uri>().is_err() {
                            *text = encoded(text.as_bytes(), "%?#");
                        }
                    }
                    _ => escape(value),
                }
            }
        }
        _ => {}
    }
}

/// `bytes` with everything percent-encoded but what a URI's path holds as it
/// is and the characters in `kept`.
fn encoded(bytes: &[u8], kept: &str) -> String {
    let mut text = String::with_capacity(bytes.len());
    for &byte in bytes {
        let char = char::from(byte);
        if char.is_ascii_alphanumeric()
            || "/-._~!$&'()*+,;=:@".contains(char)
            || kept.contains(char)
        {
            text.push(char);
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

/// The URI of an absolute Windows path: on a drive or a network share, with
/// or without the `\\?\` prefix.
fn from_windows(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = match path.strip_prefix("//?/UNC/") {
        Some(share) => format!("//{share}"),
        None => path.strip_prefix("//?/").unwrap_or(&path).to_owned(),
    };
    let start = match path.starts_with("//") {
        true => "file:",
        false => "file:///",
    };
    format!("{start}{}", encoded(path.as_bytes(), ""))
}

/// The Windows path of a URI's `host` and decoded `path`, which starts with a
/// drive if there is no host.
fn to_windows(host: &str, path: &str) -> Option<String> {
    let path = path.replace('/', "\\");
    if !host.is_empty() {
        return Some(format!(r"\\{host}{path}"));
    }
    let path = path.strip_prefix('\\')?;
    let drive = path.as_bytes().first()?.is_ascii_alphabetic() && path[1..].starts_with(":\\");
    drive.then(|| path.to_owned())
}

#[cfg(unix)]
fn native(path: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    Some(std::ffi::OsString::from_vec(path).into())
}

#[cfg(not(unix))]
fn native(path: Vec<u8>) -> Option<PathBuf> {
    String::from_utf8(path).ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_survive_as_uris() {
        for (path, uri) in [
            (
                r"C:\chip [1]\top.wire",
                "file:///C:/chip%20%5B1%5D/top.wire",
            ),
            (r"\\server\share\top.wire", "file://server/share/top.wire"),
        ] {
            assert_eq!(from_windows(path), uri);
            let uri: Uri = uri.parse().unwrap();
            let host = uri.authority().unwrap().host().as_str().to_owned();
            let decoded = uri.path().as_estr().decode().into_string().unwrap();
            assert_eq!(to_windows(&host, &decoded).as_deref(), Some(path));
        }
        assert_eq!(from_windows(r"\\?\C:\a"), "file:///C:/a");
        assert_eq!(
            from_windows(r"\\?\UNC\server\share\a"),
            "file://server/share/a"
        );
        assert_eq!(to_windows("", "/chip/top.wire"), None);
        assert_eq!(to_windows("", "/\u{e9}:/a"), None);
    }

    #[test]
    fn only_local_file_uris_are_paths() {
        let path = |uri: &str| to_path(&uri.parse().unwrap());
        assert_eq!(path("untitled:/a"), None);
        if !cfg!(windows) {
            assert_eq!(path("FILE://localhost/a%20b"), Some(PathBuf::from("/a b")));
            assert_eq!(path("file:/a"), Some(PathBuf::from("/a")));
            assert_eq!(path("file://server/a"), None);
        }
        assert_eq!(from_path(Path::new("a/top.wire")), None);
    }
}
