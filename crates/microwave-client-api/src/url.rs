//! URL path construction for the Chef API.

use std::fmt::Write as _;

/// Join and percent-encode path segments, keeping `/` as the separator.
pub fn object_path(segments: &[&str]) -> String {
    segments
        .iter()
        .map(|segment| encode_segment(segment))
        .collect::<Vec<_>>()
        .join("/")
}

/// Percent-encode a query-string value.
pub fn encode_query(value: &str) -> String {
    encode_segment(value)
}

fn encode_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        let character = char::from(*byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '~') {
            encoded.push(character);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::object_path;

    #[test]
    fn keeps_unreserved_characters_and_encodes_the_rest() {
        assert_eq!(
            object_path(&["nodes", "web-1.example"]),
            "nodes/web-1.example"
        );
        assert_eq!(object_path(&["data", "my bag"]), "data/my%20bag");
        assert_eq!(object_path(&["data", "a/b"]), "data/a%2Fb");
    }
}
