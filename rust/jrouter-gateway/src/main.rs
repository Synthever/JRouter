//! Axum `/v1` gateway for JRouter.
//!
//! Slice A serves `GET /v1/models` natively from `jrouter-core` + a read-only
//! SQLite view, and proxies every other route to the Next.js app so the two
//! runtimes cannot disagree. The Next.js process stays the only writer.

mod auth;
mod breaker;
mod caps;
mod catalog;
mod chat;
mod config;
mod db;
mod proxy;
mod route;
mod sse;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

/// Cache key for the built `/v1/models` payload.
type PayloadKey = (i64, (Option<std::time::SystemTime>, Option<std::time::SystemTime>));

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<config::Config>,
    pub db: Arc<db::Db>,
    pub caps: Arc<caps::CapsSources>,
    pub http: reqwest::Client,
    /// The published catalog only changes when another process commits or the
    /// capability files are rewritten, so the response is rebuilt on those two
    /// signals and served from memory otherwise.
    pub payload_cache: Arc<std::sync::Mutex<Option<(PayloadKey, Value)>>>,
    /// Stops retrying providers that systematically reject native requests.
    pub native_breaker: breaker::NativeBreaker,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "jrouter_gateway=info".into()),
        )
        .init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async_main())
}

async fn async_main() -> Result<(), Box<dyn std::error::Error>> {
    let config = config::Config::from_env()?;
    let db = db::Db::open(config.db_path.clone())?;
    let caps = caps::CapsSources::new(&config.data_dir);
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(config.upstream_timeout_secs))
        .build()?;

    let state = AppState {
        config: Arc::new(config),
        db: Arc::new(db),
        caps: Arc::new(caps),
        http,
        payload_cache: Arc::new(std::sync::Mutex::new(None)),
        native_breaker: breaker::NativeBreaker::default(),
    };

    let bind = state.config.bind;
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/models", get(models).options(models_options))
        .route(
            "/v1/chat/completions",
            post(chat::chat).options(chat_options),
        )
        .fallback(proxy::forward)
        .with_state(state);

    tracing::info!(%bind, "jrouter-gateway listening");
    let listener = tokio::net::TcpListener::bind(bind).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}

async fn healthz(State(state): State<AppState>) -> Response {
    let db_ok = state
        .db
        .with(|conn| conn.query_row("SELECT count(*) FROM apiKeys", [], |_| Ok(())))
        .is_ok();
    let status = if db_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        axum::Json(json!({
            "ok": db_ok,
            "service": "jrouter-gateway",
            "db": state.db.path().display().to_string(),
        })),
    )
        .into_response()
}

async fn models_options() -> Response {
    proxy::preflight("GET, OPTIONS")
}

async fn chat_options() -> Response {
    proxy::preflight("POST, OPTIONS")
}

/// Outcome of the native catalog path.
enum Decision {
    Serve(Value),
    /// Answered here with an OpenAI-shaped error, exactly as the JS gate would.
    Reject(StatusCode, String),
    /// Must be answered by the Next.js app to stay faithful.
    Upstream,
}

async fn models(State(state): State<AppState>, request: Request<Body>) -> Response {
    let presented = {
        let query = query_string(request.uri());
        let parsed: HashMap<String, String> = query
            .map(|q| url::form_urlencoded::parse(q.as_bytes()).into_owned().collect())
            .unwrap_or_default();
        auth::extract_api_key(request.headers(), parsed.get("key").map(String::as_str))
    };

    let decision = {
        let state = state.clone();
        tokio::task::spawn_blocking(move || decide(&state, presented.as_deref()))
            .await
            .unwrap_or_else(|e| Decision::Reject(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    };

    match decision {
        Decision::Serve(payload) => {
            let mut response = axum::Json(payload).into_response();
            response.headers_mut().insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            response
        }
        Decision::Reject(status, message) => {
            let mut response =
                (status, axum::Json(auth::error_body(status.as_u16(), &message))).into_response();
            response.headers_mut().insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            response
        }
        Decision::Upstream => proxy::forward(State(state), request).await,
    }
}

impl AppState {
    /// Usage reporter bound to this process's configuration.
    pub fn ingestion(&self) -> chat::Ingestion {
        chat::Ingestion::new(
            &self.config.next_upstream,
            self.config.usage_secret.clone(),
            self.http.clone(),
        )
    }
}

fn query_string(uri: &Uri) -> Option<&str> {
    uri.query()
}

fn decide(state: &AppState, presented: Option<&str>) -> Decision {
    if let Some(secret) = presented {
        let record = match auth::lookup_key(&state.db, secret) {
            Ok(record) => record,
            Err(e) => {
                tracing::error!(error = %e, "api key lookup failed");
                return Decision::Reject(StatusCode::INTERNAL_SERVER_ERROR, e);
            }
        };
        match record.filter(|key| key.is_active) {
            None => {
                return Decision::Reject(
                    StatusCode::UNAUTHORIZED,
                    auth::INVALID_KEY_MESSAGE.to_string(),
                );
            }
            Some(key) if key.needs_upstream() => return Decision::Upstream,
            Some(_) => {}
        }
    }

    let key: PayloadKey = match state.db.data_version() {
        Ok(version) => (version, state.caps.generation()),
        Err(e) => {
            tracing::error!(error = %e, "data_version failed");
            return Decision::Reject(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
    };

    if let Some((cached_key, payload)) = &*state
        .payload_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        && *cached_key == key
    {
        return Decision::Serve(payload.clone());
    }

    let snapshot = match catalog::Snapshot::load(&state.db) {
        Ok(snapshot) => snapshot,
        Err(e) => {
            tracing::error!(error = %e, "catalog snapshot failed");
            return Decision::Reject(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
    };
    match catalog::build_models_list(&snapshot, &state.caps, &["llm"]) {
        Ok(models) => {
            let payload = json!({ "object": "list", "data": models });
            *state
                .payload_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some((key, payload.clone()));
            Decision::Serve(payload)
        }
        Err(needs) => {
            tracing::debug!(provider = %needs.provider, "deferring /v1/models to the app server");
            Decision::Upstream
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_string_is_bounded_to_the_uri() {
        let uri: Uri = "/v1/models?key=sk-1".parse().expect("uri");
        assert_eq!(query_string(&uri), Some("key=sk-1"));
    }
}
