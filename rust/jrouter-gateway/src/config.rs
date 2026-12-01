use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

/// Runtime configuration, read once at startup.
#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    /// Origin of the Next.js app this gateway proxies unported routes to.
    pub next_upstream: String,
    /// Shared secret for `POST /api/internal/gateway-usage`. `None` disables the
    /// report entirely (the app also fails closed on its side).
    pub usage_secret: Option<String>,
    pub upstream_timeout_secs: u64,
}

fn env_or(key: &str, fallback: &str) -> String {
    env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let data_dir = PathBuf::from(env_or("DATA_DIR", "/var/lib/9router"));
        let db_path = match env::var("GATEWAY_DB_PATH").ok().filter(|v| !v.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => data_dir.join("db").join("data.sqlite"),
        };
        let bind_raw = env_or("GATEWAY_BIND", "127.0.0.1:20140");
        let bind: SocketAddr = bind_raw
            .parse()
            .map_err(|e| format!("invalid GATEWAY_BIND {bind_raw:?}: {e}"))?;
        let next_upstream = env_or("GATEWAY_NEXT_UPSTREAM", "http://127.0.0.1:20139");
        let usage_secret = env::var("GATEWAY_INTERNAL_SECRET")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let upstream_timeout_secs = env_or("GATEWAY_UPSTREAM_TIMEOUT_SECS", "600")
            .parse::<u64>()
            .map_err(|e| format!("invalid GATEWAY_UPSTREAM_TIMEOUT_SECS: {e}"))?;

        Ok(Self {
            bind,
            data_dir,
            db_path,
            next_upstream: next_upstream.trim_end_matches('/').to_string(),
            usage_secret,
            upstream_timeout_secs,
        })
    }
}
