//! Muse Codex core: configuration, path safety, audit log and HTTP API.
//!
//! Architecture: the brain (your Muse) lives in the cloud and decides;
//! the hands (this app) execute locally on the PC, so work that can be
//! done in one local pass — tree walks, text search, batch reads — is a
//! single request instead of a round trip per file over the tunnel.
//!
//! Still intentionally read-only: no write, delete or execute endpoint.
//! Those arrive with in-window approval (v0.3 writing, v0.4 commands).
//! See `docs/ARCHITECTURE.md`.

use anyhow::{Context, Result};
use axum::{
    extract::{ConnectInfo, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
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
    /// The only folders Muse Codex may read. Absolute paths.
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
    PathBuf::from("musecodex-audit.jsonl")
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

    pub fn new_default() -> Self {
        Self {
            bind: default_bind(),
            token: generate_token(),
            allowed_roots: Vec::new(),
            max_read_bytes: default_max_read(),
            paused: false,
            audit_log: default_audit(),
        }
    }

    /// Save to TOML, preserving any unknown keys already in the file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut table: toml::Table = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .unwrap_or_default();
        table.insert("bind".into(), toml::Value::String(self.bind.clone()));
        table.insert("token".into(), toml::Value::String(self.token.clone()));
        table.insert(
            "allowed_roots".into(),
            toml::Value::Array(
                self.allowed_roots
                    .iter()
                    .map(|r| toml::Value::String(r.to_string_lossy().into_owned()))
                    .collect(),
            ),
        );
        table.insert(
            "max_read_bytes".into(),
            toml::Value::Integer(self.max_read_bytes as i64),
        );
        table.insert("paused".into(), toml::Value::Boolean(self.paused));
        table.insert(
            "audit_log".into(),
            toml::Value::String(self.audit_log.to_string_lossy().into_owned()),
        );
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, toml::to_string_pretty(&table)?)
            .with_context(|| format!("cannot write config {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn add_root(&mut self, input: &str) -> Result<PathBuf> {
        let root = validate_folder(input)?;
        if !self.allowed_roots.contains(&root) {
            self.allowed_roots.push(root.clone());
        }
        Ok(root)
    }

    pub fn remove_root(&mut self, index: usize) -> Option<PathBuf> {
        if index < self.allowed_roots.len() {
            Some(self.allowed_roots.remove(index))
        } else {
            None
        }
    }

    pub fn set_bind(&mut self, input: &str) -> Result<SocketAddr> {
        let addr = validate_bind(input)?;
        self.bind = addr.to_string();
        Ok(addr)
    }

    pub fn regenerate_token(&mut self) -> String {
        self.token = generate_token();
        self.token.clone()
    }

    /// Canonicalized allow-list roots that exist on disk.
    pub fn canonical_roots(&self) -> Vec<PathBuf> {
        self.allowed_roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .collect()
    }
}

/// Config file that lives next to the executable, so double-clicking the
/// .exe (or a shortcut to it) always finds/creates the same config.
pub fn default_config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("musecodex.toml")))
        .unwrap_or_else(|| PathBuf::from("musecodex.toml"))
}

/// Load the config, creating it with a fresh token and sensible defaults
/// when it does not exist yet. Returns (config, created).
pub fn ensure_config(path: &Path) -> Result<(Config, bool)> {
    // Smooth migration from MuseBridge (<= v0.1.1): if the old
    // musebridge.toml sits next to the executable and the new config does
    // not exist yet, adopt it so token and folders are preserved.
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let legacy = dir.join("musebridge.toml");
            if legacy.exists() && std::fs::rename(&legacy, path).is_err() {
                let _ = std::fs::copy(&legacy, path);
            }
        }
    }
    if path.exists() {
        Ok((Config::load(path)?, false))
    } else {
        let cfg = Config::new_default();
        cfg.save(path)?;
        Ok((cfg, true))
    }
}

/// Validate a folder typed/pasted in the UI: must be an existing directory.
/// Surrounding quotes (Windows "Copy as path") are stripped.
pub fn validate_folder(input: &str) -> Result<PathBuf> {
    let cleaned = input.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        anyhow::bail!("path is empty");
    }
    let path = Path::new(cleaned);
    if !path.is_absolute() {
        anyhow::bail!("path must be absolute, e.g. C:\\Users\\you\\Documents");
    }
    let canonical =
        std::fs::canonicalize(path).with_context(|| format!("folder does not exist: {cleaned}"))?;
    if !canonical.is_dir() {
        anyhow::bail!("not a folder: {cleaned}");
    }
    Ok(canonical)
}

/// Validate a bind address typed in the UI ("IP:port").
pub fn validate_bind(input: &str) -> Result<SocketAddr> {
    let addr: SocketAddr = input
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid address, use IP:port e.g. 127.0.0.1:8765"))?;
    if addr.port() == 0 {
        anyhow::bail!("port must not be 0");
    }
    Ok(addr)
}

pub fn is_unspecified_bind(bind: &str) -> bool {
    bind.parse::<SocketAddr>()
        .map(|a| a.ip().is_unspecified())
        .unwrap_or(false)
}

/// Audit log path resolved relative to the config file, not the cwd.
pub fn audit_path(config: &Config, config_path: &Path) -> PathBuf {
    if config.audit_log.is_absolute() {
        config.audit_log.clone()
    } else {
        config_path
            .parent()
            .map(|d| d.join(&config.audit_log))
            .unwrap_or_else(|| config.audit_log.clone())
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

/// Failed-token rate limit: after this many failures from one IP inside
/// the window, that IP is blocked for the block duration. The tunnel puts
/// the bridge on the public internet (behind the token), so this is what
/// stops online brute force.
pub const AUTH_MAX_FAILURES: usize = 10;
pub const AUTH_WINDOW: Duration = Duration::from_secs(300);
pub const AUTH_BLOCK: Duration = Duration::from_secs(900);

#[derive(Default)]
pub struct AuthLimiter {
    failures: HashMap<IpAddr, Vec<Instant>>,
    blocked_until: HashMap<IpAddr, Instant>,
}

impl AuthLimiter {
    pub fn is_blocked(&mut self, ip: IpAddr, now: Instant) -> bool {
        match self.blocked_until.get(&ip) {
            Some(until) if *until > now => true,
            Some(_) => {
                self.blocked_until.remove(&ip);
                self.failures.remove(&ip);
                false
            }
            None => false,
        }
    }

    /// Record a failed attempt; returns true when this failure trips the
    /// block.
    pub fn record_failure(&mut self, ip: IpAddr, now: Instant) -> bool {
        let list = self.failures.entry(ip).or_default();
        list.retain(|t| now.duration_since(*t) < AUTH_WINDOW);
        list.push(now);
        if list.len() >= AUTH_MAX_FAILURES {
            self.blocked_until.insert(ip, now + AUTH_BLOCK);
            true
        } else {
            false
        }
    }

    pub fn record_success(&mut self, ip: IpAddr) {
        self.failures.remove(&ip);
    }
}

/// Client IP for rate limiting.
///
/// Behind the localhost.run tunnel every socket peer is 127.0.0.1, and
/// localhost.run injects `X-Forwarded-For` (documented, on by default).
/// That header is only trusted when the socket peer is loopback — i.e.
/// the request really arrived through the local tunnel endpoint or from
/// this machine — and only its LAST entry is used, because that is the
/// one the tunnel appended; anything a remote client put in the header
/// itself sits earlier in the list and cannot impersonate another IP to
/// dodge (or trigger) the block. Direct connections (e.g. Tailscale)
/// ignore the header entirely and use the socket peer.
pub fn client_ip(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    if peer.ip().is_loopback() {
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
        {
            return ip;
        }
    }
    peer.ip()
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub state_path: PathBuf,
    pub audit_log: PathBuf,
    pub auth_limiter: Arc<Mutex<AuthLimiter>>,
    pub listing_cache: Arc<Mutex<ListingCache>>,
}

/// Short-lived cache of directory listings, keyed by directory and
/// validated against the directory's modification time plus a 5 second
/// TTL. Creating, deleting or renaming an entry changes the directory
/// mtime and invalidates immediately; the TTL bounds how stale entry
/// sizes can be after an in-place file edit.
#[derive(Default)]
pub struct ListingCache {
    entries: HashMap<PathBuf, (SystemTime, Instant, serde_json::Value)>,
}

impl ListingCache {
    pub fn get(&self, dir: &Path, mtime: SystemTime) -> Option<serde_json::Value> {
        let (cached_mtime, cached_at, value) = self.entries.get(dir)?;
        if *cached_mtime == mtime && cached_at.elapsed() < Duration::from_secs(5) {
            Some(value.clone())
        } else {
            None
        }
    }

    pub fn put(&mut self, dir: PathBuf, mtime: SystemTime, value: serde_json::Value) {
        if self.entries.len() > 512 {
            self.entries.clear();
        }
        self.entries.insert(dir, (mtime, Instant::now(), value));
    }
}

impl AppState {
    pub fn new(config: Config, config_path: &Path) -> Self {
        let audit_log = audit_path(&config, config_path);
        Self {
            config: Arc::new(config),
            state_path: state_path_for(config_path),
            audit_log,
            auth_limiter: Arc::new(Mutex::new(AuthLimiter::default())),
            listing_cache: Arc::new(Mutex::new(ListingCache::default())),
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
            .open(&self.audit_log)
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

/// Token check with per-IP failure rate limiting. Audits rejections
/// (never the attempted token).
fn check_auth(
    state: &AppState,
    headers: &HeaderMap,
    peer: SocketAddr,
    op: &str,
    path: &str,
) -> Option<axum::response::Response> {
    let ip = client_ip(headers, peer);
    let now = Instant::now();
    {
        let mut limiter = state.auth_limiter.lock().unwrap();
        if limiter.is_blocked(ip, now) {
            drop(limiter);
            state.audit(op, path, "auth_blocked");
            return Some(
                err(
                    StatusCode::TOO_MANY_REQUESTS,
                    "too many failed token attempts; try again later",
                )
                .into_response(),
            );
        }
    }
    if authorized(headers, &state.config.token) {
        state.auth_limiter.lock().unwrap().record_success(ip);
        None
    } else {
        let tripped = state.auth_limiter.lock().unwrap().record_failure(ip, now);
        state.audit(
            op,
            path,
            if tripped {
                "auth_blocked"
            } else {
                "unauthorized"
            },
        );
        Some(err(StatusCode::UNAUTHORIZED, "missing or invalid token").into_response())
    }
}

async fn status(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Some(r) = check_auth(&state, &headers, peer, "status", "") {
        return r;
    }
    Json(serde_json::json!({
        "name": "musecodex",
        "version": env!("CARGO_PKG_VERSION"),
        "read_only": true,
        "paused": state.is_paused(),
        "allowed_roots": state.config.canonical_roots(),
        "max_read_bytes": state.config.max_read_bytes,
        "capabilities": ["list", "read", "tree", "search", "read_many"],
    }))
    .into_response()
}

fn guard(
    state: &AppState,
    headers: &HeaderMap,
    peer: SocketAddr,
    op: &str,
    path: &str,
) -> Option<axum::response::Response> {
    if let Some(r) = check_auth(state, headers, peer, op, path) {
        return Some(r);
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
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "list", &q.path) {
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
    let dir_mtime = std::fs::metadata(&dir)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if let Some(cached) = state.listing_cache.lock().unwrap().get(&dir, dir_mtime) {
        state.audit("list", &q.path, "ok_cached");
        return Json(serde_json::json!({ "path": dir, "entries": cached })).into_response();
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
    state.listing_cache.lock().unwrap().put(
        dir.clone(),
        dir_mtime,
        serde_json::Value::Array(entries.clone()),
    );
    state.audit("list", &q.path, "ok");
    Json(serde_json::json!({ "path": dir, "entries": entries })).into_response()
}

async fn read_file(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "read", &q.path) {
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

// ---- Local batch work ---------------------------------------------------
// The brain decides in the cloud; these endpoints let the PC do the heavy
// lifting in one pass instead of a tunnel round trip per file. Same
// token, pause, allow-list and audit rules as list/read, with hard caps.

pub const MAX_TREE_DEPTH: usize = 6;
pub const MAX_TREE_ENTRIES: usize = 2000;
pub const MAX_SEARCH_RESULTS: usize = 500;
pub const MAX_SEARCH_FILES: usize = 10_000;
pub const MAX_BATCH_FILES: usize = 50;
pub const MAX_BATCH_TOTAL_BYTES: u64 = 8 * 1024 * 1024;

fn modified_secs(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Walk `root` (already resolved inside the allow-list) breadth-first,
/// never following symlinked directories, so a link cannot smuggle the
/// walk outside the allow-list. Returns (path, depth) for every entry
/// under root, capped at `cap` entries; second value flags truncation.
fn walk(root: &Path, max_depth: usize, cap: usize) -> (Vec<(PathBuf, usize)>, bool) {
    let mut out: Vec<(PathBuf, usize)> = Vec::new();
    let mut queue: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut truncated = false;
    while let Some((dir, depth)) = queue.pop() {
        if depth >= max_depth {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            if out.len() >= cap {
                truncated = true;
                return (out, truncated);
            }
            let is_real_dir = std::fs::symlink_metadata(&child)
                .map(|m| m.is_dir() && !m.file_type().is_symlink())
                .unwrap_or(false);
            out.push((child.clone(), depth + 1));
            if is_real_dir {
                queue.push((child, depth + 1));
            }
        }
    }
    (out, truncated)
}

#[derive(Deserialize)]
struct TreeQuery {
    path: String,
    depth: Option<usize>,
}

/// Summarized folder tree in one request: names, sizes, dates.
async fn tree(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<TreeQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "tree", &q.path) {
        return r;
    }
    let dir = match resolve_or_error(&state, "tree", &q.path) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !dir.is_dir() {
        state.audit("tree", &q.path, "not_a_directory");
        return err(StatusCode::BAD_REQUEST, "path is not a directory").into_response();
    }
    let depth = q.depth.unwrap_or(3).clamp(1, MAX_TREE_DEPTH);
    let (paths, truncated) = walk(&dir, depth, MAX_TREE_ENTRIES);
    let entries: Vec<serde_json::Value> = paths
        .iter()
        .map(|(path, level)| {
            let meta = std::fs::symlink_metadata(path).ok();
            serde_json::json!({
                "path": path,
                "name": path.file_name().map(|n| n.to_string_lossy().to_string()),
                "depth": level,
                "is_dir": meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                "size": meta.as_ref().map(|m| m.len()),
                "modified": meta.as_ref().and_then(modified_secs),
            })
        })
        .collect();
    state.audit("tree", &q.path, "ok");
    Json(serde_json::json!({
        "path": dir,
        "depth": depth,
        "entries": entries,
        "truncated": truncated,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SearchQuery {
    path: String,
    q: String,
    max_results: Option<usize>,
    case_sensitive: Option<bool>,
}

/// Literal text search across an authorized folder, done locally.
/// Skips `.git`, binary files and files over max_read_bytes.
async fn search(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "search", &q.path) {
        return r;
    }
    if q.q.is_empty() || q.q.len() > 256 {
        return err(StatusCode::BAD_REQUEST, "q must be 1-256 characters").into_response();
    }
    let dir = match resolve_or_error(&state, "search", &q.path) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !dir.is_dir() {
        state.audit("search", &q.path, "not_a_directory");
        return err(StatusCode::BAD_REQUEST, "path is not a directory").into_response();
    }
    let max_results = q.max_results.unwrap_or(100).clamp(1, MAX_SEARCH_RESULTS);
    let case_sensitive = q.case_sensitive.unwrap_or(false);
    let needle = if case_sensitive {
        q.q.clone()
    } else {
        q.q.to_lowercase()
    };
    let (paths, walk_truncated) = walk(&dir, MAX_TREE_DEPTH, MAX_SEARCH_FILES);
    let mut matches: Vec<serde_json::Value> = Vec::new();
    let mut files_scanned = 0usize;
    let mut truncated = walk_truncated;
    'outer: for (path, _) in &paths {
        if path.components().any(|c| c.as_os_str() == ".git") {
            continue;
        }
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > state.config.max_read_bytes {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue; // binary
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        files_scanned += 1;
        for (i, line) in text.lines().enumerate() {
            let haystack = if case_sensitive {
                line.to_string()
            } else {
                line.to_lowercase()
            };
            if haystack.contains(&needle) {
                if matches.len() >= max_results {
                    truncated = true;
                    break 'outer;
                }
                matches.push(serde_json::json!({
                    "path": path,
                    "line": i + 1,
                    "text": line.trim().chars().take(300).collect::<String>(),
                }));
            }
        }
    }
    state.audit("search", &q.path, "ok");
    Json(serde_json::json!({
        "path": dir,
        "query": q.q,
        "matches": matches,
        "files_scanned": files_scanned,
        "truncated": truncated,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct ReadManyRequest {
    paths: Vec<String>,
}

/// Read several files in one request. Each file is checked against the
/// allow-list and size cap individually; failures are per-file results,
/// not a failed request. Every file is audited.
async fn read_many(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ReadManyRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "read_many", "") {
        return r;
    }
    if req.paths.is_empty() || req.paths.len() > MAX_BATCH_FILES {
        return err(StatusCode::BAD_REQUEST, "paths must contain 1-50 entries").into_response();
    }
    let roots = state.config.canonical_roots();
    let mut results: Vec<serde_json::Value> = Vec::new();
    let mut total_bytes: u64 = 0;
    for requested in &req.paths {
        let file = match resolve_allowed(requested, &roots) {
            Ok(p) => p,
            Err(e) => {
                let (result, msg) = match e {
                    PathError::Relative => ("relative_path", "path must be absolute"),
                    PathError::NotFound => ("not_found", "path not found"),
                    PathError::OutsideAllowList => {
                        ("outside_allowlist", "path is outside the allowed folders")
                    }
                };
                state.audit("read_many", requested, result);
                results.push(serde_json::json!({
                    "path": requested, "ok": false, "error": msg,
                }));
                continue;
            }
        };
        let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        if !file.is_file() {
            state.audit("read_many", requested, "not_a_file");
            results.push(serde_json::json!({
                "path": requested, "ok": false, "error": "path is not a file",
            }));
            continue;
        }
        if size > state.config.max_read_bytes {
            state.audit("read_many", requested, "too_large");
            results.push(serde_json::json!({
                "path": requested, "ok": false, "error": "file exceeds max_read_bytes",
            }));
            continue;
        }
        if total_bytes + size > MAX_BATCH_TOTAL_BYTES {
            state.audit("read_many", requested, "batch_too_large");
            results.push(serde_json::json!({
                "path": requested, "ok": false, "error": "batch total size limit reached",
            }));
            continue;
        }
        match std::fs::read(&file).map(String::from_utf8) {
            Ok(Ok(content)) => {
                total_bytes += size;
                state.audit("read_many", requested, "ok");
                results.push(serde_json::json!({
                    "path": file, "ok": true, "size": size, "content": content,
                }));
            }
            Ok(Err(_)) => {
                state.audit("read_many", requested, "binary");
                results.push(serde_json::json!({
                    "path": requested, "ok": false, "error": "file is not valid UTF-8 text",
                }));
            }
            Err(_) => {
                state.audit("read_many", requested, "io_error");
                results.push(serde_json::json!({
                    "path": requested, "ok": false, "error": "cannot read file",
                }));
            }
        }
    }
    Json(serde_json::json!({ "results": results })).into_response()
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/status", get(status))
        .route("/v1/list", get(list))
        .route("/v1/read", get(read_file))
        .route("/v1/tree", get(tree))
        .route("/v1/search", get(search))
        .route("/v1/read-many", post(read_many))
        .with_state(state)
}

pub async fn serve(config: Config, config_path: &Path) -> Result<()> {
    serve_with_shutdown(config, config_path, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

pub async fn serve_with_shutdown<F>(config: Config, config_path: &Path, shutdown: F) -> Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let bind = config.bind.clone();
    validate_bind(&bind)?;
    let roots = config.canonical_roots();
    if roots.is_empty() {
        eprintln!("warning: no existing allowed_roots in config; every list/read will be rejected");
    }
    let state = AppState::new(config, config_path);
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("cannot bind {bind}"))?;
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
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

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "musecodex-lib-test-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ensure_config_creates_then_loads() {
        let dir = temp_dir("ensure");
        let path = dir.join("musecodex.toml");
        let (cfg, created) = ensure_config(&path).unwrap();
        assert!(created);
        assert!(path.exists());
        assert_eq!(cfg.token.len(), 64);
        assert_eq!(cfg.bind, DEFAULT_BIND);
        let (again, created_again) = ensure_config(&path).unwrap();
        assert!(!created_again);
        assert_eq!(again.token, cfg.token);
    }

    #[test]
    fn ensure_config_migrates_legacy_musebridge_toml() {
        let dir = temp_dir("migrate");
        let legacy = dir.join("musebridge.toml");
        let mut cfg = Config::new_default();
        cfg.token = "legacy-token-1234567890".into();
        cfg.save(&legacy).unwrap();
        let path = dir.join("musecodex.toml");
        let (loaded, created) = ensure_config(&path).unwrap();
        assert!(!created);
        assert_eq!(loaded.token, "legacy-token-1234567890");
        assert!(path.exists());
        assert!(!legacy.exists());
    }

    #[test]
    fn save_and_reload_roots_and_bind_preserving_unknown_keys() {
        let dir = temp_dir("save");
        let folder = dir.join("docs");
        std::fs::create_dir_all(&folder).unwrap();
        let path = dir.join("musecodex.toml");
        std::fs::write(&path, "custom_key = \"keep-me\"\n").unwrap();
        let mut cfg = Config::new_default();
        cfg.add_root(&folder.to_string_lossy()).unwrap();
        cfg.set_bind("100.64.1.2:9000").unwrap();
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("keep-me"));
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.bind, "100.64.1.2:9000");
        assert_eq!(loaded.allowed_roots.len(), 1);
        assert_eq!(
            loaded.allowed_roots[0],
            std::fs::canonicalize(&folder).unwrap()
        );
    }

    #[test]
    fn auth_limiter_blocks_after_max_failures_and_recovers() {
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let other: IpAddr = "203.0.113.8".parse().unwrap();
        let mut limiter = AuthLimiter::default();
        let t0 = Instant::now();
        for i in 0..AUTH_MAX_FAILURES - 1 {
            assert!(!limiter.record_failure(ip, t0 + Duration::from_secs(i as u64)));
            assert!(!limiter.is_blocked(ip, t0));
        }
        assert!(limiter.record_failure(ip, t0 + Duration::from_secs(60)));
        assert!(limiter.is_blocked(ip, t0 + Duration::from_secs(61)));
        // Other IPs are unaffected.
        assert!(!limiter.is_blocked(other, t0));
        // Block expires after AUTH_BLOCK.
        let after = t0 + Duration::from_secs(60) + AUTH_BLOCK + Duration::from_secs(1);
        assert!(!limiter.is_blocked(ip, after));
        // Old failures outside the window do not accumulate.
        let mut limiter = AuthLimiter::default();
        for i in 0..AUTH_MAX_FAILURES {
            let at = t0 + AUTH_WINDOW * (i as u32 + 1);
            assert!(!limiter.record_failure(ip, at));
        }
        // Success clears the failure count.
        let mut limiter = AuthLimiter::default();
        for _ in 0..AUTH_MAX_FAILURES - 1 {
            limiter.record_failure(ip, t0);
        }
        limiter.record_success(ip);
        assert!(!limiter.record_failure(ip, t0));
    }

    #[test]
    fn client_ip_trusts_forwarded_for_only_from_loopback() {
        let peer: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(client_ip(&headers, peer).to_string(), "127.0.0.1");
        headers.insert("x-forwarded-for", "198.51.100.9".parse().unwrap());
        assert_eq!(client_ip(&headers, peer).to_string(), "198.51.100.9");
        // A client-supplied entry sits before the one the tunnel appends;
        // only the last entry counts, so it cannot be spoofed.
        headers.insert(
            "x-forwarded-for",
            "203.0.113.66, 198.51.100.9".parse().unwrap(),
        );
        assert_eq!(client_ip(&headers, peer).to_string(), "198.51.100.9");
        headers.insert("x-forwarded-for", "garbage".parse().unwrap());
        assert_eq!(client_ip(&headers, peer).to_string(), "127.0.0.1");
        // Direct (non-loopback) peers cannot use the header at all.
        let direct: SocketAddr = "100.64.0.7:5000".parse().unwrap();
        headers.insert("x-forwarded-for", "198.51.100.9".parse().unwrap());
        assert_eq!(client_ip(&headers, direct).to_string(), "100.64.0.7");
    }

    #[test]
    fn listing_cache_invalidates_on_mtime_change() {
        let mut cache = ListingCache::default();
        let dir = PathBuf::from("/some/dir");
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(2000);
        assert!(cache.get(&dir, t0).is_none());
        cache.put(dir.clone(), t0, serde_json::json!([{"name": "a.txt"}]));
        assert!(cache.get(&dir, t0).is_some());
        // Directory changed (file created/renamed): stale entry refused.
        assert!(cache.get(&dir, t1).is_none());
    }

    #[test]
    fn invalid_folder_and_bind_rejected() {
        assert!(validate_folder("/definitely/not/here/musecodex").is_err());
        assert!(validate_folder("relative/path").is_err());
        assert!(validate_folder("").is_err());
        assert!(validate_bind("not-an-address").is_err());
        assert!(validate_bind("127.0.0.1:0").is_err());
        assert!(validate_bind("127.0.0.1:8765").is_ok());
        assert!(is_unspecified_bind("0.0.0.0:8765"));
        assert!(!is_unspecified_bind("127.0.0.1:8765"));
    }
}
