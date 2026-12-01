//! Native `POST /v1/chat/completions` for streaming requests against
//! OpenAI-format upstreams.
//!
//! Anything the planner is not certain about is handed to the Next.js proxy, so
//! a gap degrades to today's behaviour. The token path never touches SQLite:
//! usage is posted to the app's internal ingestion endpoint afterwards.

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use jrouter_core::response::{ResponseState, translate_response};
use serde_json::{Value, json};
use std::pin::Pin;
use std::time::Instant;

use crate::route::{self, NativePlan, Route};
use crate::{AppState, auth, proxy, sse};

/// The only client format this endpoint serves natively. Claude clients use
/// `/v1/messages`, and every other client shape keeps the Node fallback.
const CLIENT_FORMAT: &str = "openai";
const ENDPOINT: &str = "/v1/chat/completions";
/// How long the first upstream byte may take before the request is handed back
/// to the app (which owns retry policy).
const PEEK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// Keep at most this much of an all-whitespace prologue before streaming it.
const MAX_PEEK_BYTES: usize = 64 * 1024;

pub async fn chat(State(state): State<AppState>, request: Request<Body>) -> Response {
    let presented = {
        let key = request
            .uri()
            .query()
            .and_then(|q| {
                url::form_urlencoded::parse(q.as_bytes())
                    .into_owned()
                    .find(|(k, _)| k == "key")
                    .map(|(_, v)| v)
            });
        auth::extract_api_key(request.headers(), key.as_deref())
    };

    // The body is read once: the planner needs it and a proxied request must
    // forward exactly the bytes the client produced.
    let (parts, body) = request.into_parts();
    let raw_body = match axum::body::to_bytes(body, 128 * 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(auth::error_body(400, &format!("Invalid request body: {e}"))),
            )
                .into_response();
        }
    };

    let plan = {
        let state = state.clone();
        let presented = presented.clone();
        let raw_body = raw_body.clone();
        tokio::task::spawn_blocking(move || decide(&state, presented.as_deref(), &raw_body))
            .await
            .ok()
            .flatten()
    };

    let Some(plan) = plan else {
        return proxy::forward_parts(State(state), parts, raw_body).await;
    };

    tracing::info!(
        provider = %plan.provider_id,
        model = %plan.model,
        connection = %plan.connection_id,
        "serving /v1/chat/completions natively"
    );
    match stream_native(&state, &plan, &raw_body, &parts.headers, presented.as_deref()).await {
        Ok(response) => {
            state.native_breaker.record_success(&plan.provider_id);
            response
        }
        Err(message) => {
            let tripped = state.native_breaker.record_failure(&plan.provider_id);
            tracing::warn!(
                error = %message,
                provider = %plan.provider_id,
                tripped,
                "native chat failed, proxying"
            );
            proxy::forward_parts(State(state), parts, raw_body).await
        }
    }
}

/// Blocking side of the decision: SQLite reads plus the routing plan. `None`
/// means "leave this request to the Next.js app".
fn decide(state: &AppState, presented: Option<&str>, raw_body: &[u8]) -> Option<NativePlan> {
    let body: Value = serde_json::from_slice(raw_body).ok()?;
    if !body.is_object() {
        return None;
    }
    let secret = presented?;
    let record = match auth::lookup_key(&state.db, secret) {
        Ok(Some(record)) if record.is_active => record,
        Ok(_) => return None,
        Err(e) => {
            tracing::warn!(error = %e, "api key lookup failed");
            return None;
        }
    };
    // Quotas and restricted policies are enforced by the app; the gateway must
    // not serve a request whose admission it cannot perform.
    if record.needs_upstream() {
        return None;
    }
    // Serving without a usage sink would silently under-report every request.
    if state.config.usage_secret.is_none() {
        tracing::debug!("usage ingestion is not configured; keeping chat on the app server");
        return None;
    }

    let model = body.get("model").and_then(Value::as_str)?;
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    match route::plan(&state.db, model, CLIENT_FORMAT, true, stream) {
        Route::Native(plan) => {
            // A provider that keeps rejecting native requests would otherwise
            // pay a failing round trip on every call before falling back.
            if !state.native_breaker.allows(&plan.provider_id) {
                tracing::debug!(provider = %plan.provider_id, "native path paused for provider");
                return None;
            }
            Some(*plan)
        }
        Route::Proxy(reason) => {
            tracing::debug!(reason = reason.label(), "chat request stays with the app server");
            None
        }
    }
}

/// Pull upstream bytes until at least one client frame is ready, or the stream
/// ends. Extracted so the framing/translation path is testable without sockets.
enum Pump {
    Frames(Bytes),
    End,
}

/// Upstream byte stream, with transport errors flattened to strings so the pump
/// stays testable without constructing `reqwest::Error` values.
type UpstreamStream = Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, String>> + Send>>;

struct StreamCtx {
    upstream: UpstreamStream,
    buffer: Vec<u8>,
    state: ResponseState,
    usage: Option<Value>,
}

fn take_lines(buffer: &mut Vec<u8>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(index) = buffer.iter().position(|b| *b == b'\n') {
        let line: Vec<u8> = buffer.drain(..=index).collect();
        let text = String::from_utf8_lossy(&line);
        lines.push(text.trim_end_matches(['\n', '\r']).to_string());
    }
    lines
}

async fn pump(ctx: &mut StreamCtx, client_format: &str) -> Pump {
    loop {
        let mut out: Vec<u8> = Vec::new();
        for line in take_lines(&mut ctx.buffer) {
            let Some(payload) = sse::parse_sse_line(&line, None) else {
                continue;
            };
            if let Some(usage) = payload.get("usage").filter(|u| u.is_object()) {
                ctx.usage = Some(usage.clone());
            }
            for chunk in translate_response("openai", client_format, &payload, &mut ctx.state) {
                out.extend_from_slice(sse::format_sse(&chunk, client_format).as_bytes());
            }
        }
        if !out.is_empty() {
            return Pump::Frames(Bytes::from(out));
        }
        match ctx.upstream.next().await {
            Some(Ok(chunk)) => ctx.buffer.extend_from_slice(&chunk),
            Some(Err(e)) => {
                let frame = sse::format_sse(
                    &json!({ "error": { "message": format!("upstream stream failed: {e}") } }),
                    client_format,
                );
                return Pump::Frames(Bytes::from(frame));
            }
            None => {
                // Anything left without a trailing newline still counts.
                if !ctx.buffer.is_empty() {
                    let tail = std::mem::take(&mut ctx.buffer);
                    let line = String::from_utf8_lossy(&tail).trim().to_string();
                    if let Some(payload) = sse::parse_sse_line(&line, None) {
                        let mut out = Vec::new();
                        for chunk in translate_response("openai", client_format, &payload, &mut ctx.state) {
                            out.extend_from_slice(sse::format_sse(&chunk, client_format).as_bytes());
                        }
                        if !out.is_empty() {
                            return Pump::Frames(Bytes::from(out));
                        }
                    }
                }
                return Pump::End;
            }
        }
    }
}

async fn stream_native(
    state: &AppState,
    plan: &NativePlan,
    raw_body: &Bytes,
    client_headers: &HeaderMap,
    presented: Option<&str>,
) -> Result<Response, String> {
    let mut upstream_body: Value =
        serde_json::from_slice(raw_body).map_err(|e| format!("body is not JSON: {e}"))?;
    // The upstream must stream: frames are forwarded as they arrive.
    upstream_body["stream"] = json!(true);

    let mut builder = state.http.post(&plan.url).body(upstream_body.to_string());
    for (name, value) in &plan.headers {
        builder = builder.header(name, value);
    }
    // Forward the client's own tracing headers when present.
    for name in ["user-agent", "x-request-id"] {
        if let Some(value) = client_headers.get(name)
            && let Ok(text) = value.to_str()
        {
            builder = builder.header(name, text);
        }
    }

    let started = Instant::now();
    let upstream = builder.send().await.map_err(|e| e.to_string())?;
    let status = upstream.status();
    if !status.is_success() {
        // The app owns account rotation and provider-specific retry handling
        // (rate limits, quota strikes, model locks). A failed attempt is handed
        // back to it rather than surfaced to the client from here.
        return Err(format!("upstream returned {status}"));
    }

    let ctx = {
        // An upstream can answer 200 and then send nothing at all (Antigravity
        // does this when an account is out of quota). Streaming that through
        // would hand the client a successful, empty response — and the app,
        // which owns account rotation, would never learn about it. Read far
        // enough to tell "has content" from "empty", then hand the request
        // back to the proxy so the app can retry another account.
        let mut upstream_stream =
            Box::pin(upstream.bytes_stream().map(|chunk| chunk.map_err(|e| e.to_string())));
        let mut pending: Vec<Bytes> = Vec::new();
        let mut peeked = 0usize;
        let mut has_payload = false;
        loop {
            let next = tokio::time::timeout(PEEK_TIMEOUT, upstream_stream.next()).await;
            let Ok(next) = next else {
                return Err("upstream sent no data before the peek timeout".to_string());
            };
            let Some(item) = next else { break };
            let chunk = item?;
            peeked += chunk.len();
            pending.push(chunk.clone());
            if chunk.iter().any(|byte| !byte.is_ascii_whitespace()) {
                has_payload = true;
                break;
            }
            if peeked >= MAX_PEEK_BYTES {
                has_payload = true;
                break;
            }
        }
        if !has_payload {
            return Err(format!(
                "upstream returned an empty stream ({peeked} bytes)"
            ));
        }
        let rest = stream::iter(pending.into_iter().map(Ok::<Bytes, String>)).chain(upstream_stream);
        StreamCtx {
            upstream: Box::pin(rest),
            buffer: Vec::new(),
            state: ResponseState::default(),
            usage: None,
        }
    };

    let report = UsageReport {
        provider: plan.provider_id.clone(),
        model: plan.model.clone(),
        connection_id: plan.connection_id.clone(),
        api_key: presented.map(str::to_string),
        endpoint: ENDPOINT.to_string(),
    };
    let ingest = state.ingestion();

    let body_stream = stream::unfold(
        (ctx, report, ingest, started),
        |(mut ctx, report, ingest, started)| async move {
            match pump(&mut ctx, CLIENT_FORMAT).await {
                Pump::Frames(bytes) => Some((
                    Ok::<Bytes, std::io::Error>(bytes),
                    (ctx, report, ingest, started),
                )),
                Pump::End => {
                    let usage = ctx.usage.clone().or_else(|| ctx.state.usage.clone());
                    ingest.report(&report, usage, started.elapsed().as_millis() as i64);
                    None
                }
            }
        },
    );

    let mut response = Response::new(Body::from_stream(body_stream));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    Ok(response)
}

/// Everything the usage record needs that is known before the stream starts.
struct UsageReport {
    provider: String,
    model: String,
    connection_id: String,
    api_key: Option<String>,
    endpoint: String,
}

/// Posts a finished request to the app's usage endpoint (single-writer rule).
pub struct Ingestion {
    url: String,
    secret: Option<String>,
    http: reqwest::Client,
}

impl Ingestion {
    pub fn new(base: &str, secret: Option<String>, http: reqwest::Client) -> Self {
        Self {
            url: format!("{base}/api/internal/gateway-usage"),
            secret,
            http,
        }
    }

    fn report(&self, metrics: &UsageReport, usage: Option<Value>, latency_ms: i64) {
        let Some(secret) = self.secret.clone() else {
            tracing::debug!("usage ingestion is not configured; dropping the record");
            return;
        };
        let record = json!({
            "provider": metrics.provider,
            "model": metrics.model,
            "connectionId": metrics.connection_id,
            "apiKey": metrics.api_key,
            "endpoint": metrics.endpoint,
            "tokens": usage.unwrap_or_else(|| json!({})),
            "latency": latency_ms,
        });
        let request = self
            .http
            .post(&self.url)
            .header("x-gateway-secret", secret)
            .json(&json!({ "records": [record] }));
        tokio::spawn(async move {
            match request.send().await {
                Ok(response) if response.status().is_success() => {}
                Ok(response) => {
                    tracing::warn!(status = %response.status(), "usage ingestion was rejected")
                }
                Err(e) => tracing::warn!(error = %e, "usage ingestion failed"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_from(chunks: Vec<&str>) -> StreamCtx {
        let items: Vec<Result<Bytes, String>> = chunks
            .into_iter()
            .map(|chunk| Ok(Bytes::from(chunk.to_string())))
            .collect();
        StreamCtx {
            upstream: Box::pin(stream::iter(items)),
            buffer: Vec::new(),
            state: ResponseState::default(),
            usage: None,
        }
    }

    #[tokio::test]
    async fn frames_are_forwarded_and_usage_is_captured() {
        let mut ctx = ctx_from(vec![
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}\n\n",
            "data: [DONE]\n\n",
        ]);

        let mut frames = Vec::new();
        while let Pump::Frames(bytes) = pump(&mut ctx, CLIENT_FORMAT).await {
            frames.extend_from_slice(&bytes);
        }
        let text = String::from_utf8_lossy(&frames).to_string();
        assert!(text.contains("\"content\":\"hi\""), "frames: {text}");
        assert!(text.contains("[DONE]"), "frames: {text}");
        assert_eq!(
            ctx.usage.as_ref().and_then(|u| u.get("prompt_tokens")),
            Some(&json!(3))
        );
    }

    #[tokio::test]
    async fn a_frame_split_across_chunks_is_reassembled() {
        let mut ctx = ctx_from(vec![
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"h",
            "i\"}}]}\n",
            "\n",
        ]);
        let Pump::Frames(bytes) = pump(&mut ctx, CLIENT_FORMAT).await else {
            panic!("expected frames");
        };
        assert!(String::from_utf8_lossy(&bytes).contains("\"content\":\"hi\""));
    }

    #[tokio::test]
    async fn an_upstream_error_becomes_one_error_frame() {
        let items: Vec<Result<Bytes, String>> = vec![Err("connection reset".to_string())];
        let mut ctx = StreamCtx {
            upstream: Box::pin(stream::iter(items)),
            buffer: Vec::new(),
            state: ResponseState::default(),
            usage: None,
        };
        let Pump::Frames(bytes) = pump(&mut ctx, CLIENT_FORMAT).await else {
            panic!("expected an error frame");
        };
        assert!(String::from_utf8_lossy(&bytes).contains("upstream stream failed"));
    }

    #[tokio::test]
    async fn usage_is_posted_once_with_the_secret() {
        use axum::routing::post;
        use std::sync::{Arc, Mutex};

        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let sink = seen.clone();
        let app = axum::Router::new().route(
            "/api/internal/gateway-usage",
            post(move |headers: HeaderMap, body: Bytes| {
                let sink = sink.clone();
                async move {
                    assert_eq!(
                        headers.get("x-gateway-secret").and_then(|v| v.to_str().ok()),
                        Some("test-secret")
                    );
                    sink.lock()
                        .unwrap()
                        .push(serde_json::from_slice(&body).expect("json"));
                    StatusCode::OK
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ingest = Ingestion::new(&format!("http://{addr}"), Some("test-secret".into()), reqwest::Client::new());
        ingest.report(
            &UsageReport {
                provider: "openai".into(),
                model: "gpt-5.1".into(),
                connection_id: "conn-1".into(),
                api_key: Some("sk-test".into()),
                endpoint: ENDPOINT.into(),
            },
            Some(json!({ "prompt_tokens": 3, "completion_tokens": 1 })),
            42,
        );

        for _ in 0..50 {
            if !seen.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let records = seen.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["records"][0]["provider"], json!("openai"));
        assert_eq!(records[0]["records"][0]["latency"], json!(42));
    }

    #[test]
    fn lines_are_split_on_newlines_and_keep_the_remainder() {
        let mut buffer = b"data: {\"a\":1}\ndata: {\"b\":2}".to_vec();
        assert_eq!(take_lines(&mut buffer), vec!["data: {\"a\":1}"]);
        assert_eq!(buffer, b"data: {\"b\":2}");
    }
}
