//! Native desktop GUI (egui/eframe). Double-clicking the executable opens
//! this window; no terminal is involved in normal use.

use anyhow::Result;
use eframe::egui;
use musecodex::{
    audit_path, is_unspecified_bind, load_shared_state, save_shared_state, state_path_for,
    validate_bind, Config, SharedState,
};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BG: egui::Color32 = egui::Color32::from_rgb(24, 24, 27);
const SIDEBAR: egui::Color32 = egui::Color32::from_rgb(31, 31, 35);
const CARD: egui::Color32 = egui::Color32::from_rgb(38, 38, 43);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(56, 189, 248);
const MUTED: egui::Color32 = egui::Color32::from_rgb(161, 161, 170);
const GREEN: egui::Color32 = egui::Color32::from_rgb(74, 222, 128);
const AMBER: egui::Color32 = egui::Color32::from_rgb(251, 191, 36);
const RED: egui::Color32 = egui::Color32::from_rgb(248, 113, 113);

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Status,
    Folders,
    Activity,
    Settings,
}

enum TunnelState {
    Off,
    Downloading,
    Connecting,
    Active(String),
    Failed(String),
}

enum TunnelEvent {
    Ready(PathBuf),
    Url(String),
    Failed(String),
}

struct TunnelHandle {
    child: Option<Child>,
    events: mpsc::Receiver<TunnelEvent>,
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
            page: if first_run {
                Page::Folders
            } else {
                Page::Status
            },
            server: None,
            state: ServerState::Stopped,
            paused,
            message: None,
            folder_input: String::new(),
            bind_input,
            confirm_remove: None,
            confirm_token: false,
            show_token: first_run,
            copied_until: None,
            tunnel: None,
            tunnel_state: TunnelState::Off,
            url_copied_until: None,
            activity: Vec::new(),
            last_activity_read: Instant::now() - Duration::from_secs(10),
            tailscale_ip: detect_tailscale_ip(),
        };
        app.maybe_autostart();
        app
    }

    fn has_folders(&self) -> bool {
        !self.config.canonical_roots().is_empty()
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

    fn copy_to_clipboard(&mut self, text: &str, what: &str) -> bool {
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
        // Write to the OS clipboard directly with arboard and read it back
        // to verify. egui's ctx.copy_text alone silently did nothing in
        // v0.2.0 because eframe was built without its `clipboard` feature.
        let token = self.config.token.clone();
        if self.copy_to_clipboard(&token, "token") {
            self.copied_until = Some(Instant::now() + Duration::from_secs(3));
        } else {
            self.copied_until = None;
        }
    }

    fn start_tunnel(&mut self) {
        if self.tunnel.is_some() {
            return;
        }
        if !self.has_folders() {
            self.message = Some((
                "Add a folder first; the tunnel needs the bridge running.".into(),
                true,
            ));
            return;
        }
        // The tunnel only ever points at localhost. If the bridge was
        // bound to a Tailscale address, move it back to 127.0.0.1.
        let port = self
            .config
            .bind
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8765);
        let local_bind = format!("127.0.0.1:{port}");
        if self.config.bind != local_bind {
            self.config.bind = local_bind.clone();
            self.bind_input = local_bind;
            if !self.save() {
                return;
            }
        }
        self.start_server();

        let dir = self
            .config_path
            .parent()
            .map(|d| d.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let (tx, rx) = mpsc::channel();
        self.tunnel = Some(TunnelHandle {
            child: None,
            events: rx,
        });
        self.tunnel_state = TunnelState::Downloading;
        std::thread::spawn(move || {
            let exe = match crate::tunnel::ensure_cloudflared(&dir) {
                Ok(exe) => exe,
                Err(e) => {
                    let _ = tx.send(TunnelEvent::Failed(format!("{e:#}")));
                    return;
                }
            };
            // The child process is spawned by the UI thread (it owns the
            // handle so it can kill it); this thread only fetched the
            // verified binary.
            let _ = tx.send(TunnelEvent::Ready(exe));
        });
    }

    fn spawn_cloudflared(&mut self, exe: PathBuf) {
        let port = self
            .config
            .bind
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8765);
        let mut cmd = Command::new(&exe);
        cmd.args([
            "tunnel",
            "--url",
            &format!("http://127.0.0.1:{port}"),
            "--no-autoupdate",
        ])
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
                self.tunnel_state = TunnelState::Connecting;
                if let Some(handle) = &mut self.tunnel {
                    // Forward cloudflared's log lines to the UI via a
                    // second channel merged into the same receiver by
                    // reusing a forwarding thread per stream.
                    let (tx, rx) = mpsc::channel::<TunnelEvent>();
                    if let Some(stderr) = child.stderr.take() {
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                                if let Some(url) = crate::tunnel::parse_tunnel_url(&line) {
                                    let _ = tx.send(TunnelEvent::Url(url));
                                }
                            }
                        });
                    }
                    if let Some(stdout) = child.stdout.take() {
                        std::thread::spawn(move || {
                            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                                if let Some(url) = crate::tunnel::parse_tunnel_url(&line) {
                                    let _ = tx.send(TunnelEvent::Url(url));
                                }
                            }
                        });
                    }
                    handle.events = rx;
                    handle.child = Some(child);
                }
            }
            Err(e) => {
                self.tunnel = None;
                self.tunnel_state =
                    TunnelState::Failed(format!("Could not start cloudflared: {e}"));
            }
        }
    }

    fn stop_tunnel(&mut self) {
        if let Some(mut handle) = self.tunnel.take() {
            if let Some(mut child) = handle.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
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
                TunnelEvent::Ready(exe) => self.spawn_cloudflared(exe),
                TunnelEvent::Url(url) => {
                    self.tunnel_state = TunnelState::Active(url);
                }
                TunnelEvent::Failed(e) => {
                    self.tunnel = None;
                    self.tunnel_state = TunnelState::Failed(e);
                }
            }
        }
        // If cloudflared died on its own, say so instead of showing a
        // dead URL as active.
        let mut died = false;
        if let Some(handle) = &mut self.tunnel {
            if let Some(child) = &mut handle.child {
                if let Ok(Some(_status)) = child.try_wait() {
                    died = true;
                }
            }
        }
        if died {
            self.tunnel = None;
            self.tunnel_state = TunnelState::Failed(
                "The tunnel process stopped. Turn it on again to get a new address.".into(),
            );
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

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(14.0)
        .inner_margin(egui::Margin::same(18))
        .show(ui, add);
    ui.add_space(14.0);
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(26.0)
            .strong()
            .color(egui::Color32::WHITE),
    );
    ui.add_space(6.0);
}

fn muted(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(14.0).color(MUTED));
}

impl App {
    fn status_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Your Muse, at home on this PC");
        muted(
            ui,
            "This is where your Muse lives on your computer: the folders and projects it can see, what it has read, and the keys to pause or disconnect it. Read-only for now, over your private Tailscale network, nothing exposed to the internet.",
        );
        ui.add_space(16.0);

        if self.first_run {
            card(ui, |ui| {
                ui.label(
                    egui::RichText::new("Welcome — setup is almost done")
                        .size(17.0)
                        .strong()
                        .color(ACCENT),
                );
                ui.add_space(6.0);
                muted(ui, "1. Copy your token below and give it to your Muse.");
                muted(ui, "2. Add a folder in the Folders section.");
                muted(
                    ui,
                    "3. The bridge starts by itself. That's it — no terminal.",
                );
            });
        }

        let (dot, label, detail) = match &self.state {
            ServerState::Running if self.paused => (
                AMBER,
                "Paused".to_string(),
                "Access is paused; your Muse cannot read anything right now.".to_string(),
            ),
            ServerState::Running => (
                GREEN,
                "Connected — your Muse can see your folders".to_string(),
                format!("Listening on http://{} · read-only · only the folders you authorized can be read.", self.config.bind),
            ),
            ServerState::Waiting => (
                AMBER,
                "Waiting for a folder".to_string(),
                "Add at least one authorized folder and the bridge will start.".to_string(),
            ),
            ServerState::Stopped => (
                MUTED,
                "Stopped".to_string(),
                "The bridge is not running.".to_string(),
            ),
            ServerState::Failed(e) => (RED, "Could not start".to_string(), e.clone()),
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("●").size(18.0).color(dot));
                ui.label(
                    egui::RichText::new(label)
                        .size(17.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                );
            });
            ui.add_space(6.0);
            muted(ui, &detail);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if matches!(self.state, ServerState::Running) {
                    if ui.button("Stop").clicked() {
                        self.stop_server();
                    }
                } else if ui.button("Start").clicked() {
                    self.maybe_autostart();
                }
                let pause_label = if self.paused {
                    "Resume access"
                } else {
                    "Pause access"
                };
                if ui.button(pause_label).clicked() {
                    self.paused = !self.paused;
                    let state = SharedState {
                        paused: self.paused,
                    };
                    if let Err(e) = save_shared_state(&state_path_for(&self.config_path), &state) {
                        self.message = Some((format!("Could not save pause state: {e:#}"), true));
                    }
                }
            });
        });

        card(ui, |ui| {
            ui.label(
                egui::RichText::new("Your token")
                    .size(17.0)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
            ui.add_space(6.0);
            muted(ui, "Give this to your Muse. Treat it like a password.");
            ui.add_space(10.0);
            let shown = if self.show_token {
                self.config.token.clone()
            } else {
                "•".repeat(32)
            };
            ui.label(
                egui::RichText::new(shown)
                    .monospace()
                    .size(13.0)
                    .color(ACCENT),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let just_copied = self
                    .copied_until
                    .map(|until| Instant::now() < until)
                    .unwrap_or(false);
                let copy_label = if just_copied {
                    "Copied ✓"
                } else {
                    "Copy token"
                };
                if ui.button(copy_label).clicked() {
                    self.copy_token();
                }
                let label = if self.show_token { "Hide" } else { "Show" };
                if ui.button(label).clicked() {
                    self.show_token = !self.show_token;
                }
                if ui.button("Generate new token").clicked() {
                    self.confirm_token = true;
                }
            });
            if self.confirm_token {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("The old token will stop working immediately. Continue?")
                        .color(AMBER),
                );
                ui.horizontal(|ui| {
                    if ui.button("Yes, generate new").clicked() {
                        self.config.regenerate_token();
                        self.confirm_token = false;
                        self.show_token = true;
                        if self.save() {
                            self.message =
                                Some(("New token generated. Give it to your Muse.".into(), false));
                            self.restart_server();
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_token = false;
                    }
                });
            }
        });

        card(ui, |ui| {
            ui.label(
                egui::RichText::new("Connect your Muse")
                    .size(17.0)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
            ui.add_space(6.0);
            muted(
                ui,
                "No Tailscale needed: turn on the built-in tunnel and your Muse reaches this PC through a temporary public https address. The address is on the internet, protected by your token; failed token attempts are rate-limited and logged. The address changes every time you turn the tunnel on, and stops working when you turn it off or close the app. Tailscale remains the more private option.",
            );
            ui.add_space(12.0);
            match &self.tunnel_state {
                TunnelState::Off => {
                    if ui.button("Turn on tunnel").clicked() {
                        self.start_tunnel();
                    }
                }
                TunnelState::Downloading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        muted(ui, &format!("Downloading the official Cloudflare tunnel client v{} (first time only, checksum-verified)…", crate::tunnel::CLOUDFLARED_VERSION));
                    });
                    if ui.button("Cancel").clicked() {
                        self.stop_tunnel();
                    }
                }
                TunnelState::Connecting => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        muted(ui, "Connecting…");
                    });
                    if ui.button("Turn off tunnel").clicked() {
                        self.stop_tunnel();
                    }
                }
                TunnelState::Active(url) => {
                    let url = url.clone();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("●").size(18.0).color(GREEN));
                        ui.label(
                            egui::RichText::new("Tunnel active")
                                .size(17.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        );
                    });
                    ui.add_space(8.0);
                    muted(ui, "Give this address and your token to your Muse:");
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(&url)
                            .monospace()
                            .size(14.0)
                            .color(ACCENT),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let just_copied = self
                            .url_copied_until
                            .map(|until| Instant::now() < until)
                            .unwrap_or(false);
                        let label = if just_copied {
                            "Copied ✓"
                        } else {
                            "Copy address"
                        };
                        if ui.button(label).clicked() && self.copy_to_clipboard(&url, "address") {
                            self.url_copied_until = Some(Instant::now() + Duration::from_secs(3));
                        }
                        if ui.button("Turn off tunnel").clicked() {
                            self.stop_tunnel();
                        }
                    });
                }
                TunnelState::Failed(e) => {
                    let e = e.clone();
                    ui.label(egui::RichText::new(format!("Tunnel failed: {e}")).color(RED));
                    ui.add_space(8.0);
                    if ui.button("Try again").clicked() {
                        self.tunnel_state = TunnelState::Off;
                        self.start_tunnel();
                    }
                }
            }
        });
    }

    fn folders_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Folders your Muse can see");
        muted(
            ui,
            "Your projects and folders, shared with your Muse. Everything else on this PC stays private.",
        );
        ui.add_space(16.0);

        card(ui, |ui| {
            if self.config.allowed_roots.is_empty() {
                muted(ui, "No folders yet. Add your first one below.");
            }
            let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
            for (i, root) in roots.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("📁").size(16.0));
                    ui.label(
                        egui::RichText::new(root.display().to_string())
                            .monospace()
                            .size(13.0)
                            .color(egui::Color32::WHITE),
                    );
                    if ui.button("Remove").clicked() {
                        self.confirm_remove = Some(i);
                    }
                });
                if self.confirm_remove == Some(i) {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Remove this folder from the allowlist?")
                                .color(AMBER),
                        );
                        if ui.button("Yes, remove").clicked() {
                            self.config.remove_root(i);
                            self.confirm_remove = None;
                            if self.save() {
                                self.message = Some(("Folder removed.".into(), false));
                                self.restart_server();
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_remove = None;
                        }
                    });
                }
                ui.add_space(6.0);
            }
        });

        card(ui, |ui| {
            ui.label(
                egui::RichText::new("Add a folder")
                    .size(17.0)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
            ui.add_space(10.0);
            if ui.button("Choose folder…").clicked() {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Choose a folder your Muse may read")
                    .pick_folder()
                {
                    self.add_folder(&dir.to_string_lossy());
                }
            }
            ui.add_space(12.0);
            muted(ui, "…or paste a path:");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.folder_input)
                        .hint_text("C:\\Users\\you\\Documents")
                        .desired_width(420.0),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Add").clicked() || enter {
                    let input = self.folder_input.clone();
                    self.add_folder(&input);
                }
            });
        });
    }

    fn activity_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "What your Muse has read");
        muted(
            ui,
            "Every access is recorded here. Tokens and file contents are never logged.",
        );
        ui.add_space(16.0);
        card(ui, |ui| {
            if self.activity.is_empty() {
                muted(ui, "No activity yet.");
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
                        }
                    });
            }
        });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Settings");
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                egui::RichText::new("Listen address")
                    .size(17.0)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
            ui.add_space(6.0);
            muted(
                ui,
                "127.0.0.1 is this PC only. For Tailscale, use this PC's 100.x address so your Muse can reach it over your private network.",
            );
            if let Some(ip) = self.tailscale_ip.clone() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Tailscale detected: {ip}")).color(GREEN));
                    if ui.button("Use this address").clicked() {
                        self.bind_input = format!("{ip}:8765");
                    }
                });
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.bind_input)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(220.0),
                );
                if ui.button("Save address").clicked() {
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
                        "⚠ 0.0.0.0 exposes the bridge to your whole local network. Use your Tailscale 100.x address instead.",
                    )
                    .color(RED),
                );
            }
        });

        card(ui, |ui| {
            ui.label(
                egui::RichText::new("About")
                    .size(17.0)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
            ui.add_space(6.0);
            muted(
                ui,
                &format!("Muse Codex v{} — read-only", env!("CARGO_PKG_VERSION")),
            );
            muted(ui, &format!("Config: {}", self.config_path.display()));
            muted(ui, "Open source: github.com/Sniper865/Muse-Codex");
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_server();
        self.poll_tunnel();
        self.refresh_activity();
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        egui::Panel::left("sidebar")
            .resizable(false)
            .default_size(210.0)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ui, |ui| {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Muse Codex")
                        .size(20.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                );
                muted(ui, &format!("v{}", env!("CARGO_PKG_VERSION")));
                ui.add_space(24.0);
                for (page, label) in [
                    (Page::Status, "●  Home"),
                    (Page::Folders, "📁  Folders"),
                    (Page::Activity, "≡  Activity"),
                    (Page::Settings, "⚙  Settings"),
                ] {
                    let selected = self.page == page;
                    let text = egui::RichText::new(label).size(15.0).color(if selected {
                        egui::Color32::WHITE
                    } else {
                        MUTED
                    });
                    if ui
                        .add_sized(
                            [178.0, 36.0],
                            egui::Button::new(text)
                                .fill(if selected {
                                    CARD
                                } else {
                                    egui::Color32::TRANSPARENT
                                })
                                .corner_radius(9.0),
                        )
                        .clicked()
                    {
                        self.page = page;
                    }
                    ui.add_space(4.0);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    let (dot, text) = match &self.state {
                        ServerState::Running if self.paused => (AMBER, "Paused"),
                        ServerState::Running => (GREEN, "Listening"),
                        ServerState::Waiting => (AMBER, "Waiting"),
                        ServerState::Stopped => (MUTED, "Stopped"),
                        ServerState::Failed(_) => (RED, "Error"),
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("●").color(dot));
                        muted(ui, text);
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(28)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_max_width(760.0);
                    match self.page {
                        Page::Status => self.status_page(ui),
                        Page::Folders => self.folders_page(ui),
                        Page::Activity => self.activity_page(ui),
                        Page::Settings => self.settings_page(ui),
                    }
                    if let Some((text, is_error)) = &self.message {
                        ui.label(egui::RichText::new(text).size(14.0).color(if *is_error {
                            RED
                        } else {
                            GREEN
                        }));
                    }
                });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_tunnel();
        self.stop_server();
    }
}

pub fn run(config: Config, config_path: PathBuf, first_run: bool) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Muse Codex")
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Muse Codex",
        options,
        Box::new(move |cc| {
            let mut style = (*cc.egui_ctx.global_style()).clone();
            style.visuals = egui::Visuals::dark();
            style.visuals.panel_fill = BG;
            style.visuals.window_fill = BG;
            style.visuals.widgets.noninteractive.corner_radius = 9.0.into();
            style.visuals.widgets.inactive.corner_radius = 9.0.into();
            style.visuals.widgets.hovered.corner_radius = 9.0.into();
            style.visuals.widgets.active.corner_radius = 9.0.into();
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.spacing.button_padding = egui::vec2(14.0, 8.0);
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
