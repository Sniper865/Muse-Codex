//! Native desktop GUI (egui/eframe). Double-clicking the executable opens
//! this window; no terminal is involved in normal use.
//!
//! Look and feel: warm cream, terracotta accent, serif display titles and
//! a quiet sidebar — a home for your Muse, not a server panel. Icons are
//! Phosphor (egui-phosphor, MIT), and the token is never shown on screen
//! unless explicitly revealed. Chat is an order inbox for the Muse.

use anyhow::Result;
use eframe::egui;
use egui_phosphor::regular as ph;
use musecodex::{
    add_user_message, approve_proposal, audit_path, chats_path, create_chat, delete_chat,
    is_unspecified_bind, load_chats, load_proposals, load_shared_state, proposals_path,
    reject_proposal, save_shared_state, state_path_for, undo_proposal, validate_bind, AllowRule,
    Chat, ChatRole, Config, OrderStatus, Proposal, ProposalKind, ProposalStatus, SharedState,
};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BG: egui::Color32 = egui::Color32::from_rgb(0xFA, 0xF9, 0xF5);
const SIDEBAR: egui::Color32 = egui::Color32::from_rgb(0xF0, 0xEE, 0xE6);
const CARD: egui::Color32 = egui::Color32::from_rgb(0xFF, 0xFF, 0xFF);
const BORDER: egui::Color32 = egui::Color32::from_rgb(0xE6, 0xE2, 0xD6);
const INK: egui::Color32 = egui::Color32::from_rgb(0x2B, 0x29, 0x24);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x73, 0x6E, 0x62);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0xC1, 0x5F, 0x3C);
const ACCENT_SOFT: egui::Color32 = egui::Color32::from_rgb(0xF5, 0xE8, 0xE1);
const SELECTED: egui::Color32 = egui::Color32::from_rgb(0xE9, 0xE5, 0xD8);
const GREEN: egui::Color32 = egui::Color32::from_rgb(0x3E, 0x7C, 0x4F);
const AMBER: egui::Color32 = egui::Color32::from_rgb(0xA6, 0x6A, 0x14);
const RED: egui::Color32 = egui::Color32::from_rgb(0xB3, 0x40, 0x2E);

fn serif(text: &str, size: f32) -> egui::RichText {
    egui::RichText::new(text)
        .family(egui::FontFamily::Name("serif".into()))
        .size(size)
        .color(INK)
}

fn body(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(14.5).color(INK)
}

fn muted_text(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(14.0).color(MUTED)
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .corner_radius(16.0)
        .shadow(egui::Shadow {
            offset: [0, 1],
            blur: 8,
            spread: 0,
            color: egui::Color32::from_black_alpha(14),
        })
        .inner_margin(egui::Margin::same(22))
        .show(ui, add);
    ui.add_space(16.0);
}

fn card_title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(16.0).strong().color(INK));
    ui.add_space(6.0);
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(15.0).color(CARD))
            .fill(ACCENT)
            .corner_radius(10.0)
            .min_size(egui::vec2(0.0, 40.0)),
    )
}

fn big_primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add_sized(
        [ui.available_width(), 50.0],
        egui::Button::new(egui::RichText::new(label).size(16.5).color(CARD))
            .fill(ACCENT)
            .corner_radius(12.0),
    )
}

fn secondary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(14.5).color(INK))
            .fill(CARD)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .corner_radius(10.0)
            .min_size(egui::vec2(0.0, 38.0)),
    )
}

fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(14.0).color(MUTED))
            .fill(egui::Color32::TRANSPARENT)
            .corner_radius(10.0)
            .min_size(egui::vec2(0.0, 36.0)),
    )
}

/// Phosphor icon glyph as rich text (egui-phosphor registers the font
/// as a Proportional fallback in install_fonts).
fn icon(glyph: &str, size: f32, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(glyph).size(size).color(color)
}

fn icon_label(ui: &mut egui::Ui, glyph: &str, size: f32, color: egui::Color32) {
    ui.label(icon(glyph, size, color));
}

/// Muse Codex's own mark: a warm four-point spark.
fn draw_mark(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    for i in 0..4 {
        let a = i as f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4;
        let dir = egui::vec2(a.cos(), a.sin());
        painter.line_segment(
            [center - dir * radius * 0.25, center + dir * radius],
            egui::Stroke::new(radius * 0.42, ACCENT),
        );
    }
    painter.circle_filled(center, radius * 0.22, ACCENT);
}

fn status_dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Status,
    Chat,
    Folders,
    Editor,
    Approvals,
    Activity,
    Settings,
}

#[derive(Clone, PartialEq)]
enum FileAction {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
}

struct OpenFile {
    path: PathBuf,
    content: String,
    saved: String,
}

#[derive(Clone, Copy, PartialEq)]
enum ConnectKind {
    Tailscale,
    PublicTunnel,
}

enum TunnelState {
    Off,
    Connecting(ConnectKind),
    Active(String),
    Failed(String),
}

enum TsEvent {
    Detected(crate::tailscale::TsStatus),
    ServeDone(Result<crate::tailscale::ServeOn, String>),
}

enum TunnelEvent {
    Url(String),
    /// Last line ssh printed, kept so a failure can say why.
    Log(String),
}

struct TunnelHandle {
    child: Child,
    events: mpsc::Receiver<TunnelEvent>,
    started: Instant,
    last_log: Option<String>,
}

enum ServerState {
    Stopped,
    Waiting,
    Running,
    Failed(String),
}

struct ServerHandle {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    result: mpsc::Receiver<std::result::Result<(), String>>,
}

pub struct App {
    config: Config,
    config_path: PathBuf,
    first_run: bool,
    page: Page,
    server: Option<ServerHandle>,
    state: ServerState,
    paused: bool,
    message: Option<(String, bool)>, // (text, is_error)
    folder_input: String,
    bind_input: String,
    confirm_remove: Option<usize>,
    confirm_token: bool,
    show_token: bool,
    copied_until: Option<Instant>,
    tunnel: Option<TunnelHandle>,
    tunnel_state: TunnelState,
    active_kind: Option<ConnectKind>,
    serve_https_port: Option<u16>,
    ts_status: Option<crate::tailscale::TsStatus>,
    ts_checking: bool,
    ts_events: Option<mpsc::Receiver<TsEvent>>,
    url_copied_until: Option<Instant>,
    activity: Vec<String>,
    last_activity_read: Instant,
    tailscale_ip: Option<String>,
    // Editor / projects
    editor_project: Option<PathBuf>,
    expanded_dirs: HashSet<PathBuf>,
    open_files: Vec<OpenFile>,
    active_tab: usize,
    file_filter: String,
    text_search: String,
    text_results: Vec<(PathBuf, usize, String)>,
    // Approvals / history
    proposals: Vec<Proposal>,
    last_proposals_read: Instant,
    // Chat inbox
    chats: Vec<Chat>,
    active_chat: Option<String>,
    chat_input: String,
    last_chats_read: Instant,
    confirm_delete_chat: Option<String>,
    // New project / file actions
    new_project_parent: Option<PathBuf>,
    new_project_name: String,
    file_action: Option<FileAction>,
    file_action_name: String,
    selected_path: Option<PathBuf>,
    confirm_delete_path: Option<PathBuf>,
    // Updates
    update_rx: Option<mpsc::Receiver<crate::update::UpdateEvent>>,
    update_available: Option<String>,
    update_busy: bool,
}

impl App {
    fn new(config: Config, config_path: PathBuf, first_run: bool) -> Self {
        let paused = config.paused || load_shared_state(&state_path_for(&config_path)).paused;
        let bind_input = config.bind.clone();
        let mut app = Self {
            config,
            config_path,
            first_run,
            page: Page::Status,
            server: None,
            state: ServerState::Stopped,
            paused,
            message: None,
            folder_input: String::new(),
            bind_input,
            confirm_remove: None,
            confirm_token: false,
            // The token is never on screen by default. It was exposed in
            // screenshots three times because the app displayed it.
            show_token: false,
            copied_until: None,
            tunnel: None,
            tunnel_state: TunnelState::Off,
            active_kind: None,
            serve_https_port: None,
            ts_status: None,
            ts_checking: false,
            ts_events: None,
            url_copied_until: None,
            activity: Vec::new(),
            last_activity_read: Instant::now() - Duration::from_secs(10),
            tailscale_ip: detect_tailscale_ip(),
            editor_project: None,
            expanded_dirs: HashSet::new(),
            open_files: Vec::new(),
            active_tab: 0,
            file_filter: String::new(),
            text_search: String::new(),
            text_results: Vec::new(),
            proposals: Vec::new(),
            last_proposals_read: Instant::now() - Duration::from_secs(10),
            chats: Vec::new(),
            active_chat: None,
            chat_input: String::new(),
            last_chats_read: Instant::now() - Duration::from_secs(10),
            confirm_delete_chat: None,
            new_project_parent: None,
            new_project_name: String::new(),
            file_action: None,
            file_action_name: String::new(),
            selected_path: None,
            confirm_delete_path: None,
            update_rx: Some(crate::update::check_in_background()),
            update_available: None,
            update_busy: false,
        };
        app.maybe_autostart();
        app.check_tailscale();
        app
    }

    fn has_folders(&self) -> bool {
        !self.config.canonical_roots().is_empty()
    }

    /// First run, or setup never finished: one welcome screen, two steps.
    fn needs_setup(&self) -> bool {
        self.first_run || !self.has_folders()
    }

    fn maybe_autostart(&mut self) {
        if self.has_folders() {
            self.start_server();
        } else {
            self.state = ServerState::Waiting;
        }
    }

    fn start_server(&mut self) {
        self.stop_server();
        let config = self.config.clone();
        let path = self.config_path.clone();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (result_tx, result_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = result_tx.send(Err(e.to_string()));
                    return;
                }
            };
            let res = rt.block_on(musecodex::serve_with_shutdown(config, &path, async {
                let _ = stop_rx.await;
            }));
            let _ = result_tx.send(res.map_err(|e| format!("{e:#}")));
        });
        self.server = Some(ServerHandle {
            stop: Some(stop_tx),
            result: result_rx,
        });
        self.state = ServerState::Running;
    }

    fn stop_server(&mut self) {
        if let Some(mut handle) = self.server.take() {
            if let Some(stop) = handle.stop.take() {
                let _ = stop.send(());
            }
        }
        if matches!(self.state, ServerState::Running) {
            self.state = ServerState::Stopped;
        }
    }

    fn restart_server(&mut self) {
        if self.has_folders() {
            self.start_server();
        } else {
            self.stop_server();
            self.state = ServerState::Waiting;
        }
    }

    fn poll_server(&mut self) {
        let mut finished = None;
        if let Some(handle) = &self.server {
            if let Ok(res) = handle.result.try_recv() {
                finished = Some(res);
            }
        }
        if let Some(res) = finished {
            self.server = None;
            self.state = match res {
                Ok(()) => ServerState::Stopped,
                Err(e) => ServerState::Failed(e),
            };
        }
    }

    fn save(&mut self) -> bool {
        match self.config.save(&self.config_path) {
            Ok(()) => true,
            Err(e) => {
                self.message = Some((format!("Could not save config: {e:#}"), true));
                false
            }
        }
    }

    fn add_folder(&mut self, input: &str) {
        match self.config.add_root(input) {
            Ok(root) => {
                if self.save() {
                    self.message = Some((format!("Folder added: {}", root.display()), false));
                    self.folder_input.clear();
                    self.restart_server();
                }
            }
            Err(e) => self.message = Some((format!("{e:#}"), true)),
        }
    }

    fn pick_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("Choose a folder your Muse may read")
            .pick_folder()
        {
            self.add_folder(&dir.to_string_lossy());
        }
    }

    fn copy_to_clipboard(&mut self, text: &str, what: &str) -> bool {
        // Write to the OS clipboard directly with arboard and read it back
        // to verify; never claim success that did not happen.
        let result = arboard::Clipboard::new()
            .and_then(|mut clipboard| {
                clipboard.set_text(text.to_string())?;
                clipboard.get_text()
            })
            .map_err(|e| e.to_string());
        match result {
            Ok(read_back) if read_back == text => {
                self.message = Some((format!("{what} copied to the clipboard."), false));
                true
            }
            Ok(_) => {
                self.message = Some((
                    format!(
                        "Copy failed: the clipboard did not keep the {what}. Copy it manually."
                    ),
                    true,
                ));
                false
            }
            Err(e) => {
                self.message = Some((format!("Could not copy the {what}: {e}"), true));
                false
            }
        }
    }

    fn copy_token(&mut self) {
        let token = self.config.token.clone();
        if self.copy_to_clipboard(&token, "Token") {
            self.copied_until = Some(Instant::now() + Duration::from_secs(3));
        } else {
            self.copied_until = None;
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        let state = SharedState {
            paused: self.paused,
        };
        if let Err(e) = save_shared_state(&state_path_for(&self.config_path), &state) {
            self.message = Some((format!("Could not save pause state: {e:#}"), true));
        }
    }

    fn local_port(&self) -> u16 {
        self.config
            .bind
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8765)
    }

    /// Both connection paths point at localhost only: Tailscale serve
    /// proxies to 127.0.0.1, and so does the public tunnel. If the
    /// bridge was bound elsewhere, move it back.
    fn ensure_local_bind(&mut self) -> Option<u16> {
        let port = self.local_port();
        let local_bind = format!("127.0.0.1:{port}");
        if self.config.bind != local_bind {
            self.config.bind = local_bind.clone();
            self.bind_input = local_bind;
            if !self.save() {
                return None;
            }
        }
        self.start_server();
        Some(port)
    }

    /// Ask Tailscale how it stands, in a background thread so the
    /// window never freezes. Result lands in `ts_status`.
    fn check_tailscale(&mut self) {
        if self.ts_checking {
            return;
        }
        self.ts_checking = true;
        let (tx, rx) = mpsc::channel::<TsEvent>();
        self.ts_events = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(TsEvent::Detected(crate::tailscale::detect()));
        });
    }

    /// Primary path (v0.3.0): private https address on the tailnet via
    /// `tailscale serve`. Runs in a thread with CLI timeouts inside, so
    /// it always lands in Active or Failed, never Connecting forever.
    fn start_tailscale(&mut self) {
        if matches!(self.tunnel_state, TunnelState::Connecting(_))
            || matches!(self.tunnel_state, TunnelState::Active(_))
        {
            return;
        }
        if !self.has_folders() {
            self.message = Some((
                "Choose a folder first; the bridge needs to be running.".into(),
                true,
            ));
            return;
        }
        let Some(port) = self.ensure_local_bind() else {
            return;
        };
        self.tunnel_state = TunnelState::Connecting(ConnectKind::Tailscale);
        let (tx, rx) = mpsc::channel::<TsEvent>();
        self.ts_events = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(TsEvent::ServeDone(crate::tailscale::enable_serve(port)));
        });
    }

    fn poll_tailscale(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = &self.ts_events {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                TsEvent::Detected(status) => {
                    self.ts_checking = false;
                    self.ts_status = Some(status);
                }
                TsEvent::ServeDone(Ok(on)) => {
                    if !matches!(
                        self.tunnel_state,
                        TunnelState::Connecting(ConnectKind::Tailscale)
                    ) {
                        // Cancelled while connecting: undo the serve
                        // that just came up instead of going Active.
                        let local_port = self.local_port();
                        let https_port = on.https_port;
                        std::thread::spawn(move || {
                            let _ = crate::tailscale::disable_serve(https_port, local_port);
                        });
                        continue;
                    }
                    self.serve_https_port = Some(on.https_port);
                    self.active_kind = Some(ConnectKind::Tailscale);
                    self.ts_status = Some(crate::tailscale::TsStatus::Running {
                        dns_name: on
                            .url
                            .trim_start_matches("https://")
                            .split(':')
                            .next()
                            .unwrap_or("")
                            .to_string(),
                    });
                    self.tunnel_state = TunnelState::Active(on.url);
                }
                TsEvent::ServeDone(Err(e)) => {
                    // Only fail the card if we are still connecting;
                    // the user may have cancelled meanwhile.
                    if matches!(
                        self.tunnel_state,
                        TunnelState::Connecting(ConnectKind::Tailscale)
                    ) {
                        self.tunnel_state = TunnelState::Failed(e);
                    }
                    self.check_tailscale();
                }
            }
        }
    }

    /// Disconnect whichever path is active. For Tailscale this turns
    /// off exactly our serve handler (never `serve reset`).
    fn stop_connection(&mut self) {
        if let Some(https_port) = self.serve_https_port.take() {
            let local_port = self.local_port();
            std::thread::spawn(move || {
                let _ = crate::tailscale::disable_serve(https_port, local_port);
            });
        }
        self.stop_tunnel();
    }

    /// Synchronous best-effort disconnect for app exit.
    fn stop_connection_blocking(&mut self) {
        if let Some(https_port) = self.serve_https_port.take() {
            let _ = crate::tailscale::disable_serve(https_port, self.local_port());
        }
        self.stop_tunnel();
    }

    /// Secondary path: temporary public tunnel, no Tailscale needed.
    fn start_tunnel(&mut self) {
        if self.tunnel.is_some() {
            return;
        }
        if !self.has_folders() {
            self.message = Some((
                "Choose a folder first; the tunnel needs the bridge running.".into(),
                true,
            ));
            return;
        }
        let Some(port) = self.ensure_local_bind() else {
            return;
        };

        // Plain SSH to localhost.run using the OpenSSH client Windows
        // already ships; nothing is downloaded.
        let Some(ssh) = crate::tunnel::find_ssh() else {
            self.tunnel_state = TunnelState::Failed(
                "Windows OpenSSH client (ssh.exe) not found. Install it in Settings > Apps > Optional features > OpenSSH Client, then try again."
                    .into(),
            );
            return;
        };
        let dir = self
            .config_path
            .parent()
            .map(|d| d.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let known_hosts = crate::tunnel::known_hosts_path(&dir);
        let mut cmd = Command::new(&ssh);
        cmd.args(crate::tunnel::ssh_args(port, &known_hosts))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let (tx, rx) = mpsc::channel::<TunnelEvent>();
                let streams: Vec<Box<dyn Read + Send>> = vec![
                    Box::new(child.stdout.take().expect("stdout piped")),
                    Box::new(child.stderr.take().expect("stderr piped")),
                ];
                for stream in streams {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        for line in BufReader::new(stream).lines().map_while(Result::ok) {
                            if let Some(url) = crate::tunnel::parse_tunnel_url(&line) {
                                let _ = tx.send(TunnelEvent::Url(url));
                            } else if !line.trim().is_empty() {
                                let _ = tx.send(TunnelEvent::Log(line.trim().to_string()));
                            }
                        }
                    });
                }
                self.tunnel = Some(TunnelHandle {
                    child,
                    events: rx,
                    started: Instant::now(),
                    last_log: None,
                });
                self.tunnel_state = TunnelState::Connecting(ConnectKind::PublicTunnel);
            }
            Err(e) => {
                self.tunnel_state = TunnelState::Failed(format!(
                    "Could not start the Windows OpenSSH client ({}): {e}",
                    ssh.display()
                ));
            }
        }
    }

    fn stop_tunnel(&mut self) {
        if let Some(mut handle) = self.tunnel.take() {
            let _ = handle.child.kill();
            let _ = handle.child.wait();
        }
        self.active_kind = None;
        self.tunnel_state = TunnelState::Off;
    }

    fn poll_tunnel(&mut self) {
        let mut events = Vec::new();
        if let Some(handle) = &self.tunnel {
            while let Ok(ev) = handle.events.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                TunnelEvent::Url(url) => {
                    self.active_kind = Some(ConnectKind::PublicTunnel);
                    self.tunnel_state = TunnelState::Active(url);
                }
                TunnelEvent::Log(line) => {
                    if let Some(handle) = &mut self.tunnel {
                        handle.last_log = Some(line);
                    }
                }
            }
        }
        // If ssh died on its own, say so (with its last words) instead of
        // showing a dead address as active. Also give up if no address
        // arrives in reasonable time.
        let mut failure: Option<String> = None;
        if let Some(handle) = &mut self.tunnel {
            match handle.child.try_wait() {
                Ok(Some(status)) => {
                    failure = Some(match &handle.last_log {
                        Some(line) => match crate::tunnel::error_hint(line) {
                            Some(hint) => {
                                format!("The tunnel stopped ({status}): {line}\n{hint}")
                            }
                            None => format!("The tunnel stopped ({status}): {line}"),
                        },
                        None => format!(
                            "The tunnel stopped ({status}). Turn it on again to get a new address."
                        ),
                    });
                }
                Ok(None) => {
                    if matches!(
                        self.tunnel_state,
                        TunnelState::Connecting(ConnectKind::PublicTunnel)
                    ) && handle.started.elapsed() > Duration::from_secs(45)
                    {
                        failure = Some(
                            "The public tunnel did not produce an address in 45 seconds. Check your internet connection, or use Tailscale instead: it is the recommended, private way."
                                .into(),
                        );
                    }
                }
                Err(_) => {}
            }
        }
        if let Some(message) = failure {
            self.stop_tunnel();
            self.tunnel_state = TunnelState::Failed(message);
        }
    }

    fn refresh_activity(&mut self) {
        if self.last_activity_read.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_activity_read = Instant::now();
        let path = audit_path(&self.config, &self.config_path);
        let mut lines: Vec<String> = std::fs::read_to_string(path)
            .map(|t| t.lines().map(format_audit_line).collect())
            .unwrap_or_default();
        lines.reverse();
        lines.truncate(100);
        self.activity = lines;
    }

    fn pending_count(&self) -> usize {
        self.proposals
            .iter()
            .filter(|p| p.status == ProposalStatus::Pending)
            .count()
    }

    fn refresh_proposals(&mut self) {
        if self.last_proposals_read.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_proposals_read = Instant::now();
        self.proposals = load_proposals(&proposals_path(&self.config_path));
    }

    fn refresh_chats(&mut self) {
        if self.last_chats_read.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_chats_read = Instant::now();
        self.chats = load_chats(&chats_path(&self.config_path));
        if self.active_chat.is_none() {
            self.active_chat = self.chats.last().map(|c| c.id.clone());
        }
    }

    fn pending_orders(&self) -> usize {
        self.chats
            .iter()
            .flat_map(|c| c.messages.iter())
            .filter(|m| m.role == ChatRole::User && m.status != OrderStatus::Done)
            .count()
    }

    fn send_chat_message(&mut self) {
        let text = self.chat_input.trim().to_string();
        if text.is_empty() {
            return;
        }
        let chat_id = match &self.active_chat {
            Some(id) => id.clone(),
            None => match create_chat(&self.config_path, None) {
                Ok(chat) => {
                    self.active_chat = Some(chat.id.clone());
                    chat.id
                }
                Err(e) => {
                    self.message = Some((format!("Could not create chat: {e:#}"), true));
                    return;
                }
            },
        };
        match add_user_message(&self.config_path, &chat_id, &text) {
            Ok(_) => {
                self.chat_input.clear();
                self.last_chats_read = Instant::now() - Duration::from_secs(10);
                self.refresh_chats();
            }
            Err(e) => self.message = Some((format!("Could not send: {e:#}"), true)),
        }
    }

    fn poll_update(&mut self) {
        let mut event = None;
        if let Some(rx) = &self.update_rx {
            if let Ok(ev) = rx.try_recv() {
                event = Some(ev);
            }
        }
        match event {
            Some(crate::update::UpdateEvent::Available(version)) => {
                self.update_available = Some(version);
                self.update_rx = None;
            }
            Some(_) => self.update_rx = None,
            None => {}
        }
    }

    fn open_project(&mut self, root: PathBuf) {
        self.editor_project = Some(root.clone());
        self.expanded_dirs.insert(root.clone());
        self.config
            .project_last_used
            .insert(root.display().to_string(), chrono::Utc::now().timestamp());
        let _ = self.save();
        self.page = Page::Editor;
    }

    fn open_file(&mut self, path: PathBuf) {
        if let Some(i) = self.open_files.iter().position(|f| f.path == path) {
            self.active_tab = i;
            return;
        }
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                self.open_files.push(OpenFile {
                    saved: content.clone(),
                    content,
                    path,
                });
                self.active_tab = self.open_files.len() - 1;
            }
            Err(e) => {
                self.message = Some((format!("Cannot open {}: {e}", path.display()), true));
            }
        }
    }

    fn save_active_file(&mut self) {
        let Some(file) = self.open_files.get(self.active_tab) else {
            return;
        };
        if file.content == file.saved {
            return;
        }
        // The user editing their own file: write directly, but keep a
        // backup next to the config like approved proposals do.
        let dir = self
            .config_path
            .parent()
            .map(|d| d.to_path_buf())
            .unwrap_or_default();
        let backup_dir = dir.join("backups");
        let _ = std::fs::create_dir_all(&backup_dir);
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%.3f");
        let name = file
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".into());
        let _ = std::fs::copy(&file.path, backup_dir.join(format!("{stamp}-{name}")));
        match std::fs::write(&file.path, &file.content) {
            Ok(()) => {
                let path = file.path.clone();
                if let Some(f) = self.open_files.get_mut(self.active_tab) {
                    f.saved = f.content.clone();
                }
                self.message = Some((format!("Saved {}", path.display()), false));
            }
            Err(e) => self.message = Some((format!("Could not save: {e}"), true)),
        }
    }

    fn apply_file_action(&mut self, action: FileAction) {
        let name = self.file_action_name.trim().to_string();
        if name.is_empty()
            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            || name == "."
            || name == ".."
        {
            self.message = Some(("Use a plain file or folder name.".into(), true));
            return;
        }
        let roots = self.config.canonical_roots();
        let inside = |path: &Path| roots.iter().any(|r| path.starts_with(r));
        let result: std::result::Result<PathBuf, String> = (|| {
            match &action {
                FileAction::NewFile(dir) => {
                    let target = dir.join(&name);
                    if !inside(dir) {
                        return Err("Outside the authorized projects.".into());
                    }
                    if target.exists() {
                        return Err("That file already exists.".into());
                    }
                    std::fs::write(&target, "").map_err(|e| e.to_string())?;
                    Ok(target)
                }
                FileAction::NewFolder(dir) => {
                    let target = dir.join(&name);
                    if !inside(dir) {
                        return Err("Outside the authorized projects.".into());
                    }
                    if target.exists() {
                        return Err("That folder already exists.".into());
                    }
                    std::fs::create_dir(&target).map_err(|e| e.to_string())?;
                    Ok(target)
                }
                FileAction::Rename(path) => {
                    let parent = path.parent().ok_or("No parent folder.")?;
                    let target = parent.join(&name);
                    if !inside(parent) {
                        return Err("Outside the authorized projects.".into());
                    }
                    if target.exists() {
                        return Err("That name already exists here.".into());
                    }
                    std::fs::rename(path, &target).map_err(|e| e.to_string())?;
                    // Keep open tabs pointing at the renamed file.
                    for file in self.open_files.iter_mut() {
                        if file.path == *path {
                            file.path = target.clone();
                        }
                    }
                    Ok(target)
                }
            }
        })();
        match result {
            Ok(target) => {
                self.file_action = None;
                self.selected_path = Some(target.clone());
                if target.is_file() {
                    self.open_file(target.clone());
                } else {
                    self.expanded_dirs.insert(target.clone());
                }
                self.message = Some((format!("Done: {}", target.display()), false));
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    fn delete_to_trash(&mut self, target: PathBuf) {
        let roots = self.config.canonical_roots();
        if !roots.iter().any(|r| target.starts_with(r)) {
            self.message = Some(("Outside the authorized projects.".into(), true));
            return;
        }
        let dir = self
            .config_path
            .parent()
            .map(|d| d.to_path_buf())
            .unwrap_or_default();
        let trash_dir = dir.join("trash");
        let _ = std::fs::create_dir_all(&trash_dir);
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%.3f");
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".into());
        let dest = trash_dir.join(format!("{stamp}-{name}"));
        let moved = std::fs::rename(&target, &dest).or_else(|_| {
            if target.is_dir() {
                Err(std::io::Error::other("could not move folder to trash"))
            } else {
                std::fs::copy(&target, &dest).and_then(|_| std::fs::remove_file(&target))
            }
        });
        match moved {
            Ok(()) => {
                self.open_files.retain(|f| f.path != target);
                if self.active_tab >= self.open_files.len() && self.active_tab > 0 {
                    self.active_tab -= 1;
                }
                self.selected_path = None;
                self.message = Some((format!("Moved to trash: {}", target.display()), false));
            }
            Err(e) => self.message = Some((format!("Could not delete: {e}"), true)),
        }
    }

    fn message_line(&self, ui: &mut egui::Ui) {
        if let Some((text, is_error)) = &self.message {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(text).size(14.0).color(if *is_error {
                RED
            } else {
                GREEN
            }));
        }
    }
}

fn format_audit_line(line: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return line.to_string();
    };
    let ts = v["ts"].as_str().unwrap_or("");
    let time = ts.get(11..19).unwrap_or(ts);
    format!(
        "{}  {}  {}  → {}",
        time,
        v["op"].as_str().unwrap_or("?"),
        v["path"].as_str().unwrap_or(""),
        v["result"].as_str().unwrap_or("?")
    )
}

/// Find a Tailscale address (100.64.0.0/10) on this machine, if any.
pub fn detect_tailscale_ip() -> Option<String> {
    let addrs = if_addrs::get_if_addrs().ok()?;
    for iface in addrs {
        if let std::net::IpAddr::V4(ip) = iface.ip() {
            if is_tailscale_ip(&ip.to_string()) {
                return Some(ip.to_string());
            }
        }
    }
    None
}

pub fn is_tailscale_ip(ip: &str) -> bool {
    ip.parse::<std::net::Ipv4Addr>()
        .map(|a| {
            let o = a.octets();
            o[0] == 100 && (64..128).contains(&o[1])
        })
        .unwrap_or(false)
}

impl App {
    /// One welcome screen, two steps: choose a folder, connect.
    fn setup_page(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(36.0);
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
            draw_mark(ui.painter(), rect.center(), 22.0);
            ui.add_space(10.0);
            ui.label(serif("Your Muse, at home on this PC", 30.0));
            ui.add_space(8.0);
            ui.label(muted_text(
                "Two steps and your Muse can see the folders you choose, over your private Tailscale network. Writes always ask first, unless you allow them.",
            ));
            ui.add_space(28.0);
        });
        ui.set_max_width(560.0);

        // Step 1: folder
        card(ui, |ui| {
            ui.horizontal(|ui| {
                step_badge(ui, "1");
                ui.label(
                    egui::RichText::new("Choose a folder your Muse may read")
                        .size(16.0)
                        .strong()
                        .color(INK),
                );
            });
            ui.add_space(12.0);
            let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
            if roots.is_empty() {
                if big_primary_button(ui, "Choose folder").clicked() {
                    self.pick_folder();
                }
            } else {
                for root in &roots {
                    ui.horizontal(|ui| {
                        icon_label(ui, ph::CHECK_CIRCLE, 18.0, GREEN);
                        ui.label(body(&root.display().to_string()));
                    });
                    ui.add_space(4.0);
                }
                ui.add_space(6.0);
                if secondary_button(ui, "Add another folder").clicked() {
                    self.pick_folder();
                }
            }
        });

        // Step 2: connect
        card(ui, |ui| {
            ui.horizontal(|ui| {
                step_badge(ui, "2");
                ui.label(
                    egui::RichText::new("Connect your Muse")
                        .size(16.0)
                        .strong()
                        .color(INK),
                );
            });
            ui.add_space(12.0);
            self.connect_controls(ui);
        });
        self.message_line(ui);
    }

    /// Where Tailscale stands, in plain language, with the next step.
    fn tailscale_status_block(&mut self, ui: &mut egui::Ui) {
        use crate::tailscale::TsStatus;
        if self.ts_checking && self.ts_status.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(muted_text("Checking Tailscale…"));
            });
            return;
        }
        match self.ts_status.clone() {
            None => {}
            Some(TsStatus::Running { dns_name }) => {
                ui.horizontal(|ui| {
                    status_dot(ui, GREEN);
                    ui.label(body(&format!(
                        "Tailscale connected — this PC is {dns_name}"
                    )));
                });
            }
            Some(TsStatus::NotInstalled) => {
                ui.label(
                    egui::RichText::new(
                        "Tailscale is not installed on this PC yet. It is free and takes a minute: install it, sign in, then come back here.",
                    )
                    .size(14.0)
                    .color(AMBER),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Download Tailscale for Windows").clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::tailscale::DOWNLOAD_URL));
                    }
                    if quiet_button(ui, "Check again").clicked() {
                        self.check_tailscale();
                    }
                });
            }
            Some(TsStatus::NeedsLogin(auth)) => {
                ui.label(
                    egui::RichText::new(
                        "Tailscale is installed but needs you to sign in. Sign in, then come back here.",
                    )
                    .size(14.0)
                    .color(AMBER),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some(url) = auth {
                        if secondary_button(ui, "Sign in to Tailscale").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                    }
                    if quiet_button(ui, "Check again").clicked() {
                        self.check_tailscale();
                    }
                });
            }
            Some(TsStatus::Stopped) => {
                ui.label(
                    egui::RichText::new(
                        "Tailscale is installed but stopped. Open Tailscale and connect it, then come back here.",
                    )
                    .size(14.0)
                    .color(AMBER),
                );
                ui.add_space(8.0);
                if quiet_button(ui, "Check again").clicked() {
                    self.check_tailscale();
                }
            }
            Some(TsStatus::NoMagicDns) => {
                ui.label(
                    egui::RichText::new(
                        "MagicDNS is off for your tailnet, so this PC has no private https name yet. Turn on MagicDNS and HTTPS Certificates in the Tailscale admin console, then come back here.",
                    )
                    .size(14.0)
                    .color(AMBER),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Open Tailscale DNS settings").clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::tailscale::ADMIN_DNS_URL));
                    }
                    if quiet_button(ui, "Check again").clicked() {
                        self.check_tailscale();
                    }
                });
            }
            Some(TsStatus::Error(e)) => {
                ui.label(egui::RichText::new(e).size(14.0).color(RED));
                ui.add_space(8.0);
                if quiet_button(ui, "Check again").clicked() {
                    self.check_tailscale();
                }
            }
        }
    }

    /// The Connect card body, shared by setup and Home. Tailscale is
    /// the primary, private path; the public tunnel is secondary and
    /// clearly marked as such.
    fn connect_controls(&mut self, ui: &mut egui::Ui) {
        match self.tunnel_state.clone_shallow() {
            TunnelState::Active(url) => {
                self.connected_block(ui, &url);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Disconnect").clicked() {
                        self.stop_connection();
                    }
                    let pause_label = if self.paused {
                        "Resume access"
                    } else {
                        "Pause access"
                    };
                    if secondary_button(ui, pause_label).clicked() {
                        self.toggle_pause();
                    }
                });
                if self.paused {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(
                            "Access is paused; your Muse cannot read anything right now.",
                        )
                        .color(AMBER),
                    );
                }
            }
            TunnelState::Connecting(kind) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(body(match kind {
                        ConnectKind::Tailscale => {
                            "Connecting over Tailscale… (first time can take up to a minute while the certificate is issued)"
                        }
                        ConnectKind::PublicTunnel => "Connecting the public tunnel…",
                    }));
                });
                ui.add_space(10.0);
                if secondary_button(ui, "Cancel").clicked() {
                    self.stop_connection();
                }
            }
            TunnelState::Off => {
                self.tailscale_status_block(ui);
                ui.add_space(12.0);
                let enabled = self.has_folders();
                let button = egui::Button::new(
                    egui::RichText::new("Connect your Muse")
                        .size(16.5)
                        .color(CARD),
                )
                .fill(if enabled { ACCENT } else { MUTED })
                .corner_radius(12.0);
                if ui
                    .add_enabled(enabled, button)
                    .on_disabled_hover_text("Choose a folder first")
                    .clicked()
                {
                    self.start_tailscale();
                }
                ui.add_space(10.0);
                ui.label(muted_text(
                    "Private address on your Tailscale network, https://this-pc.your-tailnet.ts.net — only your devices and your Muse can reach it. Nothing is exposed to the internet.",
                ));
                ui.add_space(8.0);
                if quiet_button(ui, "No Tailscale? Use a temporary public tunnel instead").clicked()
                {
                    self.start_tunnel();
                }
            }
            TunnelState::Failed(e) => {
                ui.label(egui::RichText::new(format!("Connection failed: {e}")).color(RED));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Try again with Tailscale").clicked() {
                        self.tunnel_state = TunnelState::Off;
                        self.start_tailscale();
                    }
                    if quiet_button(ui, "Use public tunnel instead").clicked() {
                        self.tunnel_state = TunnelState::Off;
                        self.start_tunnel();
                    }
                });
            }
        }
    }

    /// Address + what to do with it, shared by setup and Home.
    fn connected_block(&mut self, ui: &mut egui::Ui, url: &str) {
        ui.horizontal(|ui| {
            status_dot(ui, GREEN);
            ui.label(
                egui::RichText::new("Connected")
                    .size(16.0)
                    .strong()
                    .color(INK),
            );
        });
        ui.add_space(12.0);
        egui::Frame::new()
            .fill(BG)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .corner_radius(12.0)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(url)
                        .monospace()
                        .size(15.0)
                        .color(ACCENT),
                );
            });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let just_copied = self
                .url_copied_until
                .map(|until| Instant::now() < until)
                .unwrap_or(false);
            let label = if just_copied {
                "Copied"
            } else {
                "Copy address"
            };
            if primary_button(ui, label).clicked() && self.copy_to_clipboard(url, "Address") {
                self.url_copied_until = Some(Instant::now() + Duration::from_secs(3));
            }
            let token_copied = self
                .copied_until
                .map(|until| Instant::now() < until)
                .unwrap_or(false);
            let token_label = if token_copied {
                "Token copied"
            } else {
                "Copy token"
            };
            if secondary_button(ui, token_label).clicked() {
                self.copy_token();
            }
        });
        ui.add_space(12.0);
        ui.label(muted_text(
            match self.active_kind {
                Some(ConnectKind::PublicTunnel) => "This is a temporary public address, protected by your token; it changes every time and dies when you disconnect. Paste it to your Muse, and enter the token only in the secure card it shows you — never in chat.",
                _ => "Private Tailscale address: only your tailnet can reach it. Paste it to your Muse, and enter the token only in the secure card it shows you — never in chat.",
            },
        ));
    }

    fn status_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("Your Muse, at home on this PC", 28.0));
        ui.add_space(6.0);
        ui.label(muted_text(
            "The projects it can see, what it has done, and the keys to pause or disconnect it.",
        ));
        ui.add_space(20.0);

        // Connection
        card(ui, |ui| {
            card_title(ui, "Connect your Muse");
            self.connect_controls(ui);
            if matches!(self.tunnel_state, TunnelState::Off) {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let pause_label = if self.paused {
                        "Resume access"
                    } else {
                        "Pause access"
                    };
                    if quiet_button(ui, pause_label).clicked() {
                        self.toggle_pause();
                    }
                    if matches!(self.state, ServerState::Running) {
                        if quiet_button(ui, "Stop bridge").clicked() {
                            self.stop_server();
                        }
                    } else if quiet_button(ui, "Start bridge").clicked() {
                        self.maybe_autostart();
                    }
                });
                if let ServerState::Failed(e) = &self.state {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(e.clone()).color(RED));
                }
            }
        });

        // Folders summary
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Projects your Muse can see")
                        .size(16.0)
                        .strong()
                        .color(INK),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if quiet_button(ui, "Manage").clicked() {
                        self.page = Page::Folders;
                    }
                });
            });
            ui.add_space(8.0);
            let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
            if roots.is_empty() {
                ui.label(muted_text("No folders yet."));
            } else {
                for root in &roots {
                    ui.horizontal(|ui| {
                        icon_label(ui, ph::FOLDER, 18.0, MUTED);
                        ui.label(body(&root.display().to_string()));
                    });
                    ui.add_space(4.0);
                }
            }
            ui.add_space(8.0);
            if secondary_button(ui, "Add folder").clicked() {
                self.pick_folder();
            }
        });

        // Recent activity
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Recent activity")
                        .size(16.0)
                        .strong()
                        .color(INK),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if quiet_button(ui, "View all").clicked() {
                        self.page = Page::Activity;
                    }
                });
            });
            ui.add_space(8.0);
            if self.activity.is_empty() {
                ui.label(muted_text(
                    "Nothing yet. What your Muse does will appear here.",
                ));
            } else {
                for line in self.activity.iter().take(5) {
                    ui.label(
                        egui::RichText::new(line)
                            .monospace()
                            .size(12.5)
                            .color(MUTED),
                    );
                    ui.add_space(2.0);
                }
            }
        });
        self.message_line(ui);
    }

    fn activity_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("What your Muse has done", 28.0));
        ui.add_space(6.0);
        ui.label(muted_text(
            "Every access is recorded here. Tokens and file contents are never logged.",
        ));
        ui.add_space(20.0);
        card(ui, |ui| {
            if self.activity.is_empty() {
                ui.label(muted_text("No activity yet."));
            } else {
                egui::ScrollArea::vertical()
                    .max_height(520.0)
                    .show(ui, |ui| {
                        for line in &self.activity {
                            ui.label(
                                egui::RichText::new(line)
                                    .monospace()
                                    .size(12.5)
                                    .color(MUTED),
                            );
                            ui.add_space(2.0);
                        }
                    });
            }
        });
        self.message_line(ui);
    }

    fn permission_mode_label(mode: &str) -> &'static str {
        match mode {
            "full" => "Full approval (automatic)",
            "rules" => "Ask, with always-allow rules",
            _ => "Ask every time",
        }
    }

    /// Permission mode picker, global or per project. Full approval is
    /// loud on purpose: warning text, permanent sidebar indicator and
    /// the pause button always within reach.
    fn permission_picker(&mut self, ui: &mut egui::Ui, project: Option<&Path>) {
        let current = match project {
            Some(root) => self
                .config
                .project_permission_modes
                .get(&root.display().to_string())
                .cloned()
                .unwrap_or_else(|| self.config.permission_mode.clone()),
            None => self.config.permission_mode.clone(),
        };
        ui.horizontal(|ui| {
            for (mode, label) in [
                ("ask", "Ask every time"),
                ("rules", "Always-allow rules"),
                ("full", "Full approval"),
            ] {
                let selected = current == mode;
                let button =
                    egui::Button::new(egui::RichText::new(label).size(14.0).color(if selected {
                        CARD
                    } else {
                        INK
                    }))
                    .fill(if selected {
                        if mode == "full" {
                            RED
                        } else {
                            ACCENT
                        }
                    } else {
                        CARD
                    })
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .corner_radius(10.0)
                    .min_size(egui::vec2(0.0, 38.0));
                if ui.add(button).clicked() && !selected {
                    match project {
                        Some(root) => {
                            self.config
                                .project_permission_modes
                                .insert(root.display().to_string(), mode.to_string());
                        }
                        None => self.config.permission_mode = mode.to_string(),
                    }
                    if self.save() {
                        self.message = Some((
                            format!("Permissions: {}", Self::permission_mode_label(mode)),
                            false,
                        ));
                        self.restart_server();
                    }
                }
            }
        });
        ui.add_space(8.0);
        ui.label(muted_text(match current.as_str() {
            "full" => "Your Muse writes, edits and deletes automatically, without asking. The allow-list, automatic backups, trash, full audit log and Pause still apply — full approval never jumps the allow-list.",
            "rules" => "Your Muse asks before each change, unless an always-allow rule below covers that kind of action in that project.",
            _ => "Your Muse proposes every write, edit and delete; nothing changes until you approve it in Approvals.",
        }));
    }

    fn chat_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            icon_label(ui, ph::CHAT_CIRCLE_TEXT, 26.0, ACCENT);
            ui.label(serif("Chat with your Muse", 28.0));
        });
        ui.add_space(6.0);
        ui.label(muted_text(
            "Write orders here. Your Muse reads them over your private Tailscale network and answers in this chat. File changes still follow your permission settings in Approvals.",
        ));
        ui.add_space(16.0);

        ui.horizontal_top(|ui| {
            // Chat list
            egui::Frame::new()
                .fill(CARD)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .corner_radius(16.0)
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(220.0);
                    if primary_button(ui, &format!("{}  New chat", ph::PLUS)).clicked() {
                        match create_chat(&self.config_path, None) {
                            Ok(chat) => {
                                self.active_chat = Some(chat.id);
                                self.last_chats_read =
                                    Instant::now() - Duration::from_secs(10);
                                self.refresh_chats();
                            }
                            Err(e) => {
                                self.message =
                                    Some((format!("Could not create chat: {e:#}"), true));
                            }
                        }
                    }
                    ui.add_space(10.0);
                    let chats: Vec<(String, String, usize)> = self
                        .chats
                        .iter()
                        .rev()
                        .map(|c| {
                            (
                                c.id.clone(),
                                c.title.clone(),
                                c.messages
                                    .iter()
                                    .filter(|m| {
                                        m.role == ChatRole::User
                                            && m.status != OrderStatus::Done
                                    })
                                    .count(),
                            )
                        })
                        .collect();
                    if chats.is_empty() {
                        ui.label(muted_text("No chats yet."));
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("chat_list")
                        .max_height(460.0)
                        .show(ui, |ui| {
                            for (id, title, pending) in chats {
                                let selected = self.active_chat.as_deref() == Some(id.as_str());
                                let label = if pending > 0 {
                                    format!("{title}  ({pending})")
                                } else {
                                    title
                                };
                                let button = egui::Button::new(
                                    egui::RichText::new(label).size(14.0).color(if selected {
                                        CARD
                                    } else {
                                        INK
                                    }),
                                )
                                .fill(if selected { ACCENT } else { CARD })
                                .stroke(egui::Stroke::new(1.0, BORDER))
                                .corner_radius(10.0);
                                ui.horizontal(|ui| {
                                    if ui.add(button).clicked() {
                                        self.active_chat = Some(id.clone());
                                    }
                                    if quiet_button(ui, ph::TRASH).clicked() {
                                        self.confirm_delete_chat = Some(id.clone());
                                    }
                                });
                                ui.add_space(4.0);
                            }
                        });
                    if let Some(id) = self.confirm_delete_chat.clone() {
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new("Delete this chat?").color(AMBER),
                        );
                        ui.horizontal(|ui| {
                            if secondary_button(ui, "Yes, delete").clicked() {
                                match delete_chat(&self.config_path, &id) {
                                    Ok(()) => {
                                        if self.active_chat.as_deref() == Some(id.as_str()) {
                                            self.active_chat = None;
                                        }
                                        self.message = Some(("Chat deleted.".into(), false));
                                    }
                                    Err(e) => {
                                        self.message =
                                            Some((format!("Could not delete: {e:#}"), true));
                                    }
                                }
                                self.confirm_delete_chat = None;
                                self.last_chats_read =
                                    Instant::now() - Duration::from_secs(10);
                                self.refresh_chats();
                            }
                            if quiet_button(ui, "Cancel").clicked() {
                                self.confirm_delete_chat = None;
                            }
                        });
                    }
                });
            ui.add_space(14.0);

            // Conversation + composer
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 270.0).max(340.0));
                let active = self
                    .active_chat
                    .as_ref()
                    .and_then(|id| self.chats.iter().find(|c| &c.id == id).cloned());
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .corner_radius(16.0)
                    .inner_margin(egui::Margin::same(18))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("chat_messages")
                            .max_height(430.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                match &active {
                                    None => {
                                        ui.label(muted_text(
                                            "Start a new chat and tell your Muse what to do, for example: “Create a project called MiJuego and a README”.",
                                        ));
                                    }
                                    Some(chat) if chat.messages.is_empty() => {
                                        ui.label(muted_text(
                                            "No messages yet. Write your first order below.",
                                        ));
                                    }
                                    Some(chat) => {
                                        for message in &chat.messages {
                                            let (who, glyph, color) = match message.role {
                                                ChatRole::User => ("You", ph::USER, ACCENT),
                                                ChatRole::Muse => {
                                                    ("Your Muse", ph::SPARKLE, GREEN)
                                                }
                                            };
                                            ui.horizontal(|ui| {
                                                icon_label(ui, glyph, 16.0, color);
                                                ui.label(
                                                    egui::RichText::new(who)
                                                        .size(13.5)
                                                        .strong()
                                                        .color(color),
                                                );
                                                if message.role == ChatRole::User {
                                                    let (label, chip_color) = match message.status
                                                    {
                                                        OrderStatus::Pending => {
                                                            ("Pending", AMBER)
                                                        }
                                                        OrderStatus::InProgress => {
                                                            ("In progress", ACCENT)
                                                        }
                                                        OrderStatus::Done => ("Done", GREEN),
                                                    };
                                                    ui.label(
                                                        egui::RichText::new(label)
                                                            .size(12.0)
                                                            .color(chip_color),
                                                    );
                                                }
                                            });
                                            ui.label(body(&message.text));
                                            ui.add_space(12.0);
                                        }
                                    }
                                }
                            });
                    });
                ui.add_space(12.0);
                // Composer: the chat box.
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .corner_radius(16.0)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        let edit = ui.add(
                            egui::TextEdit::multiline(&mut self.chat_input)
                                .hint_text("Tell your Muse what to do…  (Ctrl+Enter to send)")
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        let send_shortcut = edit.has_focus()
                            && ui.input(|i| {
                                i.modifiers.command && i.key_pressed(egui::Key::Enter)
                            });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(muted_text(
                                "Orders wait here until your Muse reads them.",
                            ));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if primary_button(
                                        ui,
                                        &format!("{}  Send", ph::PAPER_PLANE_RIGHT),
                                    )
                                    .clicked()
                                        || send_shortcut
                                    {
                                        self.send_chat_message();
                                    }
                                },
                            );
                        });
                    });
            });
        });
        self.message_line(ui);
    }

    fn projects_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("Projects", 28.0));
        ui.add_space(6.0);
        ui.label(muted_text(
            "Folders your Muse can see and work in. Everything else on this PC stays private.",
        ));
        ui.add_space(20.0);

        let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
        if roots.is_empty() {
            card(ui, |ui| {
                ui.label(muted_text("No projects yet. Add your first one below."));
            });
        }
        for (i, root) in roots.iter().enumerate() {
            let root_clone = root.clone();
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    icon_label(ui, ph::FOLDER, 22.0, ACCENT);
                    let name = root
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| root.display().to_string());
                    ui.label(egui::RichText::new(name).size(17.0).strong().color(INK));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if quiet_button(ui, "Remove").clicked() {
                            self.confirm_remove = Some(i);
                        }
                        if primary_button(ui, "Open in editor").clicked() {
                            self.open_project(root_clone.clone());
                        }
                    });
                });
                ui.add_space(4.0);
                ui.label(muted_text(&root.display().to_string()));
                if let Some(ts) = self
                    .config
                    .project_last_used
                    .get(&root.display().to_string())
                {
                    if let Some(dt) = chrono::DateTime::from_timestamp(*ts, 0) {
                        ui.label(muted_text(&format!(
                            "Last opened {}",
                            dt.format("%d/%m/%Y %H:%M")
                        )));
                    }
                }
                ui.add_space(10.0);
                ui.label(muted_text("Permissions for this project:"));
                ui.add_space(6.0);
                self.permission_picker(ui, Some(root));
                if self.confirm_remove == Some(i) {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Remove this project from the allow-list?")
                                .color(AMBER),
                        );
                        if secondary_button(ui, "Yes, remove").clicked() {
                            self.config.remove_root(i);
                            self.confirm_remove = None;
                            if self.save() {
                                self.message = Some(("Project removed.".into(), false));
                                self.restart_server();
                            }
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            self.confirm_remove = None;
                        }
                    });
                }
            });
        }

        card(ui, |ui| {
            card_title(ui, "New project");
            ui.label(muted_text(
                "Create a fresh folder for a new project and authorize it in one step.",
            ));
            ui.add_space(10.0);
            if secondary_button(
                ui,
                &format!("{}  Choose where to create it", ph::FOLDER_PLUS),
            )
            .clicked()
            {
                if let Some(parent) = rfd::FileDialog::new().pick_folder() {
                    self.new_project_parent = Some(parent);
                }
            }
            if let Some(parent) = self.new_project_parent.clone() {
                ui.add_space(10.0);
                ui.label(muted_text(&format!("Inside: {}", parent.display())));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_project_name)
                            .hint_text("Project name, e.g. MiJuego")
                            .desired_width(300.0),
                    );
                    if primary_button(ui, &format!("{}  Create project", ph::PLUS)).clicked() {
                        let name = self.new_project_name.trim().to_string();
                        if name.is_empty()
                            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
                        {
                            self.message =
                                Some(("Give the project a plain folder name.".into(), true));
                        } else {
                            let target = parent.join(&name);
                            match std::fs::create_dir_all(&target) {
                                Ok(()) => {
                                    self.new_project_parent = None;
                                    self.new_project_name.clear();
                                    self.add_folder(&target.display().to_string());
                                    if let Ok(root) = std::fs::canonicalize(&target) {
                                        self.open_project(root);
                                    }
                                }
                                Err(e) => {
                                    self.message =
                                        Some((format!("Could not create project: {e}"), true));
                                }
                            }
                        }
                    }
                    if quiet_button(ui, "Cancel").clicked() {
                        self.new_project_parent = None;
                    }
                });
            }
        });

        card(ui, |ui| {
            card_title(ui, "Add an existing project");
            if primary_button(ui, &format!("{}  Choose folder", ph::FOLDER_OPEN)).clicked() {
                self.pick_folder();
            }
            ui.add_space(14.0);
            ui.label(muted_text("…or paste a path:"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.folder_input)
                        .hint_text("C:\\Users\\you\\Documents")
                        .desired_width(420.0),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if secondary_button(ui, "Add").clicked() || enter {
                    let input = self.folder_input.clone();
                    self.add_folder(&input);
                }
            });
        });
        self.message_line(ui);
    }

    fn editor_tree(&mut self, ui: &mut egui::Ui, dir: &Path, depth: usize) {
        if depth > 8 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort_by_key(|p| {
            (
                !p.is_dir(),
                p.file_name().map(|n| n.to_string_lossy().to_lowercase()),
            )
        });
        for path in entries {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            ui.horizontal(|ui| {
                ui.add_space(depth as f32 * 14.0);
                if path.is_dir() {
                    let expanded = self.expanded_dirs.contains(&path);
                    if quiet_button(ui, if expanded { "▾" } else { "▸" }).clicked() {
                        if expanded {
                            self.expanded_dirs.remove(&path);
                        } else {
                            self.expanded_dirs.insert(path.clone());
                        }
                    }
                    let selected = self.selected_path.as_ref() == Some(&path);
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{}  {name}",
                                    if expanded {
                                        ph::FOLDER_OPEN
                                    } else {
                                        ph::FOLDER
                                    }
                                ))
                                .size(14.0)
                                .color(if selected {
                                    ACCENT
                                } else {
                                    INK
                                }),
                            )
                            .fill(if selected {
                                ACCENT_SOFT
                            } else {
                                egui::Color32::TRANSPARENT
                            })
                            .corner_radius(8.0),
                        )
                        .clicked()
                    {
                        self.selected_path = Some(path.clone());
                    }
                } else if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(format!("{}  {name}", ph::FILE_TEXT))
                                .size(14.0)
                                .color(INK),
                        )
                        .fill(egui::Color32::TRANSPARENT)
                        .corner_radius(8.0),
                    )
                    .clicked()
                {
                    self.open_file(path.clone());
                }
            });
            if path.is_dir() && self.expanded_dirs.contains(&path) {
                self.editor_tree(ui, &path, depth + 1);
            }
        }
    }

    fn editor_page(&mut self, ui: &mut egui::Ui) {
        // Ctrl+S saves the active tab.
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save_active_file();
        }
        let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
        if self.editor_project.is_none() {
            if let Some(first) = roots.first() {
                self.editor_project = Some(first.clone());
                self.expanded_dirs.insert(first.clone());
            }
        }
        ui.horizontal(|ui| {
            ui.label(serif("Editor", 28.0));
            ui.add_space(16.0);
            for root in &roots {
                let name = root
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| root.display().to_string());
                let selected = self.editor_project.as_ref() == Some(root);
                if secondary_button(ui, &name).clicked() && !selected {
                    self.open_project(root.clone());
                }
            }
        });
        ui.add_space(12.0);
        let Some(project) = self.editor_project.clone() else {
            ui.label(muted_text("Add a project first, in Projects."));
            return;
        };

        // Search by name and by text, inside the project.
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.file_filter)
                    .hint_text("Filter files by name")
                    .desired_width(220.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.text_search)
                    .hint_text("Search text in project")
                    .desired_width(240.0),
            );
            if secondary_button(ui, &format!("{}  Search", ph::MAGNIFYING_GLASS)).clicked()
                && !self.text_search.is_empty()
            {
                self.text_results = search_text_local(&project, &self.text_search);
            }
        });
        // File actions: create, rename, delete (to the app trash).
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let base_dir = self
                .selected_path
                .clone()
                .filter(|p| p.is_dir())
                .or_else(|| {
                    self.selected_path
                        .as_ref()
                        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                })
                .unwrap_or_else(|| project.clone());
            if secondary_button(ui, &format!("{}  New file", ph::FILE_PLUS)).clicked() {
                self.file_action = Some(FileAction::NewFile(base_dir.clone()));
                self.file_action_name.clear();
            }
            if secondary_button(ui, &format!("{}  New folder", ph::FOLDER_PLUS)).clicked() {
                self.file_action = Some(FileAction::NewFolder(base_dir.clone()));
                self.file_action_name.clear();
            }
            if let Some(selected) = self.selected_path.clone() {
                if selected != project {
                    if secondary_button(ui, &format!("{}  Rename", ph::PENCIL_SIMPLE)).clicked() {
                        self.file_action_name = selected
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        self.file_action = Some(FileAction::Rename(selected.clone()));
                    }
                    if secondary_button(ui, &format!("{}  Delete", ph::TRASH)).clicked() {
                        self.confirm_delete_path = Some(selected.clone());
                    }
                }
            }
        });
        if let Some(action) = self.file_action.clone() {
            ui.add_space(8.0);
            let (label, dir) = match &action {
                FileAction::NewFile(dir) => ("New file name:", dir.clone()),
                FileAction::NewFolder(dir) => ("New folder name:", dir.clone()),
                FileAction::Rename(path) => (
                    "Rename to:",
                    path.parent().map(|d| d.to_path_buf()).unwrap_or_default(),
                ),
            };
            ui.horizontal(|ui| {
                ui.label(muted_text(&format!("{label}  (in {})", dir.display())));
                ui.add(egui::TextEdit::singleline(&mut self.file_action_name).desired_width(260.0));
                if primary_button(ui, &format!("{}  Done", ph::CHECK)).clicked() {
                    self.apply_file_action(action.clone());
                }
                if quiet_button(ui, "Cancel").clicked() {
                    self.file_action = None;
                }
            });
        }
        if let Some(target) = self.confirm_delete_path.clone() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Move {} to the app trash?", target.display()))
                        .color(AMBER),
                );
                if secondary_button(ui, "Yes, move to trash").clicked() {
                    self.delete_to_trash(target);
                    self.confirm_delete_path = None;
                }
                if quiet_button(ui, "Cancel").clicked() {
                    self.confirm_delete_path = None;
                }
            });
        }
        if !self.text_results.is_empty() {
            ui.add_space(8.0);
            let results = self.text_results.clone();
            egui::ScrollArea::vertical()
                .id_salt("text_results")
                .max_height(150.0)
                .show(ui, |ui| {
                    for (path, line, text) in &results {
                        let label = format!(
                            "{}:{}  {}",
                            path.strip_prefix(&project).unwrap_or(path).display(),
                            line,
                            text
                        );
                        if quiet_button(ui, &label).clicked() {
                            self.open_file(path.clone());
                        }
                    }
                });
        }
        ui.add_space(12.0);

        ui.horizontal_top(|ui| {
            // File tree
            egui::Frame::new()
                .fill(CARD)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .corner_radius(16.0)
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(250.0);
                    egui::ScrollArea::vertical()
                        .id_salt("editor_tree")
                        .max_height(560.0)
                        .show(ui, |ui| {
                            if self.file_filter.is_empty() {
                                self.editor_tree(ui, &project, 0);
                            } else {
                                let filter = self.file_filter.to_lowercase();
                                for path in list_files_local(&project) {
                                    let rel = path
                                        .strip_prefix(&project)
                                        .unwrap_or(&path)
                                        .display()
                                        .to_string();
                                    if rel.to_lowercase().contains(&filter)
                                        && quiet_button(ui, &rel).clicked()
                                    {
                                        self.open_file(path.clone());
                                    }
                                }
                            }
                        });
                });
            ui.add_space(14.0);

            // Tabs + editor
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 290.0).max(320.0));
                if self.open_files.is_empty() {
                    ui.label(muted_text("Open a file from the tree to start editing."));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        let mut close: Option<usize> = None;
                        for (i, file) in self.open_files.iter().enumerate() {
                            let name = file
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            let dirty = file.content != file.saved;
                            let label = if dirty { format!("● {name}") } else { name };
                            let selected = i == self.active_tab;
                            let button = egui::Button::new(
                                egui::RichText::new(label).size(13.5).color(if selected {
                                    CARD
                                } else {
                                    INK
                                }),
                            )
                            .fill(if selected { ACCENT } else { CARD })
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .corner_radius(9.0);
                            if ui.add(button).clicked() {
                                self.active_tab = i;
                            }
                            if quiet_button(ui, "×").clicked() {
                                close = Some(i);
                            }
                        }
                        if let Some(i) = close {
                            self.open_files.remove(i);
                            if self.active_tab >= self.open_files.len() && self.active_tab > 0 {
                                self.active_tab -= 1;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    if let Some(file) = self.open_files.get(self.active_tab) {
                        ui.horizontal(|ui| {
                            ui.label(muted_text(&file.path.display().to_string()));
                            if file.content != file.saved {
                                ui.label(
                                    egui::RichText::new("Unsaved changes — Ctrl+S to save")
                                        .size(13.5)
                                        .color(AMBER),
                                );
                            }
                        });
                    }
                    ui.add_space(6.0);
                    if let Some(file) = self.open_files.get_mut(self.active_tab) {
                        let syntax = syntax_for(&file.path);
                        static THEME: std::sync::LazyLock<egui_code_editor::Color32Theme> =
                            std::sync::LazyLock::new(|| {
                                egui_code_editor::ColorTheme::GITHUB_LIGHT.into()
                            });
                        egui_code_editor::CodeEditor::default()
                            .id_source(format!("editor-{}", file.path.display()))
                            .with_fontsize(13.5)
                            .with_theme(&THEME)
                            .with_numlines(true)
                            .with_rows(32)
                            .show(ui, &mut file.content, &syntax);
                    }
                    ui.add_space(8.0);
                    if primary_button(ui, &format!("{}  Save (Ctrl+S)", ph::FLOPPY_DISK)).clicked()
                    {
                        self.save_active_file();
                    }
                }
            });
        });
        self.message_line(ui);
    }

    fn approvals_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("Approvals", 28.0));
        ui.add_space(6.0);
        ui.label(muted_text(
            "Changes your Muse proposes. Nothing is written until you approve it here.",
        ));
        ui.add_space(12.0);
        card(ui, |ui| {
            card_title(ui, "Permissions");
            self.permission_picker(ui, None);
        });

        let pending: Vec<Proposal> = self
            .proposals
            .iter()
            .filter(|p| p.status == ProposalStatus::Pending)
            .cloned()
            .collect();
        if pending.is_empty() {
            card(ui, |ui| {
                ui.label(muted_text("No pending proposals. When your Muse wants to write, edit or delete, it will ask here first."));
            });
        }
        for proposal in &pending {
            let proposal = proposal.clone();
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let kind_label = match proposal.kind {
                        ProposalKind::Write => "Write",
                        ProposalKind::Edit => "Edit",
                        ProposalKind::Delete => "Delete",
                        ProposalKind::Command => "Run command",
                    };
                    ui.label(
                        egui::RichText::new(format!("{kind_label} — {}", proposal.summary))
                            .size(16.0)
                            .strong()
                            .color(INK),
                    );
                });
                ui.label(muted_text(&proposal.path.display().to_string()));
                if proposal.kind == ProposalKind::Command {
                    if let Some(command) = &proposal.command {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            icon_label(ui, ph::TERMINAL_WINDOW, 18.0, ACCENT);
                            ui.label(
                                egui::RichText::new(command)
                                    .monospace()
                                    .size(14.0)
                                    .strong()
                                    .color(INK),
                            );
                        });
                        ui.label(muted_text(
                            "Runs on this PC in the folder above, with a timeout. Output is captured and recorded.",
                        ));
                    }
                }
                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(BG)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .corner_radius(12.0)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(format!("diff-{}", proposal.id))
                            .max_height(280.0)
                            .show(ui, |ui| {
                                for line in proposal.diff.lines() {
                                    let color = if line.starts_with("+ ") {
                                        GREEN
                                    } else if line.starts_with("- ") {
                                        RED
                                    } else {
                                        MUTED
                                    };
                                    ui.label(
                                        egui::RichText::new(line)
                                            .monospace()
                                            .size(12.5)
                                            .color(color),
                                    );
                                }
                            });
                    });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, &format!("{}  Approve", ph::CHECK)).clicked() {
                        match approve_proposal(&self.config, &self.config_path, &proposal.id) {
                            Ok(_) => {
                                self.message =
                                    Some((format!("Applied: {}", proposal.summary), false));
                            }
                            Err(e) => {
                                self.message = Some((format!("Could not apply: {e:#}"), true));
                            }
                        }
                        self.last_proposals_read = Instant::now() - Duration::from_secs(10);
                        self.refresh_proposals();
                    }
                    if secondary_button(ui, &format!("{}  Deny", ph::X)).clicked() {
                        match reject_proposal(&self.config, &self.config_path, &proposal.id) {
                            Ok(_) => {
                                self.message =
                                    Some((format!("Denied: {}", proposal.summary), false));
                            }
                            Err(e) => {
                                self.message = Some((format!("Could not deny: {e:#}"), true));
                            }
                        }
                        self.last_proposals_read = Instant::now() - Duration::from_secs(10);
                        self.refresh_proposals();
                    }
                    if quiet_button(ui, "Always allow this").clicked() {
                        // Rule: this kind of action, in this project.
                        let kind_str = match proposal.kind {
                            ProposalKind::Write => "write",
                            ProposalKind::Edit => "edit",
                            ProposalKind::Delete => "delete",
                            ProposalKind::Command => "command",
                        };
                        let root = self
                            .config
                            .canonical_roots()
                            .into_iter()
                            .find(|r| proposal.path.starts_with(r));
                        if let Some(root) = root {
                            let rule = AllowRule {
                                kind: kind_str.to_string(),
                                root,
                            };
                            if !self.config.always_allow.contains(&rule) {
                                self.config.always_allow.push(rule);
                            }
                            if self.config.permission_mode == "ask" {
                                self.config.permission_mode = "rules".into();
                            }
                            let _ = self.save();
                            self.restart_server();
                        }
                        match approve_proposal(&self.config, &self.config_path, &proposal.id) {
                            Ok(_) => {
                                self.message = Some((
                                    "Applied, and this kind of change will not ask again in this project. Revoke it in Settings.".into(),
                                    false,
                                ));
                            }
                            Err(e) => {
                                self.message = Some((format!("Could not apply: {e:#}"), true));
                            }
                        }
                        self.last_proposals_read = Instant::now() - Duration::from_secs(10);
                        self.refresh_proposals();
                    }
                });
            });
        }

        // History with undo
        let history: Vec<Proposal> = self
            .proposals
            .iter()
            .rev()
            .filter(|p| p.status != ProposalStatus::Pending)
            .take(30)
            .cloned()
            .collect();
        if !history.is_empty() {
            ui.add_space(6.0);
            ui.label(serif("Change history", 22.0));
            ui.add_space(10.0);
            card(ui, |ui| {
                for item in &history {
                    ui.horizontal(|ui| {
                        let (label, color) = match item.status {
                            ProposalStatus::Applied => ("Applied", GREEN),
                            ProposalStatus::Rejected => ("Denied / undone", MUTED),
                            ProposalStatus::Failed => ("Failed", RED),
                            ProposalStatus::Pending => ("Pending", AMBER),
                        };
                        ui.label(egui::RichText::new(label).size(13.5).color(color));
                        ui.label(body(&item.summary));
                        ui.label(muted_text(&item.path.display().to_string()));
                        if item.kind == ProposalKind::Command {
                            if let Some(code) = item.exit_code {
                                ui.label(muted_text(&format!("exit {code}")));
                            }
                        }
                        if item.status == ProposalStatus::Applied
                            && item.kind != ProposalKind::Command
                        {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if quiet_button(ui, "Undo").clicked() {
                                        match undo_proposal(
                                            &self.config,
                                            &self.config_path,
                                            &item.id,
                                        ) {
                                            Ok(_) => {
                                                self.message = Some((
                                                    format!("Undone: {}", item.summary),
                                                    false,
                                                ));
                                            }
                                            Err(e) => {
                                                self.message =
                                                    Some((format!("Could not undo: {e:#}"), true));
                                            }
                                        }
                                        self.last_proposals_read =
                                            Instant::now() - Duration::from_secs(10);
                                        self.refresh_proposals();
                                    }
                                },
                            );
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        }
        self.message_line(ui);
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("Settings", 28.0));
        ui.add_space(20.0);

        // Token: hidden unless explicitly revealed, with a warning.
        card(ui, |ui| {
            card_title(ui, "Your token");
            ui.label(muted_text(
                "The key your Muse uses to connect. Treat it like a password: enter it only in the secure card your Muse shows you, never in chat or screenshots.",
            ));
            ui.add_space(12.0);
            if self.show_token {
                egui::Frame::new()
                    .fill(ACCENT_SOFT)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .corner_radius(12.0)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(&self.config.token)
                                .monospace()
                                .size(13.0)
                                .color(INK),
                        );
                    });
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "Anyone who sees this can read your authorized folders. Hide it before sharing your screen.",
                    )
                    .size(13.5)
                    .color(AMBER),
                );
                ui.add_space(10.0);
            }
            ui.horizontal(|ui| {
                let just_copied = self
                    .copied_until
                    .map(|until| Instant::now() < until)
                    .unwrap_or(false);
                let copy_label = if just_copied { "Copied" } else { "Copy token" };
                if primary_button(ui, copy_label).clicked() {
                    self.copy_token();
                }
                let label = if self.show_token { "Hide" } else { "Show" };
                if secondary_button(ui, label).clicked() {
                    self.show_token = !self.show_token;
                }
                if quiet_button(ui, "Generate new token").clicked() {
                    self.confirm_token = true;
                }
            });
            if self.confirm_token {
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new("The old token will stop working immediately. Continue?")
                        .color(AMBER),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Yes, generate new").clicked() {
                        self.config.regenerate_token();
                        self.confirm_token = false;
                        // New token stays hidden too; copy it, don't display it.
                        self.show_token = false;
                        if self.save() {
                            self.message = Some((
                                "New token generated. Copy it and give it to your Muse.".into(),
                                false,
                            ));
                            self.restart_server();
                        }
                    }
                    if quiet_button(ui, "Cancel").clicked() {
                        self.confirm_token = false;
                    }
                });
            }
        });

        card(ui, |ui| {
            card_title(ui, "Connection address");
            ui.label(muted_text(
                "127.0.0.1 is this PC only — that is correct: Connect your Muse publishes it privately as https://this-pc.your-tailnet.ts.net through Tailscale serve. You do not need the 100.x address, and a Muse cannot use its saved token over a plain IP address.",
            ));
            if let Some(ip) = self.tailscale_ip.clone() {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    status_dot(ui, GREEN);
                    ui.label(body(&format!("Tailscale detected: {ip}")));
                    if secondary_button(ui, "Use this address").clicked() {
                        self.bind_input = format!("{ip}:8765");
                    }
                });
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.bind_input)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(220.0),
                );
                if secondary_button(ui, "Save address").clicked() {
                    match validate_bind(&self.bind_input) {
                        Ok(addr) => {
                            self.config.bind = addr.to_string();
                            if self.save() {
                                self.message =
                                    Some((format!("Listening address set to {addr}."), false));
                                self.restart_server();
                            }
                        }
                        Err(e) => self.message = Some((format!("{e:#}"), true)),
                    }
                }
            });
            if is_unspecified_bind(&self.bind_input) {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "0.0.0.0 exposes the bridge to your whole local network. Keep 127.0.0.1 and connect through Tailscale instead.",
                    )
                    .color(RED),
                );
            }
        });

        card(ui, |ui| {
            card_title(ui, "Permissions");
            self.permission_picker(ui, None);
            ui.add_space(14.0);
            ui.label(
                egui::RichText::new("Always-allow rules")
                    .size(15.0)
                    .strong()
                    .color(INK),
            );
            ui.add_space(6.0);
            if self.config.always_allow.is_empty() {
                ui.label(muted_text(
                    "None yet. Use \u{201c}Always allow this\u{201d} on a proposal to add one.",
                ));
            } else {
                let rules = self.config.always_allow.clone();
                for (i, rule) in rules.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(body(&format!("{} in {}", rule.kind, rule.root.display())));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if quiet_button(ui, "Revoke").clicked() {
                                self.config.always_allow.remove(i);
                                let _ = self.save();
                                self.restart_server();
                                self.message = Some(("Rule revoked.".into(), false));
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            }
            ui.add_space(10.0);
            ui.label(muted_text(
                "Backups, trash, proposals and the audit log live next to your config, outside the install folder, so updates never touch them.",
            ));
        });

        card(ui, |ui| {
            card_title(ui, "About");
            ui.label(muted_text(&format!(
                "Muse Codex v{}",
                env!("CARGO_PKG_VERSION")
            )));
            ui.label(muted_text(&format!(
                "Config: {}",
                self.config_path.display()
            )));
            ui.label(muted_text("Open source: github.com/Sniper865/Muse-Codex"));
        });
        self.message_line(ui);
    }
}

fn step_badge(ui: &mut egui::Ui, number: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 13.0, ACCENT_SOFT);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        number,
        egui::FontId::proportional(14.0),
        ACCENT,
    );
    ui.add_space(4.0);
}

impl TunnelState {
    /// Cheap clone for matching in the UI without holding a borrow.
    fn clone_shallow(&self) -> TunnelState {
        match self {
            TunnelState::Off => TunnelState::Off,
            TunnelState::Connecting(kind) => TunnelState::Connecting(*kind),
            TunnelState::Active(url) => TunnelState::Active(url.clone()),
            TunnelState::Failed(e) => TunnelState::Failed(e.clone()),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_server();
        self.poll_tunnel();
        self.poll_tailscale();
        self.refresh_activity();
        self.refresh_proposals();
        self.refresh_chats();
        self.poll_update();
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        if self.needs_setup() {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(egui::Margin::same(28)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.set_max_width(560.0);
                            self.setup_page(ui);
                        });
                    });
                });
            return;
        }

        egui::Panel::left("sidebar")
            .resizable(false)
            .default_size(232.0)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ui, |ui| {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
                    draw_mark(ui.painter(), rect.center(), 12.0);
                    ui.label(serif("Muse Codex", 19.0));
                });
                ui.add_space(26.0);
                let pending = self.pending_count();
                let orders = self.pending_orders();
                for (page, icon, label) in [
                    (Page::Status, ph::HOUSE, "Home".to_string()),
                    (
                        Page::Chat,
                        ph::CHAT_CIRCLE_TEXT,
                        if orders > 0 {
                            format!("Chat ({orders})")
                        } else {
                            "Chat".to_string()
                        },
                    ),
                    (Page::Folders, ph::FOLDERS, "Projects".to_string()),
                    (Page::Editor, ph::CODE, "Editor".to_string()),
                    (
                        Page::Approvals,
                        ph::CHECK_CIRCLE,
                        if pending > 0 {
                            format!("Approvals ({pending})")
                        } else {
                            "Approvals".to_string()
                        },
                    ),
                    (Page::Activity, ph::PULSE, "Activity".to_string()),
                    (Page::Settings, ph::GEAR, "Settings".to_string()),
                ] {
                    if nav_item(ui, icon, &label, self.page == page) {
                        self.page = page;
                    }
                    ui.add_space(4.0);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(6.0);
                    ui.label(muted_text(&format!("v{}", env!("CARGO_PKG_VERSION"))));
                    ui.add_space(8.0);
                    let (dot, text) = match &self.tunnel_state {
                        TunnelState::Active(_) if self.paused => (AMBER, "Paused"),
                        TunnelState::Active(_) => (GREEN, "Connected"),
                        TunnelState::Connecting(_) => (AMBER, "Connecting"),
                        TunnelState::Failed(_) => (RED, "Connection failed"),
                        TunnelState::Off => match &self.state {
                            ServerState::Running if self.paused => (AMBER, "Paused"),
                            ServerState::Running => (GREEN, "Ready"),
                            ServerState::Waiting => (AMBER, "Waiting"),
                            ServerState::Stopped => (MUTED, "Stopped"),
                            ServerState::Failed(_) => (RED, "Error"),
                        },
                    };
                    ui.horizontal(|ui| {
                        status_dot(ui, dot);
                        ui.label(muted_text(text));
                    });
                    ui.add_space(6.0);
                    let (pdot, ptext) = match self.config.permission_mode.as_str() {
                        "full" => (RED, "Full approval ON"),
                        "rules" => (AMBER, "Always-allow rules"),
                        _ => (GREEN, "Ask every time"),
                    };
                    ui.horizontal(|ui| {
                        status_dot(ui, pdot);
                        ui.label(muted_text(ptext));
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(32)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_max_width(match self.page {
                        Page::Editor | Page::Chat => 1400.0,
                        _ => 780.0,
                    });
                    // Update banner: visible, never silent.
                    if let Some(version) = self.update_available.clone() {
                        card(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(body(&format!(
                                    "Muse Codex {version} is available."
                                )));
                                if self.update_busy {
                                    ui.spinner();
                                    ui.label(muted_text("Downloading… the app will restart."));
                                } else if primary_button(ui, "Update now").clicked() {
                                    self.update_busy = true;
                                    std::thread::spawn(|| {
                                        let _ = crate::update::download_and_restart();
                                    });
                                }
                                if quiet_button(ui, "Later").clicked() {
                                    self.update_available = None;
                                }
                            });
                        });
                    }
                    // Full-approval warning, always visible while active.
                    if self.config.permission_mode == "full" {
                        card(ui, |ui| {
                            ui.horizontal(|ui| {
                                status_dot(ui, RED);
                                ui.label(
                                    egui::RichText::new(
                                        "Full approval is ON: your Muse changes files automatically, without asking.",
                                    )
                                    .size(14.5)
                                    .strong()
                                    .color(RED),
                                );
                                if secondary_button(ui, "Turn off").clicked() {
                                    self.config.permission_mode = "ask".into();
                                    let _ = self.save();
                                    self.restart_server();
                                }
                                let pause_label = if self.paused { "Resume access" } else { "Pause access" };
                                if secondary_button(ui, pause_label).clicked() {
                                    self.toggle_pause();
                                }
                            });
                        });
                    }
                    match self.page {
                        Page::Status => self.status_page(ui),
                        Page::Chat => self.chat_page(ui),
                        Page::Folders => self.projects_page(ui),
                        Page::Editor => self.editor_page(ui),
                        Page::Approvals => self.approvals_page(ui),
                        Page::Activity => self.activity_page(ui),
                        Page::Settings => self.settings_page(ui),
                    }
                });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Closing the app disconnects: public tunnel dies with its ssh,
        // and our Tailscale serve handler is turned off (only ours).
        self.stop_connection_blocking();
        self.stop_server();
    }
}

fn list_files_local(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() > 5000 {
            break;
        }
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name == ".git" || name == "target" || name == "node_modules" {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}

fn search_text_local(root: &Path, query: &str) -> Vec<(PathBuf, usize, String)> {
    let needle = query.to_lowercase();
    let mut results = Vec::new();
    for path in list_files_local(root) {
        if results.len() >= 200 {
            break;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > 1024 * 1024 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                results.push((path.clone(), i + 1, line.trim().chars().take(160).collect()));
                if results.len() >= 200 {
                    break;
                }
            }
        }
    }
    results
}

fn syntax_for(path: &Path) -> egui_code_editor::Syntax {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "rs" => egui_code_editor::Syntax::rust(),
        "py" => egui_code_editor::Syntax::python(),
        _ => egui_code_editor::Syntax::default(),
    }
}

fn nav_item(ui: &mut egui::Ui, glyph: &str, label: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 10.0, SELECTED);
    } else if response.hovered() {
        painter.rect_filled(rect, 10.0, egui::Color32::from_rgb(0xE7, 0xE3, 0xD7));
    }
    let color = if selected { INK } else { MUTED };
    painter.text(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(19.0),
        color,
    );
    painter.text(
        egui::pos2(rect.left() + 44.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(15.0),
        color,
    );
    response.clicked()
}

/// Segoe UI for body text and Georgia for display titles, loaded from the
/// fonts Windows already ships; egui's bundled fonts remain as fallback.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fonts_dir = std::env::var("SystemRoot")
        .map(|root| PathBuf::from(root).join("Fonts"))
        .unwrap_or_else(|_| PathBuf::from("C:\\Windows\\Fonts"));
    let mut load = |name: &str, file: &str| -> bool {
        match std::fs::read(fonts_dir.join(file)) {
            Ok(bytes) => {
                fonts.font_data.insert(
                    name.to_owned(),
                    std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                );
                true
            }
            Err(_) => false,
        }
    };
    if load("segoe-ui", "segoeui.ttf") {
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe-ui".to_owned());
    }
    let mut serif_family: Vec<String> = Vec::new();
    if load("georgia", "georgia.ttf") {
        serif_family.push("georgia".to_owned());
    }
    if let Some(proportional) = fonts.families.get(&egui::FontFamily::Proportional) {
        serif_family.extend(proportional.iter().cloned());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("serif".into()), serif_family);
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

pub fn run(config: Config, config_path: PathBuf, first_run: bool) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Muse Codex")
            .with_inner_size([1100.0, 740.0])
            .with_min_inner_size([880.0, 580.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Muse Codex",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            let mut style = (*cc.egui_ctx.global_style()).clone();
            style.visuals = egui::Visuals::light();
            style.visuals.panel_fill = BG;
            style.visuals.window_fill = BG;
            style.visuals.extreme_bg_color = CARD;
            style.visuals.faint_bg_color = SIDEBAR;
            style.visuals.override_text_color = Some(INK);
            style.visuals.hyperlink_color = ACCENT;
            style.visuals.selection.bg_fill = ACCENT_SOFT;
            style.visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);
            for widget in [
                &mut style.visuals.widgets.noninteractive,
                &mut style.visuals.widgets.inactive,
                &mut style.visuals.widgets.hovered,
                &mut style.visuals.widgets.active,
                &mut style.visuals.widgets.open,
            ] {
                widget.corner_radius = 10.0.into();
                widget.fg_stroke = egui::Stroke::new(1.0, INK);
            }
            style.visuals.widgets.inactive.bg_fill = CARD;
            style.visuals.widgets.inactive.weak_bg_fill = CARD;
            style.visuals.widgets.hovered.bg_fill = BG;
            style.visuals.widgets.hovered.weak_bg_fill = BG;
            style.visuals.widgets.active.bg_fill = ACCENT_SOFT;
            style.visuals.widgets.active.weak_bg_fill = ACCENT_SOFT;
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.spacing.button_padding = egui::vec2(16.0, 8.0);
            cc.egui_ctx.set_global_style(style);
            Ok(Box::new(App::new(config, config_path, first_run)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_range_detection() {
        assert!(is_tailscale_ip("100.64.0.1"));
        assert!(is_tailscale_ip("100.127.255.254"));
        assert!(!is_tailscale_ip("100.128.0.1"));
        assert!(!is_tailscale_ip("100.63.0.1"));
        assert!(!is_tailscale_ip("192.168.1.1"));
        assert!(!is_tailscale_ip("not-an-ip"));
    }

    #[test]
    fn audit_line_formatting() {
        let line =
            r#"{"ts":"2026-12-26T21:59:00+00:00","op":"list","path":"C:\\Docs","result":"ok"}"#;
        assert_eq!(format_audit_line(line), "21:59:00  list  C:\\Docs  → ok");
        assert_eq!(format_audit_line("garbage"), "garbage");
    }
}
