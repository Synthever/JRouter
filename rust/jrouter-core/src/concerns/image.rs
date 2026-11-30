use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataUri {
    pub mime_type: String,
    pub base64: String,
}

/// Build a base64 data URI from mime + base64 payload (`encodeDataUri`).
pub fn encode_data_uri(mime_type: &str, base64: &str) -> String {
    format!("data:{mime_type};base64,{base64}")
}

/// Parse a base64 data URI (`parseDataUri` in `open-sse/translator/concerns/image.js`).
/// Matches `/^data:([^;]+);base64,([\s\S]+)$/`.
pub fn parse_data_uri(url: &str) -> Option<DataUri> {
    let rest = url.strip_prefix("data:")?;
    let (mime_type, base64) = rest.split_once(";base64,")?;
    if mime_type.is_empty() || mime_type.contains(';') || base64.is_empty() {
        return None;
    }
    Some(DataUri {
        mime_type: mime_type.to_string(),
        base64: base64.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_encode_data_uri_match_js() {
        assert_eq!(
            parse_data_uri("data:image/png;base64,AAAB"),
            Some(DataUri {
                mime_type: "image/png".to_string(),
                base64: "AAAB".to_string(),
            })
        );
        assert_eq!(
            parse_data_uri("data:image/jpeg;base64,AA\nBB").map(|d| d.base64),
            Some("AA\nBB".to_string())
        );
        assert_eq!(parse_data_uri("https://x/y.png"), None);
        assert_eq!(parse_data_uri("data:;base64,AAA"), None);
        assert_eq!(parse_data_uri("data:image/png;base64,"), None);
        assert_eq!(
            parse_data_uri("data:image/png;charset=utf-8;base64,AAA"),
            None
        );
        let uri = encode_data_uri("image/webp", "ZZZ");
        assert_eq!(uri, "data:image/webp;base64,ZZZ");
        assert_eq!(
            parse_data_uri(&uri),
            Some(DataUri {
                mime_type: "image/webp".to_string(),
                base64: "ZZZ".to_string(),
            })
        );
    }
}
