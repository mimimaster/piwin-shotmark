//! File URI decoding for Linux xdg-desktop-portal responses.

use std::path::PathBuf;

pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest
        .strip_prefix("localhost/")
        .map(|tail| format!("/{tail}"))
        .or_else(|| rest.starts_with('/').then(|| rest.to_string()))?;
    percent_decode(&path).map(PathBuf::from)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_nibble(*bytes.get(index + 1)?)?;
            let low = hex_nibble(*bytes.get(index + 2)?)?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_portal_uris() {
        assert_eq!(
            file_uri_to_path("file:///tmp/shot%20one.png"),
            Some(PathBuf::from("/tmp/shot one.png"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/tmp/shot.png"),
            Some(PathBuf::from("/tmp/shot.png"))
        );
        assert_eq!(
            file_uri_to_path("file:///tmp/%E6%88%AA%E5%9B%BE.png"),
            Some(PathBuf::from("/tmp/截图.png"))
        );
    }

    #[test]
    fn rejects_other_uris() {
        assert_eq!(file_uri_to_path("https://example.com/a.png"), None);
        assert_eq!(file_uri_to_path("file://remote-host/share/a.png"), None);
        assert_eq!(file_uri_to_path("file:///tmp/%ZZ.png"), None);
    }
}
