use axum::body::Body;
use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode, header};
use bytes::Bytes;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;

use crate::AppState;

/// Headers that describe *this* hop and must be recomputed for the next one.
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
];

fn is_hop_by_hop(name: &str) -> bool {
    HOP_BY_HOP.iter().any(|h| name.eq_ignore_ascii_case(h))
}

/// Forward any request the gateway does not serve natively to the Next.js app,
/// streaming the response back so SSE and long-lived uploads behave identically.
pub async fn forward(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    let upstream_body = match axum::body::to_bytes(body, 256 * 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(crate::auth::error_body(400, &format!("Invalid request body: {e}"))),
            )
                .into_response();
        }
    };
    forward_parts(State(state), parts, upstream_body).await
}

/// Proxy an already-buffered request. Handlers that had to read the body to
/// decide whether to serve it natively hand it back here unchanged.
pub async fn forward_parts(
    State(state): State<AppState>,
    parts: Parts,
    upstream_body: Bytes,
) -> Response {
    let path = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or(parts.uri.path());
    let url = format!("{}{}", state.config.next_upstream, path);

    let mut headers = HeaderMap::new();
    for (name, value) in parts.headers.iter() {
        if !is_hop_by_hop(name.as_str()) {
            headers.insert(name.clone(), value.clone());
        }
    }
    // The buffered body replaces whatever content-length the client sent.
    headers.remove(header::CONTENT_LENGTH);

    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let request = state
        .http
        .request(method, &url)
        .headers(headers)
        .body(upstream_body);

    let upstream = match request.send().await {
        Ok(response) => response,
        Err(e) => {
            tracing::warn!(%url, error = %e, "upstream proxy failed");
            return (
                StatusCode::BAD_GATEWAY,
                axum::Json(crate::auth::error_body(
                    502,
                    &format!("Gateway could not reach the app server: {e}"),
                )),
            )
                .into_response();
        }
    };

    let status = upstream.status();
    let mut response_headers = HeaderMap::new();
    for (name, value) in upstream.headers().iter() {
        if is_hop_by_hop(name.as_str()) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            response_headers.insert(name, value);
        }
    }

    let mut builder = Response::builder().status(status);
    if let Some(headers) = builder.headers_mut() {
        *headers = response_headers;
    }
    let stream = upstream
        .bytes_stream()
        .map(|chunk| chunk.map_err(std::io::Error::other));
    match builder.body(Body::from_stream(stream)) {
        Ok(response) => response,
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(crate::auth::error_body(
                500,
                &format!("Gateway could not build the response: {e}"),
            )),
        )
            .into_response(),
    }
}

/// CORS preflight for `/v1/*`, matching the Next.js route handlers.
pub fn preflight(allowed_methods: &'static str) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allowed_methods),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("*"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hop_by_hop_headers_are_dropped() {
        assert!(is_hop_by_hop("Transfer-Encoding"));
        assert!(is_hop_by_hop("host"));
        assert!(!is_hop_by_hop("content-type"));
    }
}
