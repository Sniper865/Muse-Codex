//! MuseBridge core: configuration, path safety, audit log and HTTP API.
//!
//! v0.1.0 is intentionally read-only. There is no write, delete or execute
//! endpoint. See `docs/ARCHITECTURE.md` for the v0.2 design.

use anyhow::{Context, Result};
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const DEFAULT_BIND: &str = "127.0.0.1:8765";
pub const DEFAULT_MAX_READ_BYTES: u64 = 1024 * 1024; // 1 MiB

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Address to listen on. Keep 127.0.0.1 for local testing; for Tailscale
    /// use this machine's 100.x tailnet address. Never 0.0.0.0.
    #[serde(default = "default_bind")]
    pub bind: String,
    /// Bearer token required on every endpoint except GET /health.
    pub token: String,
    /// The only folders MuseBridge may read. Absolute paths.
    #[serde(default)]
    pub allowed_roots: Vec<PathBuf>,
    #[serde(default = "default_max_read")]
    pub max_read_bytes: u64,
    /// When true, list/read are blocked with 403.
    #[serde(default)]
    pub paused: bool,
    #[serde(default = "default_audit")]
    pub audit_log: PathBuf,
}

fn default_bind() -> String {
    DEFAULT_BIND.to_string()
}
fn default_max_read() -> u64 {
    DEFAULT_MAX_READ_BYTES
}
fn default_audit() -> PathBuf {
    PathBuf::from("musebridge-audit.jsonl")
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let cfg: Config = toml::from_str(&text).context("invalid config TOML")?;
        if cfg.token.trim().len() < 16 {
            anyhow::bail!("token in config is too short (minimum 16 characters)");
        }
        Ok(cfg)
    }

    /// Canonicalized allow-list roots that exist on disk.
    pub fn canonical_roots(&self) -> Vec<PathBuf> {
        self.allowed_roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .collect()
    }
}

/// Shared pause flag written by the TUI (`p` key) and read by the server on
/// every request, so pausing takes effect without a restart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SharedState {
    #[serde(default)]
    pub paused: bool,
}

pub fn state_path_for(config_path: &Path) -> PathBuf {
    let mut p = config_path.to_path_buf();
    p.set_extension("state.json");
    p
}

pub fn load_shared_state(path: &Path) -> SharedState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_shared_state(path: &Path, state: &SharedState) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(state)?)?;
    Ok(())
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub state_path: PathBuf,
}

impl AppState {
    pub fn new(config: Config, config_path: &Path) -> Self {
        Self {
            config: Arc::new(config),
            state_path: state_path_for(config_path),
        }
    }
    pub fn is_paused(&self) -> bool {
        self.config.paused || load_shared_state(&self.state_path).paused
    }
    fn audit(&self, op: &str, path: &str, result: &str) {
        // Append-only JSONL. Never logs the token or file contents.
        let entry = serde_json::json!({
            "ts": chrono::Utc::now().to_rfc3339(),
            "op": op,
            "path": path,
            "result": result,
        });
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.config.audit_log)
        {
            let _ = writeln!(f, "{entry}");
        }
    }
}

/// Constant-time token comparison (lengths are not secret).
pub fn token_matches(provided: &str, expected: &str) -> bool {
    let (a, b) = (provided.as_bytes(), expected.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn authorized(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| token_matches(t.trim(), expected))
        .unwrap_or(false)
}

#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    Relative,
    NotFound,
    OutsideAllowList,
}

/// Resolve a requested path against the allow-list.
///
/// Rules: the path must be absolute, must exist, and after canonicalization
/// (which resolves `..` and symlinks) must live inside an allowed root.
pub fn resolve_allowed(requested: &str, roots: &[PathBuf]) -> Result<PathBuf, PathError> {
    let path = Path::new(requested);
    if !path.is_absolute() {
        return Err(PathError::Relative);
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| PathError::NotFound)?;
    if roots.iter().any(|r| canonical.starts_with(r)) {
        Ok(canonical)
    } else {
        Err(PathError::OutsideAllowList)
    }
}

fn err(status: StatusCode, msg: &str) -> impl IntoResponse {
    (status, Json(serde_json::json!({ "error": msg })))
}

#[derive(Deserialize)]
struct PathQuery {
    path: String,
}

async fn health() -> impl IntoResponse {
    // Deliberately minimal: no version details, no paths, no state.
    Json(serde_json::json!({ "ok": true }))
}

async fn status(State(state): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if !authorized(&headers, &state.config.token) {
        return err(StatusCode::UNAUTHORIZED, "missing or invalid token").into_response();
    }
    Json(serde_json::json!({
        "name": "musebridge",
        "version": env!("CARGO_PKG_VERSION"),
        "read_only": true,
        "paused": state.is_paused(),
        "allowed_roots": state.config.canonical_roots(),
        "max_read_bytes": state.config.max_read_bytes,
    }))
    .into_response()
}

fn guard(
    state: &AppState,
    headers: &HeaderMap,
    op: &str,
    path: &str,
) -> Option<axum::response::Response> {
    if !authorized(headers, &state.config.token) {
        state.audit(op, path, "unauthorized");
        return Some(err(StatusCode::UNAUTHORIZED, "missing or invalid token").into_response());
    }
    if state.is_paused() {
        state.audit(op, path, "paused");
        return Some(err(StatusCode::FORBIDDEN, "access is paused").into_response());
    }
    None
}

fn resolve_or_error(
    state: &AppState,
    op: &str,
    requested: &str,
) -> Result<PathBuf, axum::response::Response> {
    let roots = state.config.canonical_roots();
    resolve_allowed(requested, &roots).map_err(|e| {
        let (status, msg, result) = match e {
            PathError::Relative => (
                StatusCode::BAD_REQUEST,
                "path must be absolute",
                "relative_path",
            ),
            PathError::NotFound => (StatusCode::NOT_FOUND, "path not found", "not_found"),
            PathError::OutsideAllowList => (
                StatusCode::FORBIDDEN,
                "path is outside the allowed folders",
                "outside_allowlist",
            ),
        };
        state.audit(op, requested, result);
        err(status, msg).into_response()
    })
}

async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, "list", &q.path) {
        return r;
    }
    let dir = match resolve_or_error(&state, "list", &q.path) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !dir.is_dir() {
        state.audit("list", &q.path, "not_a_directory");
        return err(StatusCode::BAD_REQUEST, "path is not a directory").into_response();
    }
    let mut entries = Vec::new();
    match std::fs::read_dir(&dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                let meta = entry.metadata().ok();
                entries.push(serde_json::json!({
                    "name": entry.file_name().to_string_lossy(),
                    "path": entry.path(),
                    "is_dir": meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                    "size": meta.map(|m| m.len()),
                }));
            }
        }
        Err(_) => {
            state.audit("list", &q.path, "io_error");
            return err(StatusCode::INTERNAL_SERVER_ERROR, "cannot list directory").into_response();
        }
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    state.audit("list", &q.path, "ok");
    Json(serde_json::json!({ "path": dir, "entries": entries })).into_response()
}

async fn read_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, "read", &q.path) {
        return r;
    }
    let file = match resolve_or_error(&state, "read", &q.path) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !file.is_file() {
        state.audit("read", &q.path, "not_a_file");
        return err(StatusCode::BAD_REQUEST, "path is not a file").into_response();
    }
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    if size > state.config.max_read_bytes {
        state.audit("read", &q.path, "too_large");
        return err(StatusCode::PAYLOAD_TOO_LARGE, "file exceeds max_read_bytes").into_response();
    }
    match std::fs::read(&file) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(content) => {
                state.audit("read", &q.path, "ok");
                Json(serde_json::json!({
                    "path": file,
                    "size": size,
                    "content": content,
                }))
                .into_response()
            }
            Err(_) => {
                state.audit("read", &q.path, "binary");
                err(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "file is not valid UTF-8 text",
                )
                .into_response()
            }
        },
        Err(_) => {
            state.audit("read", &q.path, "io_error");
            err(StatusCode::INTERNAL_SERVER_ERROR, "cannot read file").into_response()
        }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/status", get(status))
        .route("/v1/list", get(list))
        .route("/v1/read", get(read_file))
        .with_state(state)
}

pub async fn serve(config: Config, config_path: &Path) -> Result<()> {
    let bind = config.bind.clone();
    let roots = config.canonical_roots();
    if roots.is_empty() {
        eprintln!("warning: no existing allowed_roots in config; every list/read will be rejected");
    }
    let state = AppState::new(config, config_path);
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("cannot bind {bind}"))?;
    println!(
        "musebridge {} listening on http://{bind} (read-only)",
        env!("CARGO_PKG_VERSION")
    );
    println!("allowed folders: {}", roots.len());
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// Generate a random hex token (32 bytes = 64 hex chars).
pub fn generate_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_comparison() {
        assert!(token_matches("abc123", "abc123"));
        assert!(!token_matches("abc124", "abc123"));
        assert!(!token_matches("abc12", "abc123"));
        assert!(!token_matches("", "abc123"));
    }
}
