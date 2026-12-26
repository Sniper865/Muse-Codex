//! Native desktop GUI (egui/eframe). Double-clicking the executable opens
//! this window; no terminal is involved in normal use.
//!
//! Look and feel: warm cream, terracotta accent, serif display titles and
//! a quiet sidebar — a home for your Muse, not a server panel. Icons are
//! drawn with the egui painter (no icon font, so no tofu boxes), and the
//! token is never shown on screen unless explicitly revealed.

use anyhow::Result;
use eframe::egui;
use musecodex::{
    audit_path, is_unspecified_bind, load_shared_state, save_shared_state, state_path_for,
    validate_bind, Config, SharedState,
};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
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

#[derive(Clone, Copy, PartialEq)]
enum Icon {
    Home,
    Folder,
    Activity,
    Settings,
    Check,
}

/// Small line icons drawn with the painter, so nothing depends on an
/// icon font being present.
fn draw_icon(painter: &egui::Painter, rect: egui::Rect, icon: Icon, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.7, color);
    let c = rect.center();
    let s = rect.width() / 2.0;
    match icon {
        Icon::Home => {
            let roof_l = egui::pos2(c.x - s, c.y - s * 0.15);
            let roof_t = egui::pos2(c.x, c.y - s);
            let roof_r = egui::pos2(c.x + s, c.y - s * 0.15);
            painter.line_segment([roof_l, roof_t], stroke);
            painter.line_segment([roof_t, roof_r], stroke);
            let body_rect = egui::Rect::from_min_max(
                egui::pos2(c.x - s * 0.68, c.y - s * 0.28),
                egui::pos2(c.x + s * 0.68, c.y + s * 0.9),
            );
            painter.rect_stroke(body_rect, 2.0, stroke, egui::StrokeKind::Middle);
        }
        Icon::Folder => {
            let body_rect = egui::Rect::from_min_max(
                egui::pos2(c.x - s, c.y - s * 0.55),
                egui::pos2(c.x + s, c.y + s * 0.8),
            );
            painter.rect_stroke(body_rect, 3.0, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    egui::pos2(c.x - s, c.y - s * 0.55),
                    egui::pos2(c.x - s * 0.35, c.y - s * 0.55),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(c.x - s * 0.35, c.y - s * 0.55),
                    egui::pos2(c.x - s * 0.1, c.y - s * 0.2),
                ],
                stroke,
            );
        }
        Icon::Activity => {
            for (i, w) in [1.0_f32, 0.65, 0.85].iter().enumerate() {
                let y = c.y - s * 0.6 + i as f32 * s * 0.6;
                painter.line_segment(
                    [egui::pos2(c.x - s, y), egui::pos2(c.x - s + 2.0 * s * w, y)],
                    stroke,
                );
            }
        }
        Icon::Settings => {
            painter.circle_stroke(c, s * 0.42, stroke);
            for i in 0..6 {
                let a = i as f32 * std::f32::consts::FRAC_PI_3;
                let dir = egui::vec2(a.cos(), a.sin());
                painter.line_segment([c + dir * s * 0.62, c + dir * s * 0.95], stroke);
            }
        }
        Icon::Check => {
            painter.line_segment(
                [
                    egui::pos2(c.x - s * 0.8, c.y + s * 0.05),
                    egui::pos2(c.x - s * 0.25, c.y + s * 0.65),
                ],
                egui::Stroke::new(2.2, color),
            );
            painter.line_segment(
                [
                    egui::pos2(c.x - s * 0.25, c.y + s * 0.65),
                    egui::pos2(c.x + s * 0.85, c.y - s * 0.7),
                ],
                egui::Stroke::new(2.2, color),
            );
        }
    }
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
    Folders,
    Activity,
    Settings,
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
                "Two steps and your Muse can see the folders you choose, over your private Tailscale network. Read-only.",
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
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                        draw_icon(ui.painter(), rect, Icon::Check, GREEN);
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
            "The folders it can see, what it has read, and the keys to pause or disconnect it. Read-only.",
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
                    egui::RichText::new("Folders your Muse can see")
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
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                        draw_icon(ui.painter(), rect, Icon::Folder, MUTED);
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
                    "Nothing yet. What your Muse reads will appear here.",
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

    fn folders_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("Folders your Muse can see", 28.0));
        ui.add_space(6.0);
        ui.label(muted_text(
            "Your projects and folders, shared with your Muse. Everything else on this PC stays private.",
        ));
        ui.add_space(20.0);

        card(ui, |ui| {
            let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
            if roots.is_empty() {
                ui.label(muted_text("No folders yet. Add your first one below."));
            }
            for (i, root) in roots.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                    draw_icon(ui.painter(), rect, Icon::Folder, ACCENT);
                    ui.label(body(&root.display().to_string()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if quiet_button(ui, "Remove").clicked() {
                            self.confirm_remove = Some(i);
                        }
                    });
                });
                if self.confirm_remove == Some(i) {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Remove this folder from the allowlist?")
                                .color(AMBER),
                        );
                        if secondary_button(ui, "Yes, remove").clicked() {
                            self.config.remove_root(i);
                            self.confirm_remove = None;
                            if self.save() {
                                self.message = Some(("Folder removed.".into(), false));
                                self.restart_server();
                            }
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            self.confirm_remove = None;
                        }
                    });
                }
                ui.add_space(8.0);
            }
        });

        card(ui, |ui| {
            card_title(ui, "Add a folder");
            if primary_button(ui, "Choose folder").clicked() {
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

    fn activity_page(&mut self, ui: &mut egui::Ui) {
        ui.label(serif("What your Muse has read", 28.0));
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
            card_title(ui, "About");
            ui.label(muted_text(&format!(
                "Muse Codex v{} — read-only",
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
                for (page, icon, label) in [
                    (Page::Status, Icon::Home, "Home"),
                    (Page::Folders, Icon::Folder, "Folders"),
                    (Page::Activity, Icon::Activity, "Activity"),
                    (Page::Settings, Icon::Settings, "Settings"),
                ] {
                    if nav_item(ui, icon, label, self.page == page) {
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
                    ui.set_max_width(780.0);
                    match self.page {
                        Page::Status => self.status_page(ui),
                        Page::Folders => self.folders_page(ui),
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

fn nav_item(ui: &mut egui::Ui, icon: Icon, label: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 10.0, SELECTED);
    } else if response.hovered() {
        painter.rect_filled(rect, 10.0, egui::Color32::from_rgb(0xE7, 0xE3, 0xD7));
    }
    let color = if selected { INK } else { MUTED };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        egui::vec2(19.0, 19.0),
    );
    draw_icon(painter, icon_rect, icon, color);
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
