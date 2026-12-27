//! Muse Codex core: configuration, path safety, audit log and HTTP API.
//!
//! Architecture: the brain (your Muse) lives in the cloud and decides;
//! the hands (this app) execute locally on the PC, so work that can be
//! done in one local pass — tree walks, text search, batch reads — is a
//! single request instead of a round trip per file over the tunnel.
//!
//! Writing happens only through proposals: the Muse proposes, the user
//! approves or rejects in the window, and only then is anything written
//! (with a backup first; deletes go to the app trash). Commands follow
//! the same proposal flow and only run locally after approval (or under
//! the user's permission settings), with captured output and audit.
//!
//! Chat is an order inbox: the user writes in the window, messages are
//! stored locally, the Muse reads pending orders over the API and
//! replies back into the same chat.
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
    /// Address to listen on. Always 127.0.0.1: `tailscale serve`
    /// proxies the private https name to localhost, so binding the
    /// 100.x tailnet address leaves serve pointing at nothing (502).
    /// A saved non-loopback bind is migrated back on load.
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
    /// Last time each project (allowed root) was opened in the editor,
    /// keyed by path, unix seconds. Display only.
    #[serde(default)]
    pub project_last_used: HashMap<String, i64>,
    /// Permission mode: "ask" (approve every change), "rules" (ask,
    /// unless an always-allow rule matches) or "full" (automatic, no
    /// confirmation). Allow-list, backups, trash, audit and pause apply
    /// in every mode; full approval never jumps the allow-list.
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    #[serde(default)]
    pub always_allow: Vec<AllowRule>,
    /// Per-project permission mode override, keyed by project path.
    #[serde(default)]
    pub project_permission_modes: HashMap<String, String>,
    /// Connect over Tailscale automatically when the app opens
    /// (v0.6). On by default: pressing Connect is a first-time step.
    #[serde(default = "default_true")]
    pub auto_connect: bool,
    /// The user pressed Disconnect: remember that choice and do not
    /// auto-connect again until they press Connect themselves.
    #[serde(default)]
    pub user_disconnected: bool,
    /// A connection has succeeded at least once. `None` means the
    /// config predates v0.6, i.e. the user already connected with an
    /// older version, so auto-connect applies right away; a fresh
    /// config starts as `Some(false)` and the first Connect is manual.
    #[serde(default)]
    pub has_connected_once: Option<bool>,
    /// Start Muse Codex when Windows starts (HKCU Run entry,
    /// per user, no admin). Applied by the GUI.
    #[serde(default)]
    pub start_with_windows: bool,
    /// When started with Windows, open minimized to the taskbar.
    #[serde(default)]
    pub start_minimized: bool,
    /// Interface theme: "dark" (default, Claude-style) or "light"
    /// (warm cream).
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Optional email wake-up: when the user sends an order in the
    /// chat, the app emails their Muse so it checks the inbox right
    /// away instead of waiting for its next scheduled look. Off and
    /// empty by default; nothing is sent until the user fills this in.
    #[serde(default)]
    pub email_notify: EmailNotify,
}

/// SMTP settings for the email wake-up. The app password lives only
/// in this local config file and is only ever sent, over TLS, to
/// the SMTP server the user configured here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmailNotify {
    #[serde(default)]
    pub enabled: bool,
    /// The Muse's own email address (e.g. name@muse.ai).
    #[serde(default)]
    pub muse_email: String,
    #[serde(default)]
    pub smtp_host: String,
    /// 587 (STARTTLS) or 465 (implicit TLS). Plaintext SMTP is
    /// never used, so the app password is never sent in the clear.
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    #[serde(default)]
    pub smtp_username: String,
    /// App password for the SMTP account, stored locally only.
    #[serde(default)]
    pub smtp_password: String,
    /// Sender address; must be an address the SMTP account may
    /// send from, and ideally one the user verified with Muse so
    /// the wake-up counts as their own request.
    #[serde(default)]
    pub from_email: String,
}

fn default_smtp_port() -> u16 {
    587
}

impl Default for EmailNotify {
    fn default() -> Self {
        Self {
            enabled: false,
            muse_email: String::new(),
            smtp_host: String::new(),
            smtp_port: default_smtp_port(),
            smtp_username: String::new(),
            smtp_password: String::new(),
            from_email: String::new(),
        }
    }
}

impl EmailNotify {
    /// Ready to send: switched on and every field filled in.
    pub fn is_ready(&self) -> bool {
        self.enabled && self.validate().is_ok()
    }

    pub fn validate(&self) -> Result<()> {
        fn email_ok(value: &str) -> bool {
            let value = value.trim();
            !value.is_empty()
                && !value.chars().any(|c| c.is_whitespace() || c.is_control())
                && value.matches('@').count() == 1
                && !value.starts_with('@')
                && !value.ends_with('@')
                && value.rsplit('@').next().is_some_and(|d| d.contains('.'))
        }
        if !email_ok(&self.muse_email) {
            anyhow::bail!("pon el correo de tu Muse, por ejemplo nombre@muse.ai");
        }
        if !email_ok(&self.from_email) {
            anyhow::bail!("pon tu correo remitente, el de la cuenta SMTP");
        }
        let host = self.smtp_host.trim();
        if host.is_empty()
            || host.contains("://")
            || host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '/')
        {
            anyhow::bail!("pon el servidor SMTP, por ejemplo smtp.gmail.com");
        }
        if !matches!(self.smtp_port, 587 | 465) {
            anyhow::bail!("el puerto SMTP debe ser 587 (STARTTLS) o 465 (TLS)");
        }
        if self.smtp_username.trim().is_empty() {
            anyhow::bail!("pon el usuario SMTP, normalmente tu correo");
        }
        if self.smtp_password.is_empty() {
            anyhow::bail!("pon la contraseña de aplicación de tu correo");
        }
        Ok(())
    }
}

fn default_theme() -> String {
    "dark".into()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AllowRule {
    /// "write", "edit", "delete" or "command" (v0.5).
    pub kind: String,
    /// Project folder the rule applies to.
    pub root: PathBuf,
}

fn default_permission_mode() -> String {
    "ask".into()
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
        let mut cfg: Config = toml::from_str(&text).context("invalid config TOML")?;
        if cfg.token.trim().len() < 16 {
            anyhow::bail!("token in config is too short (minimum 16 characters)");
        }
        cfg.normalize();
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
            project_last_used: HashMap::new(),
            permission_mode: default_permission_mode(),
            always_allow: Vec::new(),
            project_permission_modes: HashMap::new(),
            auto_connect: true,
            user_disconnected: false,
            has_connected_once: Some(false),
            start_with_windows: false,
            start_minimized: false,
            theme: default_theme(),
            email_notify: EmailNotify::default(),
        }
    }

    /// True once a connection has succeeded (or the config predates
    /// v0.6, which implies the user connected with an older version).
    pub fn connected_once(&self) -> bool {
        self.has_connected_once.unwrap_or(true)
    }

    /// Repair values older versions could save that break the app:
    /// a non-loopback bind (serve proxies to 127.0.0.1, so a 100.x
    /// bind answers 502 while the UI said Connected) and unknown
    /// permission modes. A saved valid mode ("full" included) is
    /// kept exactly as it was: updates never reset permissions.
    pub fn normalize(&mut self) {
        self.bind = normalize_bind(&self.bind);
        if !matches!(self.permission_mode.as_str(), "ask" | "rules" | "full") {
            self.permission_mode = default_permission_mode();
        }
        self.project_permission_modes
            .retain(|_, mode| matches!(mode.as_str(), "ask" | "rules" | "full"));
    }

    /// Auto-connect on open: setting on, user did not disconnect by
    /// hand, first manual connection already done, folders chosen.
    pub fn should_auto_connect(&self) -> bool {
        self.auto_connect
            && !self.user_disconnected
            && self.connected_once()
            && !self.canonical_roots().is_empty()
    }

    /// Save to TOML, preserving any unknown keys already in the file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut table: toml::Table = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .unwrap_or_default();
        table.insert(
            "bind".into(),
            toml::Value::String(normalize_bind(&self.bind)),
        );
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
        table.insert(
            "project_last_used".into(),
            toml::Value::Table(
                self.project_last_used
                    .iter()
                    .map(|(k, v)| (k.clone(), toml::Value::Integer(*v)))
                    .collect(),
            ),
        );
        table.insert(
            "permission_mode".into(),
            toml::Value::String(self.permission_mode.clone()),
        );
        table.insert(
            "always_allow".into(),
            toml::Value::Array(
                self.always_allow
                    .iter()
                    .map(|r| {
                        let mut t = toml::Table::new();
                        t.insert("kind".into(), toml::Value::String(r.kind.clone()));
                        t.insert(
                            "root".into(),
                            toml::Value::String(r.root.to_string_lossy().into_owned()),
                        );
                        toml::Value::Table(t)
                    })
                    .collect(),
            ),
        );
        table.insert(
            "project_permission_modes".into(),
            toml::Value::Table(
                self.project_permission_modes
                    .iter()
                    .map(|(k, v)| (k.clone(), toml::Value::String(v.clone())))
                    .collect(),
            ),
        );
        table.insert(
            "auto_connect".into(),
            toml::Value::Boolean(self.auto_connect),
        );
        table.insert(
            "user_disconnected".into(),
            toml::Value::Boolean(self.user_disconnected),
        );
        if let Some(done) = self.has_connected_once {
            table.insert("has_connected_once".into(), toml::Value::Boolean(done));
        }
        table.insert(
            "start_with_windows".into(),
            toml::Value::Boolean(self.start_with_windows),
        );
        table.insert(
            "start_minimized".into(),
            toml::Value::Boolean(self.start_minimized),
        );
        table.insert("theme".into(), toml::Value::String(self.theme.clone()));
        {
            let n = &self.email_notify;
            let mut t = toml::Table::new();
            t.insert("enabled".into(), toml::Value::Boolean(n.enabled));
            t.insert(
                "muse_email".into(),
                toml::Value::String(n.muse_email.clone()),
            );
            t.insert("smtp_host".into(), toml::Value::String(n.smtp_host.clone()));
            t.insert(
                "smtp_port".into(),
                toml::Value::Integer(i64::from(n.smtp_port)),
            );
            t.insert(
                "smtp_username".into(),
                toml::Value::String(n.smtp_username.clone()),
            );
            t.insert(
                "smtp_password".into(),
                toml::Value::String(n.smtp_password.clone()),
            );
            t.insert(
                "from_email".into(),
                toml::Value::String(n.from_email.clone()),
            );
            table.insert("email_notify".into(), toml::Value::Table(t));
        }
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

    /// Only the port is configurable; the host is always loopback.
    pub fn set_bind(&mut self, input: &str) -> Result<SocketAddr> {
        let addr = validate_bind(input)?;
        self.bind = format!("127.0.0.1:{}", addr.port());
        Ok(self.bind.parse().expect("loopback bind parses"))
    }

    pub fn regenerate_token(&mut self) -> String {
        self.token = generate_token();
        self.token.clone()
    }

    /// Effective permission mode for a path: per-project override wins.
    pub fn permission_mode_for(&self, path: &Path) -> String {
        for root in self.canonical_roots() {
            if path.starts_with(&root) {
                if let Some(mode) = self
                    .project_permission_modes
                    .get(&root.display().to_string())
                {
                    return mode.clone();
                }
            }
        }
        self.permission_mode.clone()
    }

    /// True when this action may apply without asking: full approval,
    /// or an always-allow rule for this kind inside this project.
    /// The caller must already have validated the allow-list.
    pub fn auto_approved(&self, kind: &str, path: &Path) -> bool {
        match self.permission_mode_for(path).as_str() {
            "full" => true,
            "rules" => self.always_allow.iter().any(|r| {
                r.kind == kind
                    && std::fs::canonicalize(&r.root)
                        .map(|root| path.starts_with(root))
                        .unwrap_or(false)
            }),
            _ => false,
        }
    }

    /// Canonicalized allow-list roots that exist on disk.
    pub fn canonical_roots(&self) -> Vec<PathBuf> {
        self.allowed_roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .collect()
    }
}

/// Config lives in %AppData%\MuseCodex on Windows (outside the install
/// folder, so Velopack updates never touch config, token, proposals,
/// backups or trash). Elsewhere it lives next to the executable.
pub fn default_config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata)
                .join("MuseCodex")
                .join("musecodex.toml");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("musecodex.toml")))
        .unwrap_or_else(|| PathBuf::from("musecodex.toml"))
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.to_path_buf()))
}

/// Load the config, creating it with a fresh token and sensible defaults
/// when it does not exist yet. Returns (config, created).
pub fn ensure_config(path: &Path) -> Result<(Config, bool)> {
    // Smooth migration from MuseBridge (<= v0.1.1): if the old
    // musebridge.toml sits next to the executable and the new config does
    // not exist yet, adopt it so token and folders are preserved.
    if !path.exists() {
        // Candidates, newest name first: config next to the exe (<= v0.3
        // portable installs), then the pre-rename musebridge.toml both
        // next to the exe and next to the target. Adopting preserves
        // token and folders across the move to %AppData% and updates.
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(dir) = exe_dir() {
            candidates.push(dir.join("musecodex.toml"));
            candidates.push(dir.join("musebridge.toml"));
        }
        if let Some(dir) = path.parent() {
            candidates.push(dir.join("musebridge.toml"));
        }
        for legacy in candidates {
            if legacy != path && legacy.exists() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if std::fs::rename(&legacy, path).is_ok() || std::fs::copy(&legacy, path).is_ok() {
                    break;
                }
            }
        }
    }
    if path.exists() {
        let cfg = Config::load(path)?;
        // Persist the migration (e.g. 100.x bind -> 127.0.0.1) so
        // the file on disk matches what is actually listening.
        let _ = cfg.save(path);
        Ok((cfg, false))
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

/// Force a saved bind back to loopback, keeping its port. Anything
/// unparseable or port 0 falls back to the default.
pub fn normalize_bind(bind: &str) -> String {
    match bind.trim().parse::<SocketAddr>() {
        Ok(addr) if addr.port() != 0 => format!("127.0.0.1:{}", addr.port()),
        _ => DEFAULT_BIND.to_string(),
    }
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
    pub config_path: PathBuf,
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
            config_path: config_path.to_path_buf(),
        }
    }
    pub fn is_paused(&self) -> bool {
        self.config.paused || load_shared_state(&self.state_path).paused
    }
    fn audit(&self, op: &str, path: &str, result: &str) {
        audit_append(&self.audit_log, op, path, result);
    }
}

/// Append-only JSONL audit. Never logs the token or file contents.
pub fn audit_append(audit_log: &Path, op: &str, path: &str, result: &str) {
    let entry = serde_json::json!({
        "ts": chrono::Utc::now().to_rfc3339(),
        "op": op,
        "path": path,
        "result": result,
    });
    if let Some(parent) = audit_log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(audit_log) {
        let _ = writeln!(f, "{entry}");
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
        "read_only": false,
        "paused": state.is_paused(),
        "allowed_roots": state.config.canonical_roots(),
        "max_read_bytes": state.config.max_read_bytes,
        "permission_mode": state.config.permission_mode,
        "capabilities": ["list", "read", "tree", "search", "read_many", "propose_write", "propose_edit", "propose_delete", "propose_command", "proposals", "chat_inbox", "chat_inbox_wait", "chat_reply"],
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
    let roots = state.config.canonical_roots();
    let (paths, walk_truncated) = walk(&dir, MAX_TREE_DEPTH, MAX_SEARCH_FILES);
    let mut matches: Vec<serde_json::Value> = Vec::new();
    let mut files_scanned = 0usize;
    let mut truncated = walk_truncated;
    'outer: for (path, _) in &paths {
        if path.components().any(|c| c.as_os_str() == ".git") {
            continue;
        }
        // Canonicalize every file before reading it: walk() never
        // descends into symlinked folders, but a symlinked *file*
        // inside an allowed folder could still point outside the
        // allow-list and leak its contents through search matches.
        let Ok(canonical) = std::fs::canonicalize(path) else {
            continue;
        };
        if !roots.iter().any(|r| canonical.starts_with(r)) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&canonical) else {
            continue;
        };
        if !meta.is_file() || meta.len() > state.config.max_read_bytes {
            continue;
        }
        let Ok(bytes) = std::fs::read(&canonical) else {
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

// ---- Write proposals with in-window approval ---------------------------
// The Muse never writes directly. POST /v1/write|edit|delete only create
// a proposal (with a diff) in proposals.json next to the config; the
// window shows it and the user approves or rejects. Approval writes the
// file after copying the previous version to backups/; an approved
// delete moves the file to trash/ instead of unlinking it.

pub const MAX_PROPOSAL_BYTES: usize = 1024 * 1024;
pub const MAX_PENDING_PROPOSALS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalKind {
    Write,
    Edit,
    Delete,
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalStatus {
    Pending,
    Applied,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub kind: ProposalKind,
    pub path: PathBuf,
    /// Full new content for write/edit; None for delete.
    pub content: Option<String>,
    pub summary: String,
    pub diff: String,
    pub created: String,
    pub status: ProposalStatus,
    #[serde(default)]
    pub decided: Option<String>,
    #[serde(default)]
    pub backup: Option<PathBuf>,
    /// Command proposals: exact command line and working directory.
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

pub fn proposals_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(|d| d.join("proposals.json"))
        .unwrap_or_else(|| PathBuf::from("proposals.json"))
}

static PROPOSALS_LOCK: Mutex<()> = Mutex::new(());

pub fn load_proposals(path: &Path) -> Vec<Proposal> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_proposals(path: &Path, proposals: &[Proposal]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(proposals)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Resolve a path that may not exist yet (new file, possibly in
/// folders that do not exist yet either — v0.6: writing to
/// `Project\\new_folder\\file.txt` creates `new_folder` on approval
/// instead of failing with 404). The deepest existing ancestor must
/// canonicalize inside the allow-list (so symlinks cannot smuggle the
/// path out), and every not-yet-existing component must be a plain
/// name: no `..`, no `.`, no root or prefix tricks.
pub fn resolve_writable(requested: &str, roots: &[PathBuf]) -> Result<PathBuf, PathError> {
    use std::path::Component;
    let path = Path::new(requested);
    if !path.is_absolute() {
        return Err(PathError::Relative);
    }
    if path.exists() {
        return resolve_allowed(requested, roots);
    }
    // Collect the trailing components that do not exist yet.
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut ancestor = path;
    while !ancestor.exists() {
        match ancestor.file_name() {
            Some(name) => {
                missing.push(name.to_os_string());
                ancestor = ancestor.parent().ok_or(PathError::Relative)?;
            }
            None => return Err(PathError::Relative),
        }
    }
    // Every missing component must be a plain name (file_name already
    // guarantees that for the tail, but a `..` in the middle would
    // have been swallowed by exists() checks on some platforms, so
    // verify the raw components too).
    for component in path.components() {
        if matches!(component, Component::ParentDir | Component::CurDir) {
            // A `..` that stays inside is fine only when the whole
            // path exists and canonicalizes inside (handled above);
            // for a new path it could escape, so refuse it.
            return Err(PathError::OutsideAllowList);
        }
    }
    if !ancestor.is_dir() {
        return Err(PathError::NotFound);
    }
    let canonical = std::fs::canonicalize(ancestor).map_err(|_| PathError::NotFound)?;
    if !roots.iter().any(|r| canonical.starts_with(r)) {
        return Err(PathError::OutsideAllowList);
    }
    let mut resolved = canonical;
    for name in missing.iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

/// Small line diff (LCS) for the approval window. Capped so a huge file
/// cannot make the diff itself huge.
pub fn make_diff(old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    if old_lines.len() > 2000 || new_lines.len() > 2000 {
        return format!(
            "(diff too large to show: {} lines -> {} lines)",
            old_lines.len(),
            new_lines.len()
        );
    }
    let (n, m) = (old_lines.len(), new_lines.len());
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old_lines[i] == new_lines[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut out = String::new();
    let (mut i, mut j) = (0, 0);
    let mut shown = 0usize;
    while i < n || j < m {
        if shown >= 400 {
            out.push_str("... (diff truncated)\n");
            break;
        }
        if i < n && j < m && old_lines[i] == new_lines[j] {
            // Collapse long unchanged runs.
            let mut run = 0;
            while i + run < n && j + run < m && old_lines[i + run] == new_lines[j + run] {
                run += 1;
            }
            if run > 6 {
                out.push_str(&format!(
                    "  {}\n  ... {} unchanged lines ...\n  {}\n",
                    old_lines[i],
                    run - 2,
                    old_lines[i + run - 1]
                ));
                shown += 3;
            } else {
                for k in 0..run {
                    out.push_str(&format!("  {}\n", old_lines[i + k]));
                }
                shown += run;
            }
            i += run;
            j += run;
        } else if j < m && (i >= n || dp[i][j + 1] >= dp[i + 1][j]) {
            out.push_str(&format!("+ {}\n", new_lines[j]));
            j += 1;
            shown += 1;
        } else {
            out.push_str(&format!("- {}\n", old_lines[i]));
            i += 1;
            shown += 1;
        }
    }
    if out.is_empty() {
        out.push_str("(no changes)\n");
    }
    out
}

fn create_proposal(
    state: &AppState,
    kind: ProposalKind,
    path: PathBuf,
    content: Option<String>,
    summary: String,
) -> Result<Proposal, String> {
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let diff = match &content {
        Some(new) => make_diff(&old, new),
        None => make_diff(&old, ""),
    };
    let proposal = Proposal {
        id: generate_token()[..16].to_string(),
        kind,
        path: path.clone(),
        content,
        summary,
        diff,
        created: chrono::Utc::now().to_rfc3339(),
        status: ProposalStatus::Pending,
        decided: None,
        backup: None,
        command: None,
        cwd: None,
        timeout_secs: None,
        output: None,
        exit_code: None,
    };
    let file = proposals_path(&state.config_path);
    let _lock = PROPOSALS_LOCK.lock().unwrap();
    let mut all = load_proposals(&file);
    let pending = all
        .iter()
        .filter(|p| p.status == ProposalStatus::Pending)
        .count();
    if pending >= MAX_PENDING_PROPOSALS {
        return Err("too many pending proposals; approve or reject some first".into());
    }
    all.push(proposal.clone());
    // Keep history bounded: last 200 proposals.
    if all.len() > 200 {
        let excess = all.len() - 200;
        all.drain(..excess);
    }
    save_proposals(&file, &all).map_err(|e| format!("cannot store proposal: {e:#}"))?;
    let kind_str = match kind {
        ProposalKind::Write => "write",
        ProposalKind::Edit => "edit",
        ProposalKind::Delete => "delete",
        ProposalKind::Command => "command",
    };
    state.audit(
        &format!("propose_{kind_str}"),
        &path.display().to_string(),
        "pending",
    );
    // Permission modes: full approval or a matching always-allow rule
    // applies immediately — still with backup/trash and audit, and the
    // path was already validated against the allow-list above.
    drop(_lock);
    if state.config.auto_approved(kind_str, &path) {
        match approve_proposal(&state.config, &state.config_path, &proposal.id) {
            Ok(applied) => {
                state.audit(
                    &format!("propose_{kind_str}"),
                    &path.display().to_string(),
                    "auto_approved",
                );
                return Ok(applied);
            }
            Err(e) => return Err(format!("auto-apply failed: {e:#}")),
        }
    }
    Ok(proposal)
}

#[derive(Deserialize)]
struct WriteRequest {
    path: String,
    content: String,
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Deserialize)]
struct EditRequest {
    path: String,
    old_text: String,
    new_text: String,
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Deserialize)]
struct DeleteRequest {
    path: String,
    #[serde(default)]
    summary: Option<String>,
}

fn proposal_response(result: Result<Proposal, String>) -> axum::response::Response {
    match result {
        Ok(p) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "id": p.id,
                "status": p.status,
                "path": p.path,
                "message": if p.status == ProposalStatus::Applied {
                    "Applied automatically under the user's permission settings (backup/trash and audit kept)."
                } else {
                    "Proposal created. It will only be applied if the user approves it in the Muse Codex window."
                },
            })),
        )
            .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e).into_response(),
    }
}

async fn propose_write(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<WriteRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "propose_write", &req.path) {
        return r;
    }
    if req.content.len() > MAX_PROPOSAL_BYTES {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "content exceeds 1 MiB").into_response();
    }
    let roots = state.config.canonical_roots();
    let path = match resolve_writable(&req.path, &roots) {
        Ok(p) => p,
        Err(e) => {
            state.audit("propose_write", &req.path, "rejected_path");
            let status = match e {
                PathError::Relative => StatusCode::BAD_REQUEST,
                PathError::NotFound => StatusCode::NOT_FOUND,
                PathError::OutsideAllowList => StatusCode::FORBIDDEN,
            };
            return err(status, "path is not writable inside the allowed folders").into_response();
        }
    };
    if path.is_dir() {
        return err(StatusCode::BAD_REQUEST, "path is a directory").into_response();
    }
    let summary = req
        .summary
        .unwrap_or_else(|| format!("Write {}", path.display()));
    proposal_response(create_proposal(
        &state,
        ProposalKind::Write,
        path,
        Some(req.content),
        summary,
    ))
}

async fn propose_edit(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<EditRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "propose_edit", &req.path) {
        return r;
    }
    if req.old_text.is_empty() || req.new_text.len() > MAX_PROPOSAL_BYTES {
        return err(StatusCode::BAD_REQUEST, "old_text must not be empty").into_response();
    }
    let file = match resolve_or_error(&state, "propose_edit", &req.path) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let current = match std::fs::read_to_string(&file) {
        Ok(c) => c,
        Err(_) => {
            return err(StatusCode::UNSUPPORTED_MEDIA_TYPE, "file is not UTF-8 text")
                .into_response()
        }
    };
    let occurrences = current.matches(&req.old_text).count();
    if occurrences != 1 {
        return err(
            StatusCode::CONFLICT,
            &format!("old_text occurs {occurrences} times; it must occur exactly once"),
        )
        .into_response();
    }
    let content = current.replacen(&req.old_text, &req.new_text, 1);
    if content.len() > MAX_PROPOSAL_BYTES {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "result exceeds 1 MiB").into_response();
    }
    let summary = req
        .summary
        .unwrap_or_else(|| format!("Edit {}", file.display()));
    proposal_response(create_proposal(
        &state,
        ProposalKind::Edit,
        file,
        Some(content),
        summary,
    ))
}

async fn propose_delete(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<DeleteRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "propose_delete", &req.path) {
        return r;
    }
    let file = match resolve_or_error(&state, "propose_delete", &req.path) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !file.is_file() {
        return err(
            StatusCode::BAD_REQUEST,
            "only files can be proposed for deletion",
        )
        .into_response();
    }
    let summary = req
        .summary
        .unwrap_or_else(|| format!("Delete {}", file.display()));
    proposal_response(create_proposal(
        &state,
        ProposalKind::Delete,
        file,
        None,
        summary,
    ))
}

async fn list_proposals(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Some(r) = check_auth(&state, &headers, peer, "proposals", "") {
        return r;
    }
    let all = load_proposals(&proposals_path(&state.config_path));
    let items: Vec<serde_json::Value> = all
        .iter()
        .rev()
        .take(50)
        .map(|p| {
            serde_json::json!({
                "id": p.id, "kind": p.kind, "path": p.path,
                "summary": p.summary, "status": p.status,
                "created": p.created, "decided": p.decided,
                "command": p.command, "cwd": p.cwd,
                "output": p.output, "exit_code": p.exit_code,
            })
        })
        .collect();
    Json(serde_json::json!({ "proposals": items })).into_response()
}

/// Approve a pending proposal from the window: backup first, then write;
/// deletes move to the app trash. Re-validates the path at apply time.
pub fn approve_proposal(config: &Config, config_path: &Path, id: &str) -> Result<Proposal> {
    let file = proposals_path(config_path);
    let _lock = PROPOSALS_LOCK.lock().unwrap();
    let mut all = load_proposals(&file);
    let idx = all
        .iter()
        .position(|p| p.id == id && p.status == ProposalStatus::Pending)
        .context("proposal not found or already decided")?;
    let proposal = all[idx].clone();
    let roots = config.canonical_roots();
    if proposal.kind == ProposalKind::Command {
        return approve_command(config, config_path, &file, &mut all, idx);
    }
    let target = resolve_writable(&proposal.path.display().to_string(), &roots)
        .map_err(|_| anyhow::anyhow!("path is no longer inside the allowed folders"))?;
    let dir = config_path
        .parent()
        .map(|d| d.to_path_buf())
        .unwrap_or_default();
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%.3f").to_string();
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let mut backup = None;
    let result: Result<()> = (|| {
        match proposal.kind {
            ProposalKind::Write | ProposalKind::Edit => {
                if target.exists() {
                    let backup_dir = dir.join("backups");
                    std::fs::create_dir_all(&backup_dir)?;
                    let dest = backup_dir.join(format!("{stamp}-{name}"));
                    std::fs::copy(&target, &dest)?;
                    backup = Some(dest);
                }
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let tmp = target.with_extension("musecodex-tmp");
                std::fs::write(&tmp, proposal.content.as_deref().unwrap_or(""))?;
                std::fs::rename(&tmp, &target)?;
            }
            ProposalKind::Command => unreachable!("handled above"),
            ProposalKind::Delete => {
                let trash_dir = dir.join("trash");
                std::fs::create_dir_all(&trash_dir)?;
                let dest = trash_dir.join(format!("{stamp}-{name}"));
                if std::fs::rename(&target, &dest).is_err() {
                    std::fs::copy(&target, &dest)?;
                    std::fs::remove_file(&target)?;
                }
                backup = Some(dest);
            }
        }
        Ok(())
    })();
    let audit = audit_path(config, config_path);
    match result {
        Ok(()) => {
            all[idx].status = ProposalStatus::Applied;
            all[idx].backup = backup;
            all[idx].decided = Some(chrono::Utc::now().to_rfc3339());
            save_proposals(&file, &all)?;
            audit_append(
                &audit,
                "proposal_approved",
                &target.display().to_string(),
                "applied",
            );
            Ok(all[idx].clone())
        }
        Err(e) => {
            all[idx].status = ProposalStatus::Failed;
            all[idx].decided = Some(chrono::Utc::now().to_rfc3339());
            let _ = save_proposals(&file, &all);
            audit_append(
                &audit,
                "proposal_approved",
                &target.display().to_string(),
                "failed",
            );
            Err(e)
        }
    }
}

/// Undo an applied proposal from its backup (write/edit) or trash
/// (delete). The current file, if any, is itself backed up first.
pub fn undo_proposal(config: &Config, config_path: &Path, id: &str) -> Result<Proposal> {
    let file = proposals_path(config_path);
    let _lock = PROPOSALS_LOCK.lock().unwrap();
    let mut all = load_proposals(&file);
    let idx = all
        .iter()
        .position(|p| p.id == id && p.status == ProposalStatus::Applied)
        .context("proposal not found or not applied")?;
    let proposal = all[idx].clone();
    if proposal.kind == ProposalKind::Command {
        anyhow::bail!("commands cannot be undone");
    }
    let roots = config.canonical_roots();
    let target = resolve_writable(&proposal.path.display().to_string(), &roots)
        .map_err(|_| anyhow::anyhow!("path is no longer inside the allowed folders"))?;
    match (&proposal.backup, proposal.kind) {
        (Some(backup), _) if backup.exists() => {
            if target.exists() && proposal.kind != ProposalKind::Delete {
                let dir = config_path
                    .parent()
                    .map(|d| d.to_path_buf())
                    .unwrap_or_default();
                let backup_dir = dir.join("backups");
                std::fs::create_dir_all(&backup_dir)?;
                let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%.3f").to_string();
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                std::fs::copy(&target, backup_dir.join(format!("{stamp}-pre-undo-{name}")))?;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(backup, &target)?;
        }
        (None, ProposalKind::Write) => {
            // File was created by the proposal; undo removes it to trash.
            let dir = config_path
                .parent()
                .map(|d| d.to_path_buf())
                .unwrap_or_default();
            let trash_dir = dir.join("trash");
            std::fs::create_dir_all(&trash_dir)?;
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%.3f").to_string();
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let dest = trash_dir.join(format!("{stamp}-undo-{name}"));
            if target.exists() && std::fs::rename(&target, &dest).is_err() {
                std::fs::copy(&target, &dest)?;
                std::fs::remove_file(&target)?;
            }
        }
        _ => anyhow::bail!("no backup available to undo this change"),
    }
    all[idx].status = ProposalStatus::Rejected;
    all[idx].decided = Some(chrono::Utc::now().to_rfc3339());
    save_proposals(&file, &all)?;
    audit_append(
        &audit_path(config, config_path),
        "proposal_undone",
        &target.display().to_string(),
        "undone",
    );
    Ok(all[idx].clone())
}

pub fn reject_proposal(config: &Config, config_path: &Path, id: &str) -> Result<Proposal> {
    let file = proposals_path(config_path);
    let _lock = PROPOSALS_LOCK.lock().unwrap();
    let mut all = load_proposals(&file);
    let idx = all
        .iter()
        .position(|p| p.id == id && p.status == ProposalStatus::Pending)
        .context("proposal not found or already decided")?;
    all[idx].status = ProposalStatus::Rejected;
    all[idx].decided = Some(chrono::Utc::now().to_rfc3339());
    save_proposals(&file, &all)?;
    audit_append(
        &audit_path(config, config_path),
        "proposal_rejected",
        &all[idx].path.display().to_string(),
        "rejected",
    );
    Ok(all[idx].clone())
}

// ---- Command proposals --------------------------------------------------
// Same approval flow as writes: POST /v1/command only proposes. On
// approval the command runs locally in the chosen project folder with a
// timeout, captured output (capped) and a full audit entry. Permission
// modes apply exactly as for writes; the working directory must stay
// inside the allow-list in every mode.

pub const MAX_COMMAND_CHARS: usize = 4000;
pub const MAX_COMMAND_OUTPUT_BYTES: usize = 64 * 1024;
pub const DEFAULT_COMMAND_TIMEOUT_SECS: u64 = 120;
pub const MAX_COMMAND_TIMEOUT_SECS: u64 = 600;

#[derive(Deserialize)]
struct CommandRequest {
    command: String,
    cwd: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

async fn propose_command(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CommandRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "propose_command", &req.cwd) {
        return r;
    }
    let command = req.command.trim().to_string();
    if command.is_empty() || command.chars().count() > MAX_COMMAND_CHARS {
        return err(StatusCode::BAD_REQUEST, "command must be 1-4000 characters").into_response();
    }
    let roots = state.config.canonical_roots();
    let cwd = match resolve_allowed(&req.cwd, &roots) {
        Ok(p) if p.is_dir() => p,
        Ok(_) => {
            return err(StatusCode::BAD_REQUEST, "cwd is not a directory").into_response();
        }
        Err(e) => {
            state.audit("propose_command", &req.cwd, "rejected_path");
            let status = match e {
                PathError::Relative => StatusCode::BAD_REQUEST,
                PathError::NotFound => StatusCode::NOT_FOUND,
                PathError::OutsideAllowList => StatusCode::FORBIDDEN,
            };
            return err(status, "cwd is not a folder inside the allowed folders").into_response();
        }
    };
    let timeout = req
        .timeout_secs
        .unwrap_or(DEFAULT_COMMAND_TIMEOUT_SECS)
        .clamp(1, MAX_COMMAND_TIMEOUT_SECS);
    let summary = req
        .summary
        .unwrap_or_else(|| format!("Run: {}", command.chars().take(120).collect::<String>()));
    let proposal = Proposal {
        id: generate_token()[..16].to_string(),
        kind: ProposalKind::Command,
        path: cwd.clone(),
        content: None,
        summary,
        diff: format!("$ {command}\n(in {})", cwd.display()),
        created: chrono::Utc::now().to_rfc3339(),
        status: ProposalStatus::Pending,
        decided: None,
        backup: None,
        command: Some(command),
        cwd: Some(cwd.clone()),
        timeout_secs: Some(timeout),
        output: None,
        exit_code: None,
    };
    let file = proposals_path(&state.config_path);
    {
        let _lock = PROPOSALS_LOCK.lock().unwrap();
        let mut all = load_proposals(&file);
        if all
            .iter()
            .filter(|p| p.status == ProposalStatus::Pending)
            .count()
            >= MAX_PENDING_PROPOSALS
        {
            return err(
                StatusCode::BAD_REQUEST,
                "too many pending proposals; approve or reject some first",
            )
            .into_response();
        }
        all.push(proposal.clone());
        if all.len() > 200 {
            let excess = all.len() - 200;
            all.drain(..excess);
        }
        if let Err(e) = save_proposals(&file, &all) {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("cannot store proposal: {e:#}"),
            )
            .into_response();
        }
    }
    state.audit("propose_command", &cwd.display().to_string(), "pending");
    if state.config.auto_approved("command", &cwd) {
        match approve_proposal(&state.config, &state.config_path, &proposal.id) {
            Ok(applied) => {
                state.audit(
                    "propose_command",
                    &cwd.display().to_string(),
                    "auto_approved",
                );
                return proposal_response(Ok(applied));
            }
            Err(e) => {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("auto-apply failed: {e:#}"),
                )
                .into_response()
            }
        }
    }
    proposal_response(Ok(proposal))
}

/// Run an approved command proposal. Caller holds PROPOSALS_LOCK via
/// approve_proposal; the lock is released while the command runs so the
/// window and API stay responsive, then re-acquired to store the result.
fn approve_command(
    config: &Config,
    config_path: &Path,
    file: &Path,
    all: &mut Vec<Proposal>,
    idx: usize,
) -> Result<Proposal> {
    let proposal = all[idx].clone();
    let roots = config.canonical_roots();
    let cwd = proposal
        .cwd
        .clone()
        .unwrap_or_else(|| proposal.path.clone());
    let cwd = resolve_allowed(&cwd.display().to_string(), &roots)
        .map_err(|_| anyhow::anyhow!("working folder is no longer inside the allowed folders"))?;
    if !cwd.is_dir() {
        anyhow::bail!("working folder is not a directory");
    }
    let command = proposal
        .command
        .clone()
        .context("command proposal has no command")?;
    let timeout = Duration::from_secs(
        proposal
            .timeout_secs
            .unwrap_or(DEFAULT_COMMAND_TIMEOUT_SECS)
            .clamp(1, MAX_COMMAND_TIMEOUT_SECS),
    );
    // Mark in-flight output placeholder so the window can show it runs.
    all[idx].output = Some("Running…".into());
    save_proposals(file, all)?;
    let _ = all;
    // PROPOSALS_LOCK is held by approve_proposal's caller frame; running
    // here would block other proposal operations for the whole command.
    // Commands are user-approved local work, so we accept that trade-off
    // for a simple, race-free store, bounded by the timeout.
    let (output, exit_code, timed_out) = run_command_capture(&command, &cwd, timeout);
    let mut all = load_proposals(file);
    let idx = all
        .iter()
        .position(|p| p.id == proposal.id)
        .context("proposal vanished while command ran")?;
    all[idx].output = Some(output);
    all[idx].exit_code = exit_code;
    all[idx].decided = Some(chrono::Utc::now().to_rfc3339());
    all[idx].status = if timed_out {
        ProposalStatus::Failed
    } else {
        ProposalStatus::Applied
    };
    save_proposals(file, &all)?;
    audit_append(
        &audit_path(config, config_path),
        "command_executed",
        &cwd.display().to_string(),
        if timed_out {
            "timeout"
        } else if exit_code == Some(0) {
            "exit_0"
        } else {
            "exit_nonzero"
        },
    );
    Ok(all[idx].clone())
}

fn run_command_capture(
    command: &str,
    cwd: &Path,
    timeout: Duration,
) -> (String, Option<i32>, bool) {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", command]);
        c
    };
    cmd.current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (format!("Could not start command: {e}"), None, false),
    };
    // Drain stdout/stderr on threads so a chatty command cannot deadlock
    // on a full pipe while we wait.
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = out_pipe.as_mut() {
            use std::io::Read as _;
            let _ = pipe
                .take((MAX_COMMAND_OUTPUT_BYTES + 1) as u64)
                .read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = err_pipe.as_mut() {
            use std::io::Read as _;
            let _ = pipe
                .take((MAX_COMMAND_OUTPUT_BYTES + 1) as u64)
                .read_to_end(&mut buf);
        }
        buf
    });
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    let mut text = String::from_utf8_lossy(&stdout).into_owned();
    let err_text = String::from_utf8_lossy(&stderr).into_owned();
    if !err_text.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err_text);
    }
    if text.len() > MAX_COMMAND_OUTPUT_BYTES {
        text.truncate(MAX_COMMAND_OUTPUT_BYTES);
        text.push_str("\n… (output truncated)");
    }
    if timed_out {
        text.push_str(&format!(
            "\n[Stopped after {} seconds: timeout]",
            timeout.as_secs()
        ));
    }
    if text.trim().is_empty() {
        text = "(no output)".into();
    }
    (text, status.and_then(|s| s.code()), timed_out)
}

// ---- Chat inbox ---------------------------------------------------------
// The Muse lives in the cloud and cannot be called by this app, so the
// in-app chat is an order inbox: the user writes here, messages persist
// locally in chats.json next to the config, the Muse polls
// GET /v1/inbox over Tailscale, marks orders in progress/done and
// answers with POST /v1/reply into the same chat.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Muse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Pending,
    InProgress,
    Done,
    /// Cancelled by the user in the window: never executed, and
    /// excluded from the inbox so the Muse never picks it up.
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub role: ChatRole,
    pub text: String,
    pub created: String,
    /// Order state for user messages; Muse replies are always Done.
    pub status: OrderStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub created: String,
    pub updated: String,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    /// Pinned chats stay at the top of the sidebar (v0.6.5).
    #[serde(default)]
    pub pinned: bool,
    /// Project folder this chat belongs to, for grouping in the
    /// sidebar. Display/organisation only; it grants no access.
    #[serde(default)]
    pub project: Option<String>,
}

pub fn chats_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(|d| d.join("chats.json"))
        .unwrap_or_else(|| PathBuf::from("chats.json"))
}

static CHATS_LOCK: Mutex<()> = Mutex::new(());

pub fn load_chats(path: &Path) -> Vec<Chat> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_chats(path: &Path, chats: &[Chat]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(chats)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn create_chat(config_path: &Path, title: Option<&str>) -> Result<Chat> {
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let now = chrono::Utc::now().to_rfc3339();
    let chat = Chat {
        id: generate_token()[..16].to_string(),
        title: title
            .map(|t| t.trim().chars().take(80).collect::<String>())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "New chat".into()),
        created: now.clone(),
        updated: now,
        messages: Vec::new(),
        pinned: false,
        project: None,
    };
    chats.push(chat.clone());
    if chats.len() > 100 {
        let excess = chats.len() - 100;
        chats.drain(..excess);
    }
    save_chats(&file, &chats)?;
    Ok(chat)
}

pub fn delete_chat(config_path: &Path, chat_id: &str) -> Result<()> {
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let before = chats.len();
    chats.retain(|c| c.id != chat_id);
    if chats.len() == before {
        anyhow::bail!("chat not found");
    }
    save_chats(&file, &chats)
}

fn with_chat<T>(
    config_path: &Path,
    chat_id: &str,
    change: impl FnOnce(&mut Chat) -> Result<T>,
) -> Result<T> {
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let chat = chats
        .iter_mut()
        .find(|c| c.id == chat_id)
        .context("chat not found")?;
    let out = change(chat)?;
    chat.updated = chrono::Utc::now().to_rfc3339();
    save_chats(&file, &chats)?;
    Ok(out)
}

pub fn rename_chat(config_path: &Path, chat_id: &str, title: &str) -> Result<()> {
    let title: String = title.trim().chars().take(80).collect();
    if title.is_empty() {
        anyhow::bail!("el nombre no puede estar vacío");
    }
    with_chat(config_path, chat_id, |chat| {
        chat.title = title;
        Ok(())
    })
}

pub fn set_chat_pinned(config_path: &Path, chat_id: &str, pinned: bool) -> Result<()> {
    with_chat(config_path, chat_id, |chat| {
        chat.pinned = pinned;
        Ok(())
    })
}

pub fn set_chat_project(config_path: &Path, chat_id: &str, project: Option<&str>) -> Result<()> {
    let project = project.map(str::to_string);
    with_chat(config_path, chat_id, |chat| {
        chat.project = project;
        Ok(())
    })
}

/// Duplicate a chat with fresh ids. Pending orders become Done in
/// the copy so duplicating never re-runs an order.
pub fn duplicate_chat(config_path: &Path, chat_id: &str) -> Result<Chat> {
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let source = chats
        .iter()
        .find(|c| c.id == chat_id)
        .context("chat not found")?
        .clone();
    let now = chrono::Utc::now().to_rfc3339();
    let copy = Chat {
        id: generate_token()[..16].to_string(),
        title: format!("{} (copia)", source.title),
        created: now.clone(),
        updated: now,
        messages: source
            .messages
            .into_iter()
            .map(|mut m| {
                m.id = generate_token()[..16].to_string();
                if m.role == ChatRole::User
                    && matches!(m.status, OrderStatus::Pending | OrderStatus::InProgress)
                {
                    m.status = OrderStatus::Done;
                }
                m
            })
            .collect(),
        pinned: false,
        project: source.project,
    };
    chats.push(copy.clone());
    if chats.len() > 100 {
        let excess = chats.len() - 100;
        chats.drain(..excess);
    }
    save_chats(&file, &chats)?;
    Ok(copy)
}

/// The chat as Markdown, for Export in the window.
pub fn export_chat_markdown(chat: &Chat) -> String {
    let mut out = format!("# {}\n\n", chat.title);
    if let Some(project) = &chat.project {
        out.push_str(&format!("Proyecto: `{project}`\n\n"));
    }
    for message in &chat.messages {
        let who = match message.role {
            ChatRole::User => "Tú",
            ChatRole::Muse => "Tu Muse",
        };
        out.push_str(&format!("## {who}\n\n{}\n\n", message.text));
    }
    out
}

/// Append a user order from the window. The first message names the chat.
pub fn add_user_message(config_path: &Path, chat_id: &str, text: &str) -> Result<ChatMessage> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 8000 {
        anyhow::bail!("message must be 1-8000 characters");
    }
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let chat = chats
        .iter_mut()
        .find(|c| c.id == chat_id)
        .context("chat not found")?;
    if chat.messages.is_empty() && chat.title == "New chat" {
        // First message names the chat, unless the user already
        // renamed it by hand.
        chat.title = text.chars().take(48).collect();
    }
    let message = ChatMessage {
        id: generate_token()[..16].to_string(),
        role: ChatRole::User,
        text: text.to_string(),
        created: chrono::Utc::now().to_rfc3339(),
        status: OrderStatus::Pending,
    };
    chat.messages.push(message.clone());
    chat.updated = chrono::Utc::now().to_rfc3339();
    save_chats(&file, &chats)?;
    Ok(message)
}

fn add_muse_reply(
    config_path: &Path,
    chat_id: &str,
    text: &str,
    in_reply_to: Option<&str>,
) -> Result<ChatMessage> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 16000 {
        anyhow::bail!("reply must be 1-16000 characters");
    }
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let chat = chats
        .iter_mut()
        .find(|c| c.id == chat_id)
        .context("chat not found")?;
    if let Some(message_id) = in_reply_to {
        for message in chat.messages.iter_mut() {
            // A cancelled order stays cancelled even if a reply
            // races in afterwards.
            if message.id == message_id
                && matches!(
                    message.status,
                    OrderStatus::Pending | OrderStatus::InProgress
                )
            {
                message.status = OrderStatus::Done;
            }
        }
    }
    let message = ChatMessage {
        id: generate_token()[..16].to_string(),
        role: ChatRole::Muse,
        text: text.to_string(),
        created: chrono::Utc::now().to_rfc3339(),
        status: OrderStatus::Done,
    };
    chat.messages.push(message.clone());
    chat.updated = chrono::Utc::now().to_rfc3339();
    save_chats(&file, &chats)?;
    Ok(message)
}

fn set_order_status(config_path: &Path, message_id: &str, status: OrderStatus) -> Result<()> {
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    for chat in chats.iter_mut() {
        for message in chat.messages.iter_mut() {
            if message.id == message_id && message.role == ChatRole::User {
                // Done and Cancelled are final: an ack racing in
                // after the user cancelled must not resurrect the
                // order into the inbox.
                if matches!(message.status, OrderStatus::Done | OrderStatus::Cancelled)
                    && message.status != status
                {
                    anyhow::bail!("order already finished");
                }
                message.status = status;
                chat.updated = chrono::Utc::now().to_rfc3339();
                return save_chats(&file, &chats);
            }
        }
    }
    anyhow::bail!("message not found")
}

/// Cancel a pending or in-progress order from the window. The order
/// stays in the chat marked Cancelled, the composer unlocks, and
/// pending_orders() no longer returns it, so the Muse never runs it.
pub fn cancel_order(config_path: &Path, chat_id: &str, message_id: &str) -> Result<()> {
    let _lock = CHATS_LOCK.lock().unwrap();
    let file = chats_path(config_path);
    let mut chats = load_chats(&file);
    let chat = chats
        .iter_mut()
        .find(|c| c.id == chat_id)
        .context("chat not found")?;
    let message = chat
        .messages
        .iter_mut()
        .find(|m| m.id == message_id && m.role == ChatRole::User)
        .context("message not found")?;
    if !matches!(
        message.status,
        OrderStatus::Pending | OrderStatus::InProgress
    ) {
        anyhow::bail!("order already finished");
    }
    message.status = OrderStatus::Cancelled;
    chat.updated = chrono::Utc::now().to_rfc3339();
    save_chats(&file, &chats)
}

/// Pending and in-progress user orders, oldest first.
async fn chat_inbox(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "chat_inbox", "") {
        return r;
    }
    let orders = pending_orders(&state.config_path);
    state.audit("chat_inbox", "", "ok");
    Json(serde_json::json!({ "orders": orders })).into_response()
}

fn pending_orders(config_path: &Path) -> Vec<serde_json::Value> {
    let chats = load_chats(&chats_path(config_path));
    let mut orders = Vec::new();
    for chat in &chats {
        for message in &chat.messages {
            if message.role == ChatRole::User
                && matches!(
                    message.status,
                    OrderStatus::Pending | OrderStatus::InProgress
                )
            {
                orders.push(serde_json::json!({
                    "chat_id": chat.id,
                    "chat_title": chat.title,
                    "message_id": message.id,
                    "text": message.text,
                    "created": message.created,
                    "status": message.status,
                }));
            }
        }
    }
    orders
}

#[derive(Deserialize)]
struct WaitQuery {
    #[serde(default)]
    timeout: Option<u64>,
}

/// Long-polling: hold the request up to 25 s and answer the moment an
/// order is pending, so a watching Muse reacts in seconds instead of
/// hammering /v1/inbox. There is no public webhook into a personal
/// Muse (checked 2026-12-27), so this is the honest near-instant path:
/// the Muse keeps one wait open while it is watching, and otherwise
/// checks the inbox on its own schedule.
async fn chat_inbox_wait(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<WaitQuery>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "chat_inbox_wait", "") {
        return r;
    }
    let timeout = std::time::Duration::from_secs(query.timeout.unwrap_or(25).min(25));
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let orders = pending_orders(&state.config_path);
        if !orders.is_empty() || tokio::time::Instant::now() >= deadline {
            state.audit("chat_inbox_wait", "", "ok");
            return Json(serde_json::json!({ "orders": orders })).into_response();
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

#[derive(Deserialize)]
struct AckRequest {
    message_id: String,
    status: OrderStatus,
}

async fn chat_ack(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AckRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "chat_ack", &req.message_id) {
        return r;
    }
    match set_order_status(&state.config_path, &req.message_id, req.status) {
        Ok(()) => {
            state.audit("chat_ack", &req.message_id, "ok");
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::NOT_FOUND, &format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct ReplyRequest {
    chat_id: String,
    text: String,
    #[serde(default)]
    in_reply_to: Option<String>,
}

async fn chat_reply(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ReplyRequest>,
) -> impl IntoResponse {
    if let Some(r) = guard(&state, &headers, peer, "chat_reply", &req.chat_id) {
        return r;
    }
    match add_muse_reply(
        &state.config_path,
        &req.chat_id,
        &req.text,
        req.in_reply_to.as_deref(),
    ) {
        Ok(message) => {
            state.audit("chat_reply", &req.chat_id, "ok");
            Json(serde_json::json!({
                "ok": true,
                "message_id": message.id,
                "chat_id": req.chat_id,
            }))
            .into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, &format!("{e:#}")).into_response(),
    }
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
        .route("/v1/write", post(propose_write))
        .route("/v1/edit", post(propose_edit))
        .route("/v1/delete", post(propose_delete))
        .route("/v1/proposals", get(list_proposals))
        .route("/v1/command", post(propose_command))
        .route("/v1/inbox", get(chat_inbox))
        .route("/v1/inbox/wait", get(chat_inbox_wait))
        .route("/v1/inbox/ack", post(chat_ack))
        .route("/v1/reply", post(chat_reply))
        .with_state(state)
}

pub async fn serve(config: Config, config_path: &Path) -> Result<()> {
    serve_with_shutdown(config, config_path, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

/// A server whose port is already bound. Binding is split from
/// serving so the GUI supervisor can report Running only after the
/// bind really succeeded (v0.6.4 claimed Running the moment the
/// thread spawned, so a second start that died on AddrInUse still
/// showed Conectado while nothing answered).
pub struct BoundServer {
    listener: tokio::net::TcpListener,
    state: AppState,
}

pub async fn bind_server(config: Config, config_path: &Path) -> Result<BoundServer> {
    let bind = normalize_bind(&config.bind);
    validate_bind(&bind)?;
    let roots = config.canonical_roots();
    if roots.is_empty() {
        eprintln!("warning: no existing allowed_roots in config; every list/read will be rejected");
    }
    let state = AppState::new(config, config_path);
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("cannot bind {bind}"))?;
    Ok(BoundServer { listener, state })
}

impl BoundServer {
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn run<F>(self, shutdown: F) -> Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        axum::serve(
            self.listener,
            router(self.state).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown)
        .await?;
        Ok(())
    }
}

/// True when a bind failure is just the previous server still
/// releasing the port; the supervisor retries those briefly.
pub fn is_addr_in_use(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
    })
}

pub async fn serve_with_shutdown<F>(config: Config, config_path: &Path, shutdown: F) -> Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    bind_server(config, config_path).await?.run(shutdown).await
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
        assert_eq!(
            loaded.bind, "127.0.0.1:9000",
            "100.x bind migrates to loopback, port kept"
        );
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
    fn bind_migration_and_permission_mode_survive_reload() {
        // Dani's v0.6.1 config: bind saved on the Tailscale IP and
        // full approval on. Loading must fix the bind and keep full.
        let dir = temp_dir("migrate-bind");
        let path = dir.join("musecodex.toml");
        let mut cfg = Config::new_default();
        cfg.bind = "100.114.23.115:8765".into();
        cfg.permission_mode = "full".into();
        // Write raw, bypassing save()'s own normalization, like the
        // old version did.
        std::fs::write(
            &path,
            format!(
                "bind = \"{}\"\ntoken = \"{}\"\npermission_mode = \"full\"\n",
                cfg.bind, cfg.token
            ),
        )
        .unwrap();
        let (loaded, created) = ensure_config(&path).unwrap();
        assert!(!created);
        assert_eq!(loaded.bind, "127.0.0.1:8765");
        assert_eq!(
            loaded.permission_mode, "full",
            "update must not reset permissions"
        );
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains("127.0.0.1:8765"),
            "migration persisted: {on_disk}"
        );
        assert!(on_disk.contains("full"));
        assert_eq!(normalize_bind("0.0.0.0:9000"), "127.0.0.1:9000");
        assert_eq!(normalize_bind("garbage"), DEFAULT_BIND);
        assert_eq!(normalize_bind("127.0.0.1:0"), DEFAULT_BIND);
    }

    #[test]
    fn email_notify_defaults_empty_and_validates() {
        let cfg = Config::new_default();
        assert!(!cfg.email_notify.enabled);
        assert!(
            cfg.email_notify.muse_email.is_empty(),
            "no address baked in"
        );
        assert_eq!(cfg.email_notify.smtp_port, 587);
        assert!(!cfg.email_notify.is_ready());

        let mut n = EmailNotify {
            enabled: true,
            muse_email: "name@muse.ai".into(),
            smtp_host: "smtp.gmail.com".into(),
            smtp_port: 587,
            smtp_username: "user@example.com".into(),
            smtp_password: "app-password".into(),
            from_email: "user@example.com".into(),
        };
        assert!(n.is_ready());
        n.smtp_port = 25;
        assert!(n.validate().is_err(), "plaintext port refused");
        n.smtp_port = 465;
        assert!(n.validate().is_ok());
        n.muse_email = "not-an-email".into();
        assert!(n.validate().is_err());
        n.muse_email = "name@muse.ai".into();
        n.smtp_host = "https://smtp.gmail.com".into();
        assert!(n.validate().is_err());

        // Round-trip through the config file keeps the settings.
        let dir = temp_dir("email-notify");
        let path = dir.join("musecodex.toml");
        let mut cfg = Config::new_default();
        n.smtp_host = "smtp.gmail.com".into();
        cfg.email_notify = n;
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.email_notify, cfg.email_notify);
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
