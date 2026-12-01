use crate::db::{Db, parse_json_value};
use axum::http::HeaderMap;
use serde_json::{Value, json};

/// Client keys are read from the same places, in the same order, as the
/// dashboard middleware authorizes a `/v1` call with.
pub fn extract_api_key(headers: &HeaderMap, query_key: Option<&str>) -> Option<String> {
    if let Some(value) = headers.get("authorization").and_then(|v| v.to_str().ok())
        && let Some(token) = value.strip_prefix("Bearer ")
    {
        return Some(token.to_string());
    }
    for name in ["x-api-key", "x-goog-api-key"] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok())
            && !value.is_empty()
        {
            return Some(value.to_string());
        }
    }
    query_key.filter(|k| !k.is_empty()).map(str::to_string)
}

/// One `apiKeys` row, reduced to what the catalog path consults.
#[derive(Debug, Clone)]
pub struct ApiKey {
    pub is_active: bool,
    pub role: String,
    pub access_restricted: bool,
    pub policy: Value,
}

impl ApiKey {
    fn policy_listed(&self, field: &str) -> bool {
        self.policy
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|list| !list.is_empty())
    }

    /// Restricted keys, user-role keys, policy-scoped keys and keys with a
    /// quota resolve through the full JS policy engine; this slice leaves them
    /// to the Next.js app so admission and accounting cannot diverge.
    pub fn needs_upstream(&self) -> bool {
        self.role == "user"
            || self.access_restricted
            || self.policy_listed("allowedModels")
            || self.policy_listed("blockedModels")
            || self.policy.pointer("/maxTokensQuota").is_some_and(|v| !v.is_null())
            || self.policy.pointer("/maxCostUsd").is_some_and(|v| !v.is_null())
    }
}

pub fn lookup_key(db: &Db, secret: &str) -> Result<Option<ApiKey>, String> {
    db.with(|conn| {
        let mut stmt = conn.prepare(
            "SELECT isActive, role, accessRestricted, policy FROM apiKeys WHERE key = ?1",
        )?;
        let mut rows = stmt.query([secret])?;
        match rows.next()? {
            None => Ok(None),
            Some(row) => Ok(Some(ApiKey {
                is_active: row.get::<_, Option<i64>>(0)?.unwrap_or(1) != 0,
                role: row
                    .get::<_, Option<String>>(1)?
                    .filter(|r| r == "user")
                    .unwrap_or_else(|| "owner".to_string()),
                access_restricted: row.get::<_, Option<i64>>(2)?.unwrap_or(0) != 0,
                policy: parse_json_value(&row.get::<_, Option<String>>(3)?.unwrap_or_default()),
            })),
        }
    })
}

/// Port of `buildErrorBody` (`open-sse/utils/error.js`).
pub fn error_body(status: u16, message: &str) -> Value {
    let (kind, code) = match status {
        400 => ("invalid_request_error", "bad_request"),
        401 => ("authentication_error", "invalid_api_key"),
        402 => ("billing_error", "payment_required"),
        403 => ("permission_error", "insufficient_quota"),
        404 => ("invalid_request_error", "model_not_found"),
        406 => ("invalid_request_error", "model_not_supported"),
        429 => ("rate_limit_error", "rate_limit_exceeded"),
        500 => ("server_error", "internal_server_error"),
        502 => ("server_error", "bad_gateway"),
        503 => ("server_error", "service_unavailable"),
        504 => ("server_error", "gateway_timeout"),
        s if s >= 500 => ("server_error", "internal_server_error"),
        _ => ("invalid_request_error", ""),
    };
    json!({
        "error": {
            "message": message,
            "type": kind,
            "code": code,
        }
    })
}

pub const INVALID_KEY_MESSAGE: &str = "API key is invalid or inactive.";

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(*k, HeaderValue::from_static(v));
        }
        map
    }

    #[test]
    fn bearer_wins_over_query_key() {
        let map = headers(&[("authorization", "Bearer sk-abc")]);
        assert_eq!(
            extract_api_key(&map, Some("sk-query")),
            Some("sk-abc".to_string())
        );
    }

    #[test]
    fn goog_key_is_read_when_bearer_is_absent() {
        let map = headers(&[("x-goog-api-key", "sk-goog")]);
        assert_eq!(extract_api_key(&map, None), Some("sk-goog".to_string()));
    }

    #[test]
    fn query_key_is_the_last_resort() {
        assert_eq!(
            extract_api_key(&HeaderMap::new(), Some("sk-q")),
            Some("sk-q".to_string())
        );
    }

    #[test]
    fn error_body_matches_the_openai_shape() {
        let body = error_body(401, INVALID_KEY_MESSAGE);
        assert_eq!(body["error"]["type"], json!("authentication_error"));
        assert_eq!(body["error"]["code"], json!("invalid_api_key"));
        assert_eq!(body["error"]["message"], json!(INVALID_KEY_MESSAGE));
    }

    #[test]
    fn unrestricted_owner_keys_stay_native() {
        let key = ApiKey {
            is_active: true,
            role: "owner".into(),
            access_restricted: false,
            policy: json!({}),
        };
        assert!(!key.needs_upstream());
    }

    #[test]
    fn restricted_and_policy_scoped_keys_go_upstream() {
        let base = ApiKey {
            is_active: true,
            role: "owner".into(),
            access_restricted: false,
            policy: json!({}),
        };
        assert!(
            ApiKey {
                access_restricted: true,
                ..base.clone()
            }
            .needs_upstream()
        );
        assert!(
            ApiKey {
                role: "user".into(),
                ..base.clone()
            }
            .needs_upstream()
        );
        assert!(
            ApiKey {
                policy: json!({ "allowedModels": ["openai/gpt-5.1"] }),
                ..base.clone()
            }
            .needs_upstream()
        );
        assert!(
            ApiKey {
                policy: json!({ "maxTokensQuota": 1000 }),
                ..base.clone()
            }
            .needs_upstream()
        );
        assert!(
            !ApiKey {
                policy: json!({ "maxTokensQuota": null, "maxCostUsd": null }),
                ..base
            }
            .needs_upstream()
        );
    }
}
