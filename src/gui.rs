//! Native desktop GUI (egui/eframe). Double-clicking the executable opens
//! this window; no terminal is involved in normal use.
//!
//! Look and feel: clean like Claude — narrow sidebar with chats,
//! no giant cards, dark by default with a warm-cream light option,
//! terracotta accent, interface in Spanish. Icons are
//! Phosphor (egui-phosphor, MIT), and the token is never shown on screen
//! unless explicitly revealed. Chat is an order inbox for the Muse.

use anyhow::Result;
use eframe::egui;
use egui_phosphor::regular as ph;
use musecodex::{
    add_user_message, approve_proposal, audit_path, cancel_order, chats_path, create_chat,
    delete_chat, duplicate_chat, export_chat_markdown, load_chats, load_proposals,
    load_shared_state, proposals_path, reject_proposal, rename_chat, save_shared_state,
    set_chat_pinned, set_chat_project, state_path_for, undo_proposal, AllowRule, Chat, ChatRole,
    Config, OrderStatus, Proposal, ProposalKind, ProposalStatus, SharedState,
};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Claude-style palette. Dark by default (like the reference Dani
/// sent); light keeps the warm cream. Stored in a thread-local set
/// each frame from the config, so every helper paints with the
/// active theme without threading it through every call.
#[derive(Clone, Copy)]
struct Palette {
    bg: egui::Color32,
    sidebar: egui::Color32,
    card: egui::Color32,
    border: egui::Color32,
    ink: egui::Color32,
    muted: egui::Color32,
    accent: egui::Color32,
    accent_soft: egui::Color32,
    selected: egui::Color32,
    hover: egui::Color32,
    bubble: egui::Color32,
    on_accent: egui::Color32,
    green: egui::Color32,
    amber: egui::Color32,
    red: egui::Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

const DARK: Palette = Palette {
    bg: rgb(0x11, 0x11, 0x11),
    sidebar: rgb(0x16, 0x16, 0x16),
    card: rgb(0x1C, 0x1C, 0x1C),
    border: rgb(0x2B, 0x2B, 0x2B),
    ink: rgb(0xF2, 0xF0, 0xEC),
    muted: rgb(0x9C, 0x98, 0x92),
    accent: rgb(0xE8, 0x6A, 0x2C),
    accent_soft: rgb(0x33, 0x21, 0x16),
    selected: rgb(0x2A, 0x2A, 0x2A),
    hover: rgb(0x22, 0x22, 0x22),
    bubble: rgb(0x2A, 0x2A, 0x2A),
    on_accent: rgb(0xFF, 0xFF, 0xFF),
    green: rgb(0x7F, 0xB8, 0x8A),
    amber: rgb(0xD9, 0xA4, 0x41),
    red: rgb(0xE0, 0x6C, 0x5C),
};

const LIGHT: Palette = Palette {
    bg: rgb(0xFA, 0xF9, 0xF5),
    sidebar: rgb(0xF0, 0xEE, 0xE6),
    card: rgb(0xFF, 0xFF, 0xFF),
    border: rgb(0xE6, 0xE2, 0xD6),
    ink: rgb(0x2B, 0x29, 0x24),
    muted: rgb(0x73, 0x6E, 0x62),
    accent: rgb(0xD9, 0x5D, 0x22),
    accent_soft: rgb(0xF5, 0xE8, 0xE1),
    selected: rgb(0xE9, 0xE5, 0xD8),
    hover: rgb(0xE7, 0xE3, 0xD7),
    bubble: rgb(0xF0, 0xEE, 0xE6),
    on_accent: rgb(0xFF, 0xFF, 0xFF),
    green: rgb(0x3E, 0x7C, 0x4F),
    amber: rgb(0xA6, 0x6A, 0x14),
    red: rgb(0xB3, 0x40, 0x2E),
};

thread_local! {
    static PALETTE: std::cell::Cell<Palette> = const { std::cell::Cell::new(DARK) };
}

fn pal() -> Palette {
    PALETTE.with(|p| p.get())
}

fn set_palette(dark: bool) {
    PALETTE.with(|p| p.set(if dark { DARK } else { LIGHT }));
}

fn is_dark() -> bool {
    pal().bg == DARK.bg
}

fn serif(text: &str, size: f32) -> egui::RichText {
    egui::RichText::new(text)
        .family(egui::FontFamily::Name("serif".into()))
        .size(size)
        .color(pal().ink)
}

fn body(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(14.5).color(pal().ink)
}

fn muted_text(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(13.5).color(pal().muted)
}

/// A plain section on the clean black background: no card, no
/// box (Dani: "No hacen falta las tarjetas"). Just content and
/// breathing room, separated by a hairline.
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    add(ui);
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(16.0);
}

fn card_title(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(14.5)
            .strong()
            .color(pal().ink),
    );
    ui.add_space(4.0);
}

fn page_title(ui: &mut egui::Ui, text: &str) {
    ui.label(serif(text, 25.0));
    ui.add_space(4.0);
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .size(14.5)
                .strong()
                .color(pal().on_accent),
        )
        .fill(pal().accent)
        .corner_radius(10.0)
        .min_size(egui::vec2(0.0, 38.0)),
    )
}

fn big_primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add_sized(
        [ui.available_width(), 46.0],
        egui::Button::new(
            egui::RichText::new(label)
                .size(15.5)
                .strong()
                .color(pal().on_accent),
        )
        .fill(pal().accent)
        .corner_radius(12.0),
    )
}

fn secondary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(13.5).color(pal().ink))
            .fill(pal().card)
            .stroke(egui::Stroke::new(1.0, pal().border))
            .corner_radius(9.0)
            .min_size(egui::vec2(0.0, 30.0)),
    )
}

fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(13.5).color(pal().muted))
            .fill(egui::Color32::TRANSPARENT)
            .corner_radius(8.0)
            .min_size(egui::vec2(0.0, 30.0)),
    )
}

/// One clean sidebar navigation row, like Claude: all navigation
/// lives in the sidebar (Dani's ask), no top tabs.
fn side_row(ui: &mut egui::Ui, glyph: &str, label: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 7.0, pal().selected);
    } else if response.hovered() {
        painter.rect_filled(rect, 7.0, pal().hover);
    }
    let color = if selected { pal().ink } else { pal().muted };
    painter.text(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(16.0),
        color,
    );
    painter.text(
        egui::pos2(rect.left() + 34.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.5),
        color,
    );
    response.clicked()
}

/// One chat row: title + a quiet "…" menu button, both inside the
/// sidebar. Reserves room for the ScrollArea scrollbar (14 px) so
/// nothing overflows the right edge (Dani's v0.6.2 screenshot).
/// Returns (row clicked, menu clicked, right edge of the button).
fn recent_row(ui: &mut egui::Ui, label: &str, selected: bool, pinned: bool) -> (bool, bool, f32) {
    let mut clicked = false;
    let mut menu_clicked = false;
    let mut right_edge = ui.max_rect().right();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let width = (ui.available_width() - 14.0 - 28.0).max(40.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, 7.0, pal().selected);
        } else if response.hovered() {
            painter.rect_filled(rect, 7.0, pal().hover);
        }
        let mut text_x = rect.left() + 10.0;
        if pinned {
            painter.text(
                egui::pos2(text_x + 5.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                ph::PUSH_PIN,
                egui::FontId::proportional(11.0),
                pal().accent,
            );
            text_x += 16.0;
        }
        let label = fit_label(ui, label, rect.right() - text_x - 6.0);
        painter.text(
            egui::pos2(text_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &label,
            egui::FontId::proportional(13.0),
            if selected { pal().ink } else { pal().muted },
        );
        clicked = response.clicked();
        let menu = ui.add_sized(
            [26.0, 28.0],
            egui::Button::new(
                egui::RichText::new(ph::DOTS_THREE)
                    .size(15.0)
                    .color(pal().muted),
            )
            .fill(egui::Color32::TRANSPARENT)
            .corner_radius(7.0),
        );
        menu_clicked = menu.clicked();
        right_edge = menu.rect.right();
    });
    (clicked, menu_clicked, right_edge)
}

fn truncate_label(text: &str, max: usize) -> String {
    let clean = text.trim().replace('\n', " ");
    if clean.chars().count() <= max {
        clean
    } else {
        format!(
            "{}…",
            clean.chars().take(max).collect::<String>().trim_end()
        )
    }
}

/// Truncate by measured pixels so a sidebar title never runs under
/// the trash button or past the edge (Dani's "Prueba ·1" was cut).
fn fit_label(ui: &egui::Ui, text: &str, max_width: f32) -> String {
    let font = egui::FontId::proportional(13.0);
    let measure = |t: &str| {
        ui.painter()
            .layout_no_wrap(t.to_string(), font.clone(), pal().ink)
            .size()
            .x
    };
    if measure(text) <= max_width {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let candidate = format!("{out}{ch}…");
        if measure(&candidate) > max_width {
            break;
        }
        out.push(ch);
    }
    format!("{}…", out.trim_end())
}

/// Phosphor icon glyph as rich text (egui-phosphor registers the font
/// as a Proportional fallback in install_fonts).
fn icon(glyph: &str, size: f32, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(glyph).size(size).color(color)
}

fn icon_label(ui: &mut egui::Ui, glyph: &str, size: f32, color: egui::Color32) {
    ui.label(icon(glyph, size, color));
}

/// Brand mark in the style Dani asked for: a smooth Meta-like
/// loop (lemniscate ribbon) drawn with the egui painter in a blue
/// gradient. It evokes Meta's loop without copying the official
/// asset.
fn draw_mark(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    let steps = 72;
    let width = radius * 0.40;
    let point = |t: f32| {
        // Gerono lemniscate: x = cos t, y = sin t * cos t.
        egui::pos2(
            center.x + t.cos() * radius * 1.05,
            center.y + t.sin() * t.cos() * radius * 1.15,
        )
    };
    let color = |t: f32| {
        // Blue gradient around the loop, Meta-like.
        let k = (t / std::f32::consts::TAU).fract();
        let (a, b) = if k < 0.5 {
            ((0u8, 130u8, 251u8), (0u8, 198u8, 255u8))
        } else {
            ((0u8, 198u8, 255u8), (0u8, 130u8, 251u8))
        };
        let f = if k < 0.5 { k * 2.0 } else { (k - 0.5) * 2.0 };
        let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f) as u8;
        egui::Color32::from_rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
    };
    for i in 0..steps {
        let t0 = i as f32 / steps as f32 * std::f32::consts::TAU;
        let t1 = (i + 1) as f32 / steps as f32 * std::f32::consts::TAU;
        painter.line_segment([point(t0), point(t1)], egui::Stroke::new(width, color(t0)));
        painter.circle_filled(point(t0), width / 2.0, color(t0));
    }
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

#[derive(Clone, PartialEq)]
enum ServerState {
    Stopped,
    Waiting,
    /// Supervisor asked to start; Running only after bind succeeds.
    Starting,
    Running,
    Failed(String),
}

/// Commands for the server supervisor thread, which owns the one
/// HTTP server for the whole session. Before v0.6.5 every
/// start_server() spawned a fresh thread and stop_server() did not
/// wait, so opening the app (autostart + auto-connect) or
/// regenerating the token started a second server that died on
/// AddrInUse while the UI still said Conectado.
enum ServerCommand {
    /// (Re)start with this config; the supervisor stops the old
    /// server and waits for it to release the port before binding.
    Start(Box<Config>, PathBuf),
    Stop,
    Shutdown,
}

enum ServerEvent {
    Running,
    Stopped,
    Failed(String),
}

struct ServerHandle {
    commands: mpsc::Sender<ServerCommand>,
    events: mpsc::Receiver<ServerEvent>,
    join: Option<std::thread::JoinHandle<()>>,
    /// Fingerprint of the config the server is running (or starting)
    /// with, so a start with identical config is a no-op instead of
    /// a restart that drops the connection.
    fingerprint: Option<String>,
}

/// Only the fields the HTTP server actually reads. Changing the
/// theme or email settings must not restart the bridge; changing
/// token, folders or permissions must.
fn server_fingerprint(config: &Config) -> String {
    serde_json::json!({
        "bind": config.bind,
        "token": config.token,
        "allowed_roots": config.allowed_roots,
        "max_read_bytes": config.max_read_bytes,
        "paused": config.paused,
        "audit_log": config.audit_log,
        "permission_mode": config.permission_mode,
        "always_allow": config.always_allow,
        "project_permission_modes": config.project_permission_modes,
    })
    .to_string()
}

/// The supervisor: one thread, one tokio runtime, at most one
/// server. A restart signals graceful shutdown, waits for the old
/// server to finish (aborting it after a short grace, because a
/// long-polling /v1/inbox/wait would otherwise hold the port for
/// up to 25 s), then binds the new one, retrying briefly while the
/// port is released. Running is reported only after bind succeeds.
fn spawn_server_supervisor() -> ServerHandle {
    let (commands, command_rx) = mpsc::channel::<ServerCommand>();
    let (event_tx, events) = mpsc::channel::<ServerEvent>();
    let join = std::thread::spawn(move || {
        let rt = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                let _ = event_tx.send(ServerEvent::Failed(e.to_string()));
                return;
            }
        };
        rt.block_on(async move {
            let mut current: Option<(
                tokio::sync::oneshot::Sender<()>,
                tokio::task::JoinHandle<anyhow::Result<()>>,
            )> = None;
            while let Ok(command) = command_rx.recv() {
                match command {
                    ServerCommand::Start(config, path) => {
                        stop_current(&mut current).await;
                        match bind_with_retry(*config, &path).await {
                            Ok(bound) => {
                                let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
                                let task = tokio::spawn(bound.run(async move {
                                    let _ = stop_rx.await;
                                }));
                                current = Some((stop_tx, task));
                                let _ = event_tx.send(ServerEvent::Running);
                            }
                            Err(e) => {
                                let _ = event_tx.send(ServerEvent::Failed(format!("{e:#}")));
                            }
                        }
                    }
                    ServerCommand::Stop => {
                        stop_current(&mut current).await;
                        let _ = event_tx.send(ServerEvent::Stopped);
                    }
                    ServerCommand::Shutdown => {
                        stop_current(&mut current).await;
                        return;
                    }
                }
            }
            stop_current(&mut current).await;
        });
    });
    ServerHandle {
        commands,
        events,
        join: Some(join),
        fingerprint: None,
    }
}

async fn stop_current(
    current: &mut Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<anyhow::Result<()>>,
    )>,
) {
    if let Some((stop, mut task)) = current.take() {
        let _ = stop.send(());
        // Graceful first; abort if a long-poll or slow request is
        // holding the port, so the next bind is never blocked.
        if tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
}

async fn bind_with_retry(config: Config, path: &Path) -> anyhow::Result<musecodex::BoundServer> {
    let mut last_error = None;
    for attempt in 0..50 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        match musecodex::bind_server(config.clone(), path).await {
            Ok(bound) => return Ok(bound),
            Err(e) if musecodex::is_addr_in_use(&e) => last_error = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last_error.expect("retry loop ran"))
}

/// Shared with the watchdog thread: what should be alive right now.
struct WatchdogShared {
    /// A Tailscale connection is supposed to be up.
    desired: AtomicBool,
    local_port: AtomicU16,
    https_port: AtomicU16,
}

enum WatchdogEvent {
    /// /health stopped answering while connected.
    ServerDead,
    /// Our tailscale serve handler disappeared.
    ServeDead,
}

/// Watchdog in its own thread (v0.6.5): while connected, probe the
/// local /health every few seconds and the serve handler less
/// often, and tell the GUI to repair whichever died, instead of
/// sitting on a stale Conectado until Dani notices.
fn spawn_watchdog(shared: Arc<WatchdogShared>) -> mpsc::Receiver<WatchdogEvent> {
    let (tx, rx) = mpsc::channel::<WatchdogEvent>();
    std::thread::spawn(move || {
        let mut tick: u64 = 0;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            tick += 1;
            if !shared.desired.load(Ordering::SeqCst) {
                continue;
            }
            let local_port = shared.local_port.load(Ordering::SeqCst);
            if local_port != 0 && !crate::tailscale::bridge_answers_once(local_port) {
                // One retry: a restart in flight is not a death.
                std::thread::sleep(Duration::from_secs(2));
                if shared.desired.load(Ordering::SeqCst)
                    && !crate::tailscale::bridge_answers_once(local_port)
                    && tx.send(WatchdogEvent::ServerDead).is_err()
                {
                    return;
                }
                continue;
            }
            // Serve check every ~15 s; the CLI call is heavier.
            if tick % 3 == 0 {
                let https_port = shared.https_port.load(Ordering::SeqCst);
                if https_port != 0
                    && crate::tailscale::serve_is_ours(https_port, local_port) == Some(false)
                    && tx.send(WatchdogEvent::ServeDead).is_err()
                {
                    return;
                }
            }
        }
    });
    rx
}

pub struct App {
    config: Config,
    config_path: PathBuf,
    first_run: bool,
    page: Page,
    server: Option<ServerHandle>,
    state: ServerState,
    watchdog: Arc<WatchdogShared>,
    watchdog_events: mpsc::Receiver<WatchdogEvent>,
    paused: bool,
    message: Option<(String, bool)>, // (text, is_error)
    folder_input: String,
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
    ts_events: mpsc::Receiver<TsEvent>,
    ts_tx: mpsc::Sender<TsEvent>,
    /// Generation counter cancelling the auto-connect retry thread
    /// when the user disconnects or connects by hand.
    auto_gen: Arc<AtomicU64>,
    minimize_pending: bool,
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
    composer_focused: bool,
    last_chats_read: Instant,
    confirm_delete_chat: Option<String>,
    /// Chat whose "…" menu is open in the sidebar.
    chat_menu: Option<String>,
    /// Inline rename in progress: (chat_id, draft title).
    renaming_chat: Option<(String, String)>,
    /// Force the history to the last message on next frame (after
    /// sending, and when a reply arrives).
    scroll_chat_bottom: bool,
    last_seen_chat: Option<(String, usize)>,
    chat_search: String,
    applied_theme: String,
    // New project / file actions
    new_project_parent: Option<PathBuf>,
    new_project_name: String,
    file_action: Option<FileAction>,
    file_action_name: String,
    selected_path: Option<PathBuf>,
    confirm_delete_path: Option<PathBuf>,
    // Email wake-up result from the background sender thread
    email_rx: Option<mpsc::Receiver<std::result::Result<(), String>>>,
    email_is_test: bool,
    // Updates
    update_rx: Option<mpsc::Receiver<crate::update::UpdateEvent>>,
    update_available: Option<String>,
    update_busy: bool,
}

/// True while the chat's last order is pending or in progress and
/// no Muse reply has landed after it: sending stays locked so two
/// orders never run at once in the same chat.
fn chat_waiting(chat: &Chat) -> bool {
    match chat.messages.last() {
        Some(last) => {
            last.role == ChatRole::User
                && matches!(last.status, OrderStatus::Pending | OrderStatus::InProgress)
        }
        None => false,
    }
}

/// The order the composer is waiting on, if any: (chat_id, message_id).
fn waiting_order(chat: &Chat) -> Option<(String, String)> {
    if chat_waiting(chat) {
        chat.messages
            .last()
            .map(|m| (chat.id.clone(), m.id.clone()))
    } else {
        None
    }
}

impl App {
    fn new(config: Config, config_path: PathBuf, first_run: bool, minimized: bool) -> Self {
        let paused = config.paused || load_shared_state(&state_path_for(&config_path)).paused;
        let (ts_tx, ts_events) = mpsc::channel::<TsEvent>();
        let watchdog = Arc::new(WatchdogShared {
            desired: AtomicBool::new(false),
            local_port: AtomicU16::new(0),
            https_port: AtomicU16::new(0),
        });
        let watchdog_events = spawn_watchdog(Arc::clone(&watchdog));
        let mut app = Self {
            config,
            config_path,
            first_run,
            page: Page::Chat,
            server: None,
            state: ServerState::Stopped,
            watchdog,
            watchdog_events,
            paused,
            message: None,
            folder_input: String::new(),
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
            ts_events,
            ts_tx,
            auto_gen: Arc::new(AtomicU64::new(0)),
            minimize_pending: minimized,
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
            composer_focused: false,
            last_chats_read: Instant::now() - Duration::from_secs(10),
            confirm_delete_chat: None,
            chat_menu: None,
            renaming_chat: None,
            scroll_chat_bottom: false,
            last_seen_chat: None,
            chat_search: String::new(),
            applied_theme: String::new(),
            new_project_parent: None,
            new_project_name: String::new(),
            file_action: None,
            file_action_name: String::new(),
            selected_path: None,
            confirm_delete_path: None,
            email_rx: None,
            email_is_test: false,
            update_rx: Some(crate::update::check_in_background()),
            update_available: None,
            update_busy: false,
        };
        app.maybe_autostart();
        // Keep the Windows startup entry pointing at this exe (it can
        // move across Velopack updates).
        if app.config.start_with_windows {
            let minimized = app.config.start_minimized;
            std::thread::spawn(move || {
                let _ = crate::autostart::apply(true, minimized);
            });
        }
        // v0.6: no Connect button after the first time. If Tailscale
        // and folders are ready, connect in the background; the
        // retry thread also covers Tailscale starting after us.
        if app.config.should_auto_connect() {
            app.start_auto_connect();
        } else {
            app.check_tailscale();
        }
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
        self.start_server_inner(false);
    }

    /// Start (or restart) through the supervisor. With the same
    /// server config as the running one this is a no-op: opening
    /// the app used to start the server twice (autostart, then
    /// auto-connect) and the second start killed the connection.
    fn start_server_inner(&mut self, force: bool) {
        let fingerprint = server_fingerprint(&self.config);
        if self.server.is_none() {
            self.server = Some(spawn_server_supervisor());
        }
        let handle = self.server.as_mut().expect("supervisor just spawned");
        if !force
            && handle.fingerprint.as_deref() == Some(fingerprint.as_str())
            && matches!(self.state, ServerState::Running | ServerState::Starting)
        {
            return;
        }
        handle.fingerprint = Some(fingerprint);
        let _ = handle.commands.send(ServerCommand::Start(
            Box::new(self.config.clone()),
            self.config_path.clone(),
        ));
        // Not Running yet: only the supervisor's bind earns that.
        self.state = ServerState::Starting;
    }

    fn stop_server(&mut self) {
        if let Some(handle) = &mut self.server {
            handle.fingerprint = None;
            let _ = handle.commands.send(ServerCommand::Stop);
        }
        if matches!(self.state, ServerState::Running | ServerState::Starting) {
            self.state = ServerState::Stopped;
        }
    }

    /// Exit path: stop the server and join the supervisor so the
    /// port is really released before the process goes away.
    fn shutdown_server(&mut self) {
        if let Some(mut handle) = self.server.take() {
            let _ = handle.commands.send(ServerCommand::Shutdown);
            if let Some(join) = handle.join.take() {
                let _ = join.join();
            }
        }
        self.state = ServerState::Stopped;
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
        let mut events = Vec::new();
        if let Some(handle) = &self.server {
            while let Ok(ev) = handle.events.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                ServerEvent::Running => self.state = ServerState::Running,
                ServerEvent::Stopped => {
                    if matches!(self.state, ServerState::Starting) {
                        // A stop landed after a start was queued;
                        // the supervisor processes in order, so a
                        // later Running will correct this.
                        self.state = ServerState::Stopped;
                    } else if matches!(self.state, ServerState::Running) {
                        self.state = ServerState::Stopped;
                    }
                }
                ServerEvent::Failed(e) => {
                    if let Some(handle) = &mut self.server {
                        handle.fingerprint = None;
                    }
                    self.state = ServerState::Failed(e);
                }
            }
        }
    }

    /// Watchdog repairs: restart a dead bridge, re-enable a serve
    /// handler that vanished. Only while the user wants to be
    /// connected; a manual disconnect clears `desired` first.
    fn poll_watchdog(&mut self) {
        let mut events = Vec::new();
        while let Ok(ev) = self.watchdog_events.try_recv() {
            events.push(ev);
        }
        for ev in events {
            if !matches!(self.tunnel_state, TunnelState::Active(_)) || self.config.user_disconnected
            {
                continue;
            }
            match ev {
                WatchdogEvent::ServerDead => {
                    if matches!(self.state, ServerState::Running | ServerState::Failed(_))
                        && self.has_folders()
                    {
                        self.start_server_inner(true);
                    }
                }
                WatchdogEvent::ServeDead => {
                    if self.active_kind == Some(ConnectKind::Tailscale) {
                        self.tunnel_state = TunnelState::Connecting(ConnectKind::Tailscale);
                        let port = self.local_port();
                        let tx = self.ts_tx.clone();
                        std::thread::spawn(move || {
                            let _ =
                                tx.send(TsEvent::ServeDone(crate::tailscale::enable_serve(port)));
                        });
                    }
                }
            }
        }
    }

    fn set_watchdog_desired(&self, desired: bool) {
        self.watchdog.desired.store(desired, Ordering::SeqCst);
        if desired {
            self.watchdog
                .local_port
                .store(self.local_port(), Ordering::SeqCst);
            self.watchdog
                .https_port
                .store(self.serve_https_port.unwrap_or(0), Ordering::SeqCst);
        }
    }

    fn save(&mut self) -> bool {
        match self.config.save(&self.config_path) {
            Ok(()) => true,
            Err(e) => {
                self.message = Some((format!("No se pudo guardar la configuración: {e:#}"), true));
                false
            }
        }
    }

    fn add_folder(&mut self, input: &str) {
        match self.config.add_root(input) {
            Ok(root) => {
                if self.save() {
                    self.message = Some((format!("Carpeta añadida: {}", root.display()), false));
                    self.folder_input.clear();
                    self.restart_server();
                }
            }
            Err(e) => self.message = Some((format!("{e:#}"), true)),
        }
    }

    fn pick_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("Elige una carpeta que tu Muse pueda leer")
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
                    format!("La copia falló: el portapapeles no guardó {what}. Cópialo a mano."),
                    true,
                ));
                false
            }
            Err(e) => {
                self.message = Some((format!("No se pudo copiar {what}: {e}"), true));
                false
            }
        }
    }

    fn copy_token(&mut self) {
        let token = self.config.token.clone();
        if self.copy_to_clipboard(&token, "el token") {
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
            self.message = Some((
                format!("No se pudo guardar el estado de pausa: {e:#}"),
                true,
            ));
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
            self.config.bind = local_bind;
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
        let tx = self.ts_tx.clone();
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
                "Elige primero una carpeta; el puente tiene que estar en marcha.".into(),
                true,
            ));
            return;
        }
        // Pressing Connect by hand clears any remembered disconnect
        // and supersedes the auto-connect retry thread.
        self.auto_gen.fetch_add(1, Ordering::SeqCst);
        if self.config.user_disconnected {
            self.config.user_disconnected = false;
            let _ = self.save();
        }
        let Some(port) = self.ensure_local_bind() else {
            return;
        };
        self.tunnel_state = TunnelState::Connecting(ConnectKind::Tailscale);
        let tx = self.ts_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(TsEvent::ServeDone(crate::tailscale::enable_serve(port)));
        });
    }

    /// Auto-connect on open (v0.6): server + `tailscale serve` in the
    /// background, retrying for up to two minutes while Tailscale
    /// itself is still starting. Runs in its own thread, so it works
    /// even when the window opens minimized and egui paints no
    /// frames; the GUI state catches up on the next frame. Cancelled
    /// by Disconnect/Cancel or a manual Connect (generation counter).
    fn start_auto_connect(&mut self) {
        if matches!(self.tunnel_state, TunnelState::Connecting(_))
            || matches!(self.tunnel_state, TunnelState::Active(_))
            || !self.config.should_auto_connect()
        {
            return;
        }
        let Some(port) = self.ensure_local_bind() else {
            return;
        };
        self.tunnel_state = TunnelState::Connecting(ConnectKind::Tailscale);
        let gen = self.auto_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let auto_gen = Arc::clone(&self.auto_gen);
        let tx = self.ts_tx.clone();
        std::thread::spawn(move || {
            let mut last_status = None;
            for _ in 0..24 {
                if auto_gen.load(Ordering::SeqCst) != gen {
                    return;
                }
                let status = crate::tailscale::detect();
                if matches!(status, crate::tailscale::TsStatus::Running { .. }) {
                    let _ = tx.send(TsEvent::Detected(status));
                    let _ = tx.send(TsEvent::ServeDone(crate::tailscale::enable_serve(port)));
                    return;
                }
                last_status = Some(status.clone());
                let _ = tx.send(TsEvent::Detected(status));
                std::thread::sleep(Duration::from_secs(5));
            }
            if auto_gen.load(Ordering::SeqCst) == gen {
                let _ = tx.send(TsEvent::ServeDone(Err(format!(
                    "Muse Codex no pudo conectar automáticamente porque Tailscale aún no está conectado ({}). Conecta Tailscale y pulsa Conectar aquí; después, abrir la app conectará solo.",
                    match last_status {
                        Some(crate::tailscale::TsStatus::NotInstalled) => "no instalado",
                        Some(crate::tailscale::TsStatus::NeedsLogin(_)) => "falta iniciar sesión",
                        Some(crate::tailscale::TsStatus::Stopped) => "parado",
                        Some(crate::tailscale::TsStatus::NoMagicDns) => "MagicDNS desactivado",
                        _ => "no responde",
                    }
                ))));
            }
        });
    }

    fn poll_tailscale(&mut self) {
        let mut events = Vec::new();
        while let Ok(ev) = self.ts_events.try_recv() {
            events.push(ev);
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
                    // First successful connection done: from now on
                    // opening the app connects by itself (v0.6).
                    if !self.config.connected_once() || self.config.user_disconnected {
                        self.config.has_connected_once = Some(true);
                        self.config.user_disconnected = false;
                        let _ = self.save();
                    }
                    self.serve_https_port = Some(on.https_port);
                    self.active_kind = Some(ConnectKind::Tailscale);
                    self.set_watchdog_desired(true);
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
        self.set_watchdog_desired(false);
        // Disconnect/Cancel by hand: remember it, so auto-connect
        // stays off until the user presses Connect again.
        self.auto_gen.fetch_add(1, Ordering::SeqCst);
        if !self.config.user_disconnected {
            self.config.user_disconnected = true;
            let _ = self.save();
        }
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
        self.set_watchdog_desired(false);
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
        self.auto_gen.fetch_add(1, Ordering::SeqCst);
        if self.config.user_disconnected {
            self.config.user_disconnected = false;
            let _ = self.save();
        }
        if !self.has_folders() {
            self.message = Some((
                "Elige primero una carpeta; el túnel necesita el puente en marcha.".into(),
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
                "No se encontró el cliente OpenSSH de Windows (ssh.exe). Instálalo en Configuración > Aplicaciones > Características opcionales > Cliente OpenSSH y reinténtalo."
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
                    "No se pudo arrancar el cliente OpenSSH de Windows ({}): {e}",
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
                    if !self.config.connected_once() {
                        self.config.has_connected_once = Some(true);
                        let _ = self.save();
                    }
                    self.active_kind = Some(ConnectKind::PublicTunnel);
                    self.tunnel_state = TunnelState::Active(url);
                    self.set_watchdog_desired(true);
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
                                format!("El túnel se paró ({status}): {line}\n{hint}")
                            }
                            None => format!("El túnel se paró ({status}): {line}"),
                        },
                        None => format!(
                            "El túnel se paró ({status}). Vuelve a activarlo para obtener una dirección nueva."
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
                            "El túnel público no dio una dirección en 45 segundos. Revisa tu conexión o usa Tailscale: es la vía recomendada y privada."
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
        if let Some(id) = &self.active_chat {
            let count = self
                .chats
                .iter()
                .find(|c| &c.id == id)
                .map(|c| c.messages.len())
                .unwrap_or(0);
            let seen = (id.clone(), count);
            if self.last_seen_chat.as_ref() != Some(&seen) {
                if self
                    .last_seen_chat
                    .as_ref()
                    .is_some_and(|(old_id, old_count)| old_id == id && count > *old_count)
                {
                    // A reply (or our own order) landed: jump to it.
                    self.scroll_chat_bottom = true;
                }
                self.last_seen_chat = Some(seen);
            }
        }
    }

    fn new_chat(&mut self) {
        match create_chat(&self.config_path, None) {
            Ok(chat) => {
                self.active_chat = Some(chat.id);
                self.page = Page::Chat;
                self.last_chats_read = Instant::now() - Duration::from_secs(10);
                self.refresh_chats();
            }
            Err(e) => {
                self.message = Some((format!("No se pudo crear el chat: {e:#}"), true));
            }
        }
    }

    fn send_chat_message(&mut self) {
        let text = self.chat_input.trim().to_string();
        if text.is_empty() {
            return;
        }
        // One order at a time per chat: while the last one is
        // pending or in progress, sending is locked.
        if let Some(chat) = self
            .active_chat
            .as_ref()
            .and_then(|id| self.chats.iter().find(|c| &c.id == id))
        {
            if chat_waiting(chat) {
                return;
            }
        }
        let chat_id = match &self.active_chat {
            Some(id) => id.clone(),
            None => match create_chat(&self.config_path, None) {
                Ok(chat) => {
                    self.active_chat = Some(chat.id.clone());
                    chat.id
                }
                Err(e) => {
                    self.message = Some((format!("No se pudo crear el chat: {e:#}"), true));
                    return;
                }
            },
        };
        match add_user_message(&self.config_path, &chat_id, &text) {
            Ok(_) => {
                self.chat_input.clear();
                self.scroll_chat_bottom = true;
                // Wake the Muse by email so it checks the inbox
                // now instead of at its next scheduled look.
                if self.config.email_notify.is_ready() {
                    let title = self
                        .chats
                        .iter()
                        .find(|c| c.id == chat_id)
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| truncate_label(&text, 40));
                    self.email_is_test = false;
                    self.email_rx = Some(crate::notify::spawn_wake_email(
                        self.config.email_notify.clone(),
                        title,
                        false,
                    ));
                }
                self.last_chats_read = Instant::now() - Duration::from_secs(10);
                self.refresh_chats();
            }
            Err(e) => self.message = Some((format!("No se pudo enviar: {e:#}"), true)),
        }
    }

    fn cancel_waiting_order(&mut self, chat_id: &str, message_id: &str) {
        match cancel_order(&self.config_path, chat_id, message_id) {
            Ok(()) => {
                self.message = Some(("Orden cancelada.".into(), false));
                self.last_chats_read = Instant::now() - Duration::from_secs(10);
                self.refresh_chats();
            }
            Err(e) => {
                self.message = Some((format!("No se pudo cancelar: {e:#}"), true));
            }
        }
    }

    fn poll_email(&mut self) {
        let mut result = None;
        if let Some(rx) = &self.email_rx {
            if let Ok(res) = rx.try_recv() {
                result = Some(res);
            }
        }
        if let Some(res) = result {
            self.email_rx = None;
            match res {
                Ok(()) if self.email_is_test => {
                    self.message = Some((
                        "Correo de prueba enviado. Si tu Muse lo recibe, el aviso funciona.".into(),
                        false,
                    ));
                }
                Ok(()) => {}
                Err(e) => {
                    self.message = Some((e, true));
                }
            }
            self.email_is_test = false;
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
                self.message = Some((format!("No se puede abrir {}: {e}", path.display()), true));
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
                self.message = Some((format!("Guardado {}", path.display()), false));
            }
            Err(e) => self.message = Some((format!("No se pudo guardar: {e}"), true)),
        }
    }

    fn apply_file_action(&mut self, action: FileAction) {
        let name = self.file_action_name.trim().to_string();
        if name.is_empty()
            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            || name == "."
            || name == ".."
        {
            self.message = Some(("Usa un nombre simple de archivo o carpeta.".into(), true));
            return;
        }
        let roots = self.config.canonical_roots();
        let inside = |path: &Path| roots.iter().any(|r| path.starts_with(r));
        let result: std::result::Result<PathBuf, String> = (|| {
            match &action {
                FileAction::NewFile(dir) => {
                    let target = dir.join(&name);
                    if !inside(dir) {
                        return Err("Fuera de los proyectos autorizados.".into());
                    }
                    if target.exists() {
                        return Err("Ese archivo ya existe.".into());
                    }
                    std::fs::write(&target, "").map_err(|e| e.to_string())?;
                    Ok(target)
                }
                FileAction::NewFolder(dir) => {
                    let target = dir.join(&name);
                    if !inside(dir) {
                        return Err("Fuera de los proyectos autorizados.".into());
                    }
                    if target.exists() {
                        return Err("Esa carpeta ya existe.".into());
                    }
                    std::fs::create_dir(&target).map_err(|e| e.to_string())?;
                    Ok(target)
                }
                FileAction::Rename(path) => {
                    let parent = path.parent().ok_or("Sin carpeta padre.")?;
                    let target = parent.join(&name);
                    if !inside(parent) {
                        return Err("Fuera de los proyectos autorizados.".into());
                    }
                    if target.exists() {
                        return Err("Ese nombre ya existe aquí.".into());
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
                self.message = Some((format!("Hecho: {}", target.display()), false));
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    fn delete_to_trash(&mut self, target: PathBuf) {
        let roots = self.config.canonical_roots();
        if !roots.iter().any(|r| target.starts_with(r)) {
            self.message = Some(("Fuera de los proyectos autorizados.".into(), true));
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
                self.message = Some((format!("Movido a la papelera: {}", target.display()), false));
            }
            Err(e) => self.message = Some((format!("No se pudo eliminar: {e}"), true)),
        }
    }

    fn message_line(&self, ui: &mut egui::Ui) {
        if let Some((text, is_error)) = &self.message {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(text).size(14.0).color(if *is_error {
                pal().red
            } else {
                pal().green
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
            ui.label(serif("Tu Muse, en casa en este PC", 30.0));
            ui.add_space(8.0);
            ui.label(muted_text(
                "Dos pasos y tu Muse podrá ver las carpetas que elijas, por tu red privada Tailscale. Escribir siempre pide permiso, salvo que lo permitas.",
            ));
            ui.add_space(28.0);
        });
        ui.set_max_width(560.0);

        // Step 1: folder
        card(ui, |ui| {
            ui.horizontal(|ui| {
                step_badge(ui, "1");
                ui.label(
                    egui::RichText::new("Elige una carpeta que tu Muse pueda leer")
                        .size(16.0)
                        .strong()
                        .color(pal().ink),
                );
            });
            ui.add_space(12.0);
            let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
            if roots.is_empty() {
                if big_primary_button(ui, "Elegir carpeta").clicked() {
                    self.pick_folder();
                }
            } else {
                for root in &roots {
                    ui.horizontal(|ui| {
                        icon_label(ui, ph::CHECK_CIRCLE, 18.0, pal().green);
                        ui.label(body(&root.display().to_string()));
                    });
                    ui.add_space(4.0);
                }
                ui.add_space(6.0);
                if secondary_button(ui, "Añadir otra carpeta").clicked() {
                    self.pick_folder();
                }
            }
        });

        // Step 2: connect
        card(ui, |ui| {
            ui.horizontal(|ui| {
                step_badge(ui, "2");
                ui.label(
                    egui::RichText::new("Conecta tu Muse")
                        .size(16.0)
                        .strong()
                        .color(pal().ink),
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
                ui.label(muted_text("Comprobando Tailscale…"));
            });
            return;
        }
        match self.ts_status.clone() {
            None => {}
            Some(TsStatus::Running { dns_name }) => {
                ui.horizontal(|ui| {
                    status_dot(ui, pal().green);
                    ui.label(body(&format!("Tailscale conectado: este PC es {dns_name}")));
                });
            }
            Some(TsStatus::NotInstalled) => {
                ui.label(
                    egui::RichText::new(
                        "Tailscale aún no está instalado en este PC. Es gratis y tarda un minuto: instálalo, inicia sesión y vuelve aquí.",
                    )
                    .size(14.0)
                    .color(pal().amber),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Descargar Tailscale para Windows").clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::tailscale::DOWNLOAD_URL));
                    }
                    if quiet_button(ui, "Comprobar otra vez").clicked() {
                        self.check_tailscale();
                    }
                });
            }
            Some(TsStatus::NeedsLogin(auth)) => {
                ui.label(
                    egui::RichText::new(
                        "Tailscale está instalado pero tienes que iniciar sesión. Hazlo y vuelve aquí.",
                    )
                    .size(14.0)
                    .color(pal().amber),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some(url) = auth {
                        if secondary_button(ui, "Iniciar sesión en Tailscale").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                    }
                    if quiet_button(ui, "Comprobar otra vez").clicked() {
                        self.check_tailscale();
                    }
                });
            }
            Some(TsStatus::Stopped) => {
                ui.label(
                    egui::RichText::new(
                        "Tailscale está instalado pero parado. Ábrelo, conéctalo y vuelve aquí.",
                    )
                    .size(14.0)
                    .color(pal().amber),
                );
                ui.add_space(8.0);
                if quiet_button(ui, "Comprobar otra vez").clicked() {
                    self.check_tailscale();
                }
            }
            Some(TsStatus::NoMagicDns) => {
                ui.label(
                    egui::RichText::new(
                        "MagicDNS está desactivado en tu red, así que este PC aún no tiene nombre https privado. Activa MagicDNS y los certificados HTTPS en la consola de Tailscale y vuelve aquí.",
                    )
                    .size(14.0)
                    .color(pal().amber),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Abrir ajustes DNS de Tailscale").clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::tailscale::ADMIN_DNS_URL));
                    }
                    if quiet_button(ui, "Comprobar otra vez").clicked() {
                        self.check_tailscale();
                    }
                });
            }
            Some(TsStatus::Error(e)) => {
                ui.label(egui::RichText::new(e).size(14.0).color(pal().red));
                ui.add_space(8.0);
                if quiet_button(ui, "Comprobar otra vez").clicked() {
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
                    if secondary_button(ui, "Desconectar").clicked() {
                        self.stop_connection();
                    }
                    let pause_label = if self.paused {
                        "Reanudar acceso"
                    } else {
                        "Pausar acceso"
                    };
                    if secondary_button(ui, pause_label).clicked() {
                        self.toggle_pause();
                    }
                });
                if self.paused {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(
                            "Acceso en pausa; tu Muse no puede leer nada ahora mismo.",
                        )
                        .color(pal().amber),
                    );
                }
            }
            TunnelState::Connecting(kind) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(body(match kind {
                        ConnectKind::Tailscale => {
                            "Conectando por Tailscale… (la primera vez puede tardar hasta un minuto mientras se emite el certificado)"
                        }
                        ConnectKind::PublicTunnel => "Conectando el túnel público…",
                    }));
                });
                ui.add_space(10.0);
                if secondary_button(ui, "Cancelar").clicked() {
                    self.stop_connection();
                }
            }
            TunnelState::Off => {
                self.tailscale_status_block(ui);
                ui.add_space(12.0);
                let enabled = self.has_folders();
                let button = egui::Button::new(
                    egui::RichText::new("Conecta tu Muse")
                        .size(16.5)
                        .color(pal().card),
                )
                .fill(if enabled { pal().accent } else { pal().muted })
                .corner_radius(12.0);
                if ui
                    .add_enabled(enabled, button)
                    .on_disabled_hover_text("Elige primero una carpeta")
                    .clicked()
                {
                    self.start_tailscale();
                }
                ui.add_space(10.0);
                ui.label(muted_text(
                    "Dirección privada en tu red Tailscale, https://este-pc.tu-red.ts.net: solo tus dispositivos y tu Muse pueden llegar. Nada queda expuesto a internet.",
                ));
                if self.config.user_disconnected {
                    ui.add_space(6.0);
                    ui.label(muted_text(
                        "Desconectaste a mano, así que la app no reconectará sola hasta que pulses Conectar.",
                    ));
                } else if self.config.auto_connect && self.config.connected_once() {
                    ui.add_space(6.0);
                    ui.label(muted_text(
                        "Al abrir la app se conecta automáticamente; esto solo lo pulsas la primera vez.",
                    ));
                }
                ui.add_space(8.0);
                if quiet_button(ui, "¿Sin Tailscale? Usa un túnel público temporal").clicked() {
                    self.start_tunnel();
                }
            }
            TunnelState::Failed(e) => {
                ui.label(egui::RichText::new(format!("La conexión falló: {e}")).color(pal().red));
                if let Some(url) = crate::tailscale::extract_https_url(&e) {
                    ui.add_space(8.0);
                    if secondary_button(ui, "Abrir la página de Tailscale del mensaje").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Reintentar con Tailscale").clicked() {
                        self.tunnel_state = TunnelState::Off;
                        self.start_tailscale();
                    }
                    if quiet_button(ui, "Usar el túnel público").clicked() {
                        self.tunnel_state = TunnelState::Off;
                        self.start_tunnel();
                    }
                });
            }
        }
    }

    /// Address + what to do with it, shared by setup and Home.
    fn connected_block(&mut self, ui: &mut egui::Ui, url: &str) {
        // Honest state: the tunnel/serve being up is not enough,
        // the bridge itself must be Running (bind confirmed).
        let alive = matches!(self.state, ServerState::Running);
        ui.horizontal(|ui| {
            status_dot(ui, if alive { pal().green } else { pal().amber });
            ui.label(
                egui::RichText::new(if alive {
                    "Conectado"
                } else {
                    "Reconectando el puente…"
                })
                .size(16.0)
                .strong()
                .color(pal().ink),
            );
            if !alive {
                ui.spinner();
            }
        });
        ui.add_space(12.0);
        egui::Frame::new().show(ui, |ui| {
            ui.label(
                egui::RichText::new(url)
                    .monospace()
                    .size(15.0)
                    .color(pal().accent),
            );
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let just_copied = self
                .url_copied_until
                .map(|until| Instant::now() < until)
                .unwrap_or(false);
            let label = if just_copied {
                "Copiado"
            } else {
                "Copiar dirección"
            };
            if primary_button(ui, label).clicked() && self.copy_to_clipboard(url, "Dirección") {
                self.url_copied_until = Some(Instant::now() + Duration::from_secs(3));
            }
            let token_copied = self
                .copied_until
                .map(|until| Instant::now() < until)
                .unwrap_or(false);
            let token_label = if token_copied {
                "Token copiado"
            } else {
                "Copiar token"
            };
            if secondary_button(ui, token_label).clicked() {
                self.copy_token();
            }
        });
        ui.add_space(12.0);
        ui.label(muted_text(
            match self.active_kind {
                Some(ConnectKind::PublicTunnel) => "Es una dirección pública temporal, protegida por tu token; cambia cada vez y muere al desconectar. Pégasela a tu Muse y mete el token solo en la tarjeta segura, nunca en el chat.",
                _ => "Dirección privada de Tailscale: solo tu red puede llegar. Pégasela a tu Muse y mete el token solo en la tarjeta segura que te muestre, nunca en el chat.",
            },
        ));
    }

    fn status_page(&mut self, ui: &mut egui::Ui) {
        page_title(ui, "Tu Muse, en casa en este PC");
        ui.add_space(6.0);
        ui.label(muted_text(
            "Los proyectos que puede ver, lo que ha hecho y las llaves para pausarlo o desconectarlo.",
        ));
        ui.add_space(12.0);

        // Connection
        card(ui, |ui| {
            card_title(ui, "Conecta tu Muse");
            self.connect_controls(ui);
            if matches!(self.tunnel_state, TunnelState::Off) {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let pause_label = if self.paused {
                        "Reanudar acceso"
                    } else {
                        "Pausar acceso"
                    };
                    if quiet_button(ui, pause_label).clicked() {
                        self.toggle_pause();
                    }
                    if matches!(self.state, ServerState::Running) {
                        if quiet_button(ui, "Parar puente").clicked() {
                            self.stop_server();
                        }
                    } else if quiet_button(ui, "Arrancar puente").clicked() {
                        self.maybe_autostart();
                    }
                });
                if let ServerState::Failed(e) = &self.state {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(e.clone()).color(pal().red));
                }
            }
        });

        // Folders summary
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Proyectos que tu Muse puede ver")
                        .size(16.0)
                        .strong()
                        .color(pal().ink),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if quiet_button(ui, "Gestionar").clicked() {
                        self.page = Page::Folders;
                    }
                });
            });
            ui.add_space(8.0);
            let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
            if roots.is_empty() {
                ui.label(muted_text("Sin carpetas todavía."));
            } else {
                for root in &roots {
                    ui.horizontal(|ui| {
                        icon_label(ui, ph::FOLDER, 18.0, pal().muted);
                        ui.label(body(&root.display().to_string()));
                    });
                    ui.add_space(4.0);
                }
            }
            ui.add_space(8.0);
            if secondary_button(ui, "Añadir carpeta").clicked() {
                self.pick_folder();
            }
        });

        // Recent activity
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Actividad reciente")
                        .size(16.0)
                        .strong()
                        .color(pal().ink),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if quiet_button(ui, "Ver todo").clicked() {
                        self.page = Page::Activity;
                    }
                });
            });
            ui.add_space(8.0);
            if self.activity.is_empty() {
                ui.label(muted_text(
                    "Nada todavía. Lo que haga tu Muse aparecerá aquí.",
                ));
            } else {
                for line in self.activity.iter().take(5) {
                    ui.label(
                        egui::RichText::new(line)
                            .monospace()
                            .size(12.5)
                            .color(pal().muted),
                    );
                    ui.add_space(2.0);
                }
            }
        });
        self.message_line(ui);
    }

    fn activity_page(&mut self, ui: &mut egui::Ui) {
        page_title(ui, "Lo que ha hecho tu Muse");
        ui.add_space(6.0);
        ui.label(muted_text(
            "Cada acceso queda registrado aquí. Nunca se guardan tokens ni contenidos de archivos.",
        ));
        ui.add_space(12.0);
        card(ui, |ui| {
            if self.activity.is_empty() {
                ui.label(muted_text("Sin actividad todavía."));
            } else {
                egui::ScrollArea::vertical()
                    .max_height(520.0)
                    .show(ui, |ui| {
                        for line in &self.activity {
                            ui.label(
                                egui::RichText::new(line)
                                    .monospace()
                                    .size(12.5)
                                    .color(pal().muted),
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
            "full" => "Aprobación total (automática)",
            "rules" => "Preguntar, con reglas permanentes",
            _ => "Preguntar siempre",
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
                ("ask", "Preguntar siempre"),
                ("rules", "Reglas de permiso permanente"),
                ("full", "Aprobación total"),
            ] {
                let selected = current == mode;
                let button =
                    egui::Button::new(egui::RichText::new(label).size(14.0).color(if selected {
                        pal().card
                    } else {
                        pal().ink
                    }))
                    .fill(if selected {
                        if mode == "full" {
                            pal().red
                        } else {
                            pal().accent
                        }
                    } else {
                        pal().card
                    })
                    .stroke(egui::Stroke::new(1.0, pal().border))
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
                            format!("Permisos: {}", Self::permission_mode_label(mode)),
                            false,
                        ));
                        self.restart_server();
                    }
                }
            }
        });
        ui.add_space(8.0);
        ui.label(muted_text(match current.as_str() {
            "full" => "Tu Muse escribe, edita y borra automáticamente, sin preguntar. La lista autorizada, las copias automáticas, la papelera, el registro completo y la pausa siguen aplicando: la aprobación total nunca salta la lista autorizada.",
            "rules" => "Tu Muse pregunta antes de cada cambio, salvo que una regla permanente cubra ese tipo de acción en ese proyecto.",
            _ => "Tu Muse propone cada escritura, edición y borrado; nada cambia hasta que lo apruebes en Aprobaciones.",
        }));
    }

    /// Rounded composer with the send button inside, like Claude.
    fn composer(&mut self, ui: &mut egui::Ui, waiting: Option<(String, String)>) {
        egui::Frame::new()
            .fill(pal().card)
            .stroke(egui::Stroke::new(0.5, pal().border))
            .corner_radius(18.0)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                // Enter sends, Ctrl+Enter inserts a line break
                // (Dani's ask). Consume the key before the TextEdit
                // sees it, or multiline would swallow it as newline.
                let mut send_shortcut = false;
                if waiting.is_some() {
                    self.composer_focused = false;
                } else if self.composer_focused {
                    let ctrl_enter =
                        ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter));
                    if ctrl_enter {
                        self.chat_input.push('\n');
                    } else if ui
                        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
                    {
                        send_shortcut = true;
                    }
                }
                let edit = ui.add_enabled(
                    waiting.is_none(),
                    egui::TextEdit::multiline(&mut self.chat_input)
                        .hint_text(if waiting.is_some() {
                            "Esperando respuesta de tu Muse…"
                        } else {
                            "Dile a tu Muse qué hacer…"
                        })
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .frame(egui::Frame::NONE),
                );
                self.composer_focused = edit.has_focus();
                ui.horizontal(|ui| {
                    if waiting.is_some() {
                        ui.spinner();
                    }
                    ui.label(
                        egui::RichText::new(if waiting.is_some() {
                            "Esperando respuesta de tu Muse…"
                        } else {
                            "Intro para enviar · Ctrl+Intro, salto de línea"
                        })
                        .size(11.5)
                        .color(pal().muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some((chat_id, message_id)) = &waiting {
                            // Dani's ask: while waiting, the send
                            // button itself becomes an orange stop
                            // on the same side; pressing it cancels
                            // the order. No separate cancel button.
                            let (rect, stop) = ui
                                .allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
                            let painter = ui.painter();
                            painter.circle_filled(rect.center(), 16.0, pal().accent);
                            let square =
                                egui::Rect::from_center_size(rect.center(), egui::vec2(11.0, 11.0));
                            painter.rect_filled(square, 2.5, pal().on_accent);
                            if stop
                                .on_hover_text("Cancelar orden")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                let (chat_id, message_id) = (chat_id.clone(), message_id.clone());
                                self.cancel_waiting_order(&chat_id, &message_id);
                            }
                        } else {
                            let send = ui.add(
                                egui::Button::new(
                                    egui::RichText::new(ph::ARROW_UP)
                                        .size(16.0)
                                        .color(pal().on_accent),
                                )
                                .fill(pal().accent)
                                .corner_radius(16.0)
                                .min_size(egui::vec2(32.0, 32.0)),
                            );
                            if send.clicked() || send_shortcut {
                                self.send_chat_message();
                            }
                        }
                    });
                });
            });
    }

    fn chat_page(&mut self, ui: &mut egui::Ui) {
        let active = self
            .active_chat
            .as_ref()
            .and_then(|id| self.chats.iter().find(|c| &c.id == id).cloned());
        let is_empty = active
            .as_ref()
            .map(|c| c.messages.is_empty())
            .unwrap_or(true);
        let waiting = active.as_ref().and_then(waiting_order);
        // Exact column rect: wrapping in ui.horizontal shrank the
        // height to the content, leaving the composer floating in
        // the upper third with a huge gap below (Dani's screenshot).
        let full = ui.available_rect_before_wrap();
        let width = full.width().min(760.0);
        let column = egui::Rect::from_min_size(
            egui::pos2(full.center().x - width / 2.0, full.top()),
            egui::vec2(width, full.height()),
        );
        ui.allocate_rect(full, egui::Sense::hover());
        let mut col = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(column)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        let ui = &mut col;
        if is_empty {
            // New chat, like Claude: greeting and composer in the
            // middle of the screen. After the first message the
            // composer drops to the bottom and stays there.
            ui.add_space((full.height() * 0.5 - 170.0).max(24.0));
            ui.vertical_centered(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                draw_mark(ui.painter(), rect.center(), 15.0);
                ui.add_space(10.0);
                ui.label(serif("Hola, Dani", 32.0));
                ui.add_space(6.0);
                ui.label(muted_text(
                    "Pídeme lo que sea: crear un proyecto, un archivo, corregir código…",
                ));
            });
            ui.add_space(24.0);
            self.composer(ui, None);
        } else {
            let chat = active.expect("non-empty chat");
            let composer_height = 118.0;
            let message_reserve = if self.message.is_some() { 30.0 } else { 0.0 };
            let history_height =
                (full.height() - composer_height - 8.0 - message_reserve).max(120.0);
            let scroll_bottom = self.scroll_chat_bottom;
            egui::ScrollArea::vertical()
                .id_salt("chat_messages")
                .max_height(history_height)
                .min_scrolled_height(history_height)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_width(width - 8.0);
                    for message in &chat.messages {
                        match message.role {
                            ChatRole::User => {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::TOP),
                                    |ui| {
                                        egui::Frame::new()
                                            .fill(pal().bubble)
                                            .corner_radius(16.0)
                                            .inner_margin(egui::Margin::same(12))
                                            .show(ui, |ui| {
                                                ui.set_max_width(width * 0.72);
                                                ui.add(
                                                    egui::Label::new(body(&message.text)).wrap(),
                                                );
                                            });
                                    },
                                );
                                let (label, color) = match message.status {
                                    OrderStatus::Pending => ("Pendiente", pal().amber),
                                    OrderStatus::InProgress => ("En curso", pal().accent),
                                    OrderStatus::Done => ("Hecho", pal().green),
                                    OrderStatus::Cancelled => ("Cancelada", pal().muted),
                                };
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::TOP),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(label).size(11.5).color(color),
                                        );
                                    },
                                );
                            }
                            ChatRole::Muse => {
                                ui.horizontal_top(|ui| {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(22.0, 22.0),
                                        egui::Sense::hover(),
                                    );
                                    draw_mark(ui.painter(), rect.center(), 8.0);
                                    ui.add(egui::Label::new(body(&message.text)).wrap());
                                });
                            }
                        }
                        ui.add_space(10.0);
                    }
                    if scroll_bottom {
                        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                    }
                });
            if scroll_bottom {
                self.scroll_chat_bottom = false;
            }
            ui.add_space(8.0);
            self.composer(ui, waiting);
        }
        self.message_line(ui);
    }

    /// One sidebar chat row plus its "…" menu: renombrar, fijar,
    /// duplicar, exportar, mover a proyecto y eliminar, like
    /// Claude's chat menu. Inline and quiet, no popups.
    fn chat_sidebar_row(&mut self, ui: &mut egui::Ui, chat: &Chat, roots: &[String]) {
        let id = chat.id.clone();
        // Inline rename replaces the row.
        if let Some((rename_id, draft)) = self.renaming_chat.clone() {
            if rename_id == id {
                let mut draft = draft;
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut draft)
                        .desired_width(ui.available_width() - 14.0)
                        .hint_text("Nombre del chat"),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                self.renaming_chat = Some((id.clone(), draft.clone()));
                ui.horizontal(|ui| {
                    if quiet_button(ui, "Guardar").clicked() || enter {
                        match rename_chat(&self.config_path, &id, &draft) {
                            Ok(()) => self.renaming_chat = None,
                            Err(e) => {
                                self.message = Some((format!("No se pudo renombrar: {e:#}"), true));
                            }
                        }
                        self.last_chats_read = Instant::now() - Duration::from_secs(10);
                        self.refresh_chats();
                    }
                    if quiet_button(ui, "Cancelar").clicked() {
                        self.renaming_chat = None;
                    }
                });
                return;
            }
        }
        let orders = chat
            .messages
            .iter()
            .filter(|m| {
                m.role == ChatRole::User
                    && matches!(m.status, OrderStatus::Pending | OrderStatus::InProgress)
            })
            .count();
        let label = if orders > 0 {
            format!("{}  ·{orders}", truncate_label(&chat.title, 30))
        } else {
            truncate_label(&chat.title, 30)
        };
        let selected = self.page == Page::Chat && self.active_chat.as_deref() == Some(id.as_str());
        let (clicked, menu_clicked, _) = recent_row(ui, &label, selected, chat.pinned);
        if clicked {
            self.active_chat = Some(id.clone());
            self.page = Page::Chat;
        }
        if menu_clicked {
            self.chat_menu = if self.chat_menu.as_deref() == Some(id.as_str()) {
                None
            } else {
                Some(id.clone())
            };
            self.confirm_delete_chat = None;
        }
        if self.chat_menu.as_deref() != Some(id.as_str()) {
            return;
        }
        egui::Frame::new().show(ui, |ui| {
            ui.set_width(ui.available_width() - 14.0);
            let mut close = false;
            let mut refresh = false;
            if quiet_button(ui, "Renombrar").clicked() {
                self.renaming_chat = Some((id.clone(), chat.title.clone()));
                close = true;
            }
            let pin_label = if chat.pinned { "Desfijar" } else { "Fijar" };
            if quiet_button(ui, pin_label).clicked() {
                if let Err(e) = set_chat_pinned(&self.config_path, &id, !chat.pinned) {
                    self.message = Some((format!("{e:#}"), true));
                }
                refresh = true;
                close = true;
            }
            if quiet_button(ui, "Duplicar").clicked() {
                match duplicate_chat(&self.config_path, &id) {
                    Ok(copy) => {
                        self.active_chat = Some(copy.id);
                        self.page = Page::Chat;
                    }
                    Err(e) => self.message = Some((format!("{e:#}"), true)),
                }
                refresh = true;
                close = true;
            }
            if quiet_button(ui, "Exportar…").clicked() {
                let safe: String = chat
                    .title
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == ' ' || c == '-' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Exportar chat")
                    .set_file_name(format!("{}.md", safe.trim()))
                    .add_filter("Markdown", &["md"])
                    .save_file()
                {
                    match std::fs::write(&path, export_chat_markdown(chat)) {
                        Ok(()) => {
                            self.message =
                                Some((format!("Chat exportado a {}", path.display()), false));
                        }
                        Err(e) => {
                            self.message = Some((format!("No se pudo exportar: {e}"), true));
                        }
                    }
                }
                close = true;
            }
            if !roots.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Mover a proyecto")
                        .size(11.5)
                        .color(pal().muted),
                );
                for root in roots {
                    let name = Path::new(root)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| root.clone());
                    let mark = if chat.project.as_deref() == Some(root.as_str()) {
                        "✓ "
                    } else {
                        ""
                    };
                    if quiet_button(ui, &format!("{mark}{name}")).clicked() {
                        if let Err(e) = set_chat_project(&self.config_path, &id, Some(root)) {
                            self.message = Some((format!("{e:#}"), true));
                        }
                        refresh = true;
                        close = true;
                    }
                }
                if chat.project.is_some() && quiet_button(ui, "Sin proyecto").clicked() {
                    if let Err(e) = set_chat_project(&self.config_path, &id, None) {
                        self.message = Some((format!("{e:#}"), true));
                    }
                    refresh = true;
                    close = true;
                }
            }
            ui.add_space(4.0);
            if self.confirm_delete_chat.as_deref() == Some(id.as_str()) {
                ui.label(
                    egui::RichText::new("¿Eliminar este chat?")
                        .size(12.5)
                        .color(pal().amber),
                );
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Sí, eliminar").clicked() {
                        match delete_chat(&self.config_path, &id) {
                            Ok(()) => {
                                if self.active_chat.as_deref() == Some(id.as_str()) {
                                    self.active_chat = None;
                                }
                            }
                            Err(e) => {
                                self.message = Some((format!("No se pudo eliminar: {e:#}"), true));
                            }
                        }
                        self.confirm_delete_chat = None;
                        refresh = true;
                        close = true;
                    }
                    if quiet_button(ui, "Cancelar").clicked() {
                        self.confirm_delete_chat = None;
                    }
                });
            } else if quiet_button(ui, "Eliminar").clicked() {
                self.confirm_delete_chat = Some(id.clone());
            }
            if close {
                self.chat_menu = None;
            }
            if refresh {
                self.last_chats_read = Instant::now() - Duration::from_secs(10);
                self.refresh_chats();
            }
        });
        ui.add_space(4.0);
    }

    fn projects_page(&mut self, ui: &mut egui::Ui) {
        page_title(ui, "Proyectos");
        ui.add_space(6.0);
        ui.label(muted_text(
            "Carpetas que tu Muse puede ver y en las que puede trabajar. Todo lo demás en este PC sigue privado.",
        ));
        ui.add_space(12.0);

        let roots: Vec<PathBuf> = self.config.allowed_roots.clone();
        if roots.is_empty() {
            card(ui, |ui| {
                ui.label(muted_text("Sin proyectos todavía. Añade el primero abajo."));
            });
        }
        for (i, root) in roots.iter().enumerate() {
            let root_clone = root.clone();
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    icon_label(ui, ph::FOLDER, 22.0, pal().accent);
                    let name = root
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| root.display().to_string());
                    ui.label(
                        egui::RichText::new(name)
                            .size(17.0)
                            .strong()
                            .color(pal().ink),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if quiet_button(ui, "Retirar").clicked() {
                            self.confirm_remove = Some(i);
                        }
                        if primary_button(ui, "Abrir en el editor").clicked() {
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
                            "Abierto por última vez {}",
                            dt.format("%d/%m/%Y %H:%M")
                        )));
                    }
                }
                ui.add_space(10.0);
                ui.label(muted_text("Permisos de este proyecto:"));
                ui.add_space(6.0);
                self.permission_picker(ui, Some(root));
                if self.confirm_remove == Some(i) {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("¿Retirar este proyecto de la lista autorizada?")
                                .color(pal().amber),
                        );
                        if secondary_button(ui, "Sí, retirar").clicked() {
                            self.config.remove_root(i);
                            self.confirm_remove = None;
                            if self.save() {
                                self.message = Some(("Proyecto retirado.".into(), false));
                                self.restart_server();
                            }
                        }
                        if quiet_button(ui, "Cancelar").clicked() {
                            self.confirm_remove = None;
                        }
                    });
                }
            });
        }

        card(ui, |ui| {
            card_title(ui, "Proyecto nuevo");
            ui.label(muted_text(
                "Crea una carpeta nueva para un proyecto y autorízala en un paso.",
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
                ui.label(muted_text(&format!("Dentro de: {}", parent.display())));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_project_name)
                            .hint_text("Nombre del proyecto, p. ej. MiJuego")
                            .desired_width(300.0),
                    );
                    if primary_button(ui, &format!("{}  Create project", ph::PLUS)).clicked() {
                        let name = self.new_project_name.trim().to_string();
                        if name.is_empty()
                            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
                        {
                            self.message = Some((
                                "Dale al proyecto un nombre de carpeta simple.".into(),
                                true,
                            ));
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
                                        Some((format!("No se pudo crear el proyecto: {e}"), true));
                                }
                            }
                        }
                    }
                    if quiet_button(ui, "Cancelar").clicked() {
                        self.new_project_parent = None;
                    }
                });
            }
        });

        card(ui, |ui| {
            card_title(ui, "Añadir un proyecto existente");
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
                if secondary_button(ui, "Añadir").clicked() || enter {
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
                                    pal().accent
                                } else {
                                    pal().ink
                                }),
                            )
                            .fill(if selected {
                                pal().accent_soft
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
                                .color(pal().ink),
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
            page_title(ui, "Editor");
            ui.add_space(10.0);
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
            ui.label(muted_text("Añade primero un proyecto, en Proyectos."));
            return;
        };

        // Search by name and by text, inside the project.
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.file_filter)
                    .hint_text("Filtrar archivos por nombre")
                    .desired_width(220.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.text_search)
                    .hint_text("Buscar texto en el proyecto")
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
                FileAction::NewFile(dir) => ("Nombre del archivo nuevo:", dir.clone()),
                FileAction::NewFolder(dir) => ("Nombre de la carpeta nueva:", dir.clone()),
                FileAction::Rename(path) => (
                    "Renombrar a:",
                    path.parent().map(|d| d.to_path_buf()).unwrap_or_default(),
                ),
            };
            ui.horizontal(|ui| {
                ui.label(muted_text(&format!("{label}  (in {})", dir.display())));
                ui.add(egui::TextEdit::singleline(&mut self.file_action_name).desired_width(260.0));
                if primary_button(ui, &format!("{}  Done", ph::CHECK)).clicked() {
                    self.apply_file_action(action.clone());
                }
                if quiet_button(ui, "Cancelar").clicked() {
                    self.file_action = None;
                }
            });
        }
        if let Some(target) = self.confirm_delete_path.clone() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "¿Mover {} a la papelera de la app?",
                        target.display()
                    ))
                    .color(pal().amber),
                );
                if secondary_button(ui, "Sí, mover a la papelera").clicked() {
                    self.delete_to_trash(target);
                    self.confirm_delete_path = None;
                }
                if quiet_button(ui, "Cancelar").clicked() {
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
            egui::Frame::new().show(ui, |ui| {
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
                    ui.label(muted_text(
                        "Abre un archivo del árbol para empezar a editar.",
                    ));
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
                                    pal().card
                                } else {
                                    pal().ink
                                }),
                            )
                            .fill(if selected { pal().accent } else { pal().card })
                            .stroke(egui::Stroke::new(1.0, pal().border))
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
                                    egui::RichText::new("Cambios sin guardar: Ctrl+S para guardar")
                                        .size(13.5)
                                        .color(pal().amber),
                                );
                            }
                        });
                    }
                    ui.add_space(6.0);
                    if let Some(file) = self.open_files.get_mut(self.active_tab) {
                        let syntax = syntax_for(&file.path);
                        static THEME: std::sync::LazyLock<egui_code_editor::Color32Theme> =
                            std::sync::LazyLock::new(|| {
                                if is_dark() {
                                    egui_code_editor::ColorTheme::GITHUB_DARK.into()
                                } else {
                                    egui_code_editor::ColorTheme::GITHUB_LIGHT.into()
                                }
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
        page_title(ui, "Aprobaciones");
        ui.add_space(6.0);
        ui.label(muted_text(
            "Cambios que propone tu Muse. Nada se escribe hasta que lo apruebes aquí.",
        ));
        ui.add_space(12.0);
        card(ui, |ui| {
            card_title(ui, "Permisos");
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
                ui.label(muted_text("Sin propuestas pendientes. Cuando tu Muse quiera escribir, editar o borrar, te lo pedirá aquí primero."));
            });
        }
        for proposal in &pending {
            let proposal = proposal.clone();
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let kind_label = match proposal.kind {
                        ProposalKind::Write => "Escribir",
                        ProposalKind::Edit => "Editar",
                        ProposalKind::Delete => "Eliminar",
                        ProposalKind::Command => "Ejecutar comando",
                    };
                    ui.label(
                        egui::RichText::new(format!("{kind_label} — {}", proposal.summary))
                            .size(16.0)
                            .strong()
                            .color(pal().ink),
                    );
                });
                ui.label(muted_text(&proposal.path.display().to_string()));
                if proposal.kind == ProposalKind::Command {
                    if let Some(command) = &proposal.command {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            icon_label(ui, ph::TERMINAL_WINDOW, 18.0, pal().accent);
                            ui.label(
                                egui::RichText::new(command)
                                    .monospace()
                                    .size(14.0)
                                    .strong()
                                    .color(pal().ink),
                            );
                        });
                        ui.label(muted_text(
                            "Se ejecuta en este PC en la carpeta de arriba, con límite de tiempo. La salida se captura y se registra.",
                        ));
                    }
                }
                ui.add_space(10.0);
                egui::Frame::new().show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(format!("diff-{}", proposal.id))
                        .max_height(280.0)
                        .show(ui, |ui| {
                            for line in proposal.diff.lines() {
                                let color = if line.starts_with("+ ") {
                                    pal().green
                                } else if line.starts_with("- ") {
                                    pal().red
                                } else {
                                    pal().muted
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
                                    Some((format!("Aplicado: {}", proposal.summary), false));
                            }
                            Err(e) => {
                                self.message = Some((format!("No se pudo aplicar: {e:#}"), true));
                            }
                        }
                        self.last_proposals_read = Instant::now() - Duration::from_secs(10);
                        self.refresh_proposals();
                    }
                    if secondary_button(ui, &format!("{}  Deny", ph::X)).clicked() {
                        match reject_proposal(&self.config, &self.config_path, &proposal.id) {
                            Ok(_) => {
                                self.message =
                                    Some((format!("Denegado: {}", proposal.summary), false));
                            }
                            Err(e) => {
                                self.message = Some((format!("No se pudo denegar: {e:#}"), true));
                            }
                        }
                        self.last_proposals_read = Instant::now() - Duration::from_secs(10);
                        self.refresh_proposals();
                    }
                    if quiet_button(ui, "Permitir siempre esto").clicked() {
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
                                    "Aplicado, y este tipo de cambio no volverá a preguntar en este proyecto. Revócalo en Ajustes.".into(),
                                    false,
                                ));
                            }
                            Err(e) => {
                                self.message = Some((format!("No se pudo aplicar: {e:#}"), true));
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
            ui.label(serif("Historial de cambios", 22.0));
            ui.add_space(10.0);
            card(ui, |ui| {
                for item in &history {
                    ui.horizontal(|ui| {
                        let (label, color) = match item.status {
                            ProposalStatus::Applied => ("Aplicado", pal().green),
                            ProposalStatus::Rejected => ("Denegado / deshecho", pal().muted),
                            ProposalStatus::Failed => ("Falló", pal().red),
                            ProposalStatus::Pending => ("Pendiente", pal().amber),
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
                                    if quiet_button(ui, "Deshacer").clicked() {
                                        match undo_proposal(
                                            &self.config,
                                            &self.config_path,
                                            &item.id,
                                        ) {
                                            Ok(_) => {
                                                self.message = Some((
                                                    format!("Deshecho: {}", item.summary),
                                                    false,
                                                ));
                                            }
                                            Err(e) => {
                                                self.message = Some((
                                                    format!("No se pudo deshacer: {e:#}"),
                                                    true,
                                                ));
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
        page_title(ui, "Ajustes");
        ui.add_space(12.0);

        // Token: hidden unless explicitly revealed, with a warning.
        card(ui, |ui| {
            card_title(ui, "Tu token");
            ui.label(muted_text(
                "La clave que usa tu Muse para conectar. Trátala como una contraseña: métela solo en la tarjeta segura que te muestre tu Muse, nunca en el chat ni en capturas.",
            ));
            ui.add_space(12.0);
            if self.show_token {
                egui::Frame::new().show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(&self.config.token)
                            .monospace()
                            .size(13.0)
                            .color(pal().ink),
                    );
                });
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "Quien vea esto puede leer tus carpetas autorizadas. Ocúltalo antes de compartir pantalla.",
                    )
                    .size(13.5)
                    .color(pal().amber),
                );
                ui.add_space(10.0);
            }
            ui.horizontal(|ui| {
                let just_copied = self
                    .copied_until
                    .map(|until| Instant::now() < until)
                    .unwrap_or(false);
                let copy_label = if just_copied {
                    "Copiado"
                } else {
                    "Copiar token"
                };
                if primary_button(ui, copy_label).clicked() {
                    self.copy_token();
                }
                let label = if self.show_token {
                    "Ocultar"
                } else {
                    "Mostrar"
                };
                if secondary_button(ui, label).clicked() {
                    self.show_token = !self.show_token;
                }
                if quiet_button(ui, "Generar token nuevo").clicked() {
                    self.confirm_token = true;
                }
            });
            if self.confirm_token {
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(
                        "El token antiguo dejará de funcionar al momento. ¿Seguir?",
                    )
                    .color(pal().amber),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Sí, generar uno nuevo").clicked() {
                        self.config.regenerate_token();
                        self.confirm_token = false;
                        // New token stays hidden too; copy it, don't display it.
                        self.show_token = false;
                        if self.save() {
                            self.message = Some((
                                "Token nuevo generado. Cópialo y dáselo a tu Muse.".into(),
                                false,
                            ));
                            self.restart_server();
                        }
                    }
                    if quiet_button(ui, "Cancelar").clicked() {
                        self.confirm_token = false;
                    }
                });
            }
        });

        card(ui, |ui| {
            card_title(ui, "Dirección de conexión");
            ui.label(muted_text(
                "El puente escucha solo en este PC (127.0.0.1) y Tailscale lo publica en tu red privada como https://este-pc.tu-red.ts.net. No hay nada que configurar aquí: poner la IP 100.x de Tailscale como escucha rompía la conexión, así que ya no se puede tocar.",
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                status_dot(ui, pal().green);
                ui.label(body(&format!("Escuchando en {}", self.config.bind)));
            });
            if let Some(ip) = self.tailscale_ip.clone() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    status_dot(ui, pal().green);
                    ui.label(muted_text(&format!("Tailscale detectado en este PC: {ip}")));
                });
            }
        });

        card(ui, |ui| {
            card_title(ui, "Permisos");
            self.permission_picker(ui, None);
            ui.add_space(14.0);
            ui.label(
                egui::RichText::new("Reglas de permiso permanente")
                    .size(15.0)
                    .strong()
                    .color(pal().ink),
            );
            ui.add_space(6.0);
            if self.config.always_allow.is_empty() {
                ui.label(muted_text(
                    "Ninguna todavía. Usa «Permitir siempre esto» en una propuesta para añadir una.",
                ));
            } else {
                let rules = self.config.always_allow.clone();
                for (i, rule) in rules.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(body(&format!("{} in {}", rule.kind, rule.root.display())));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if quiet_button(ui, "Revocar").clicked() {
                                self.config.always_allow.remove(i);
                                let _ = self.save();
                                self.restart_server();
                                self.message = Some(("Regla revocada.".into(), false));
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            }
            ui.add_space(10.0);
            ui.label(muted_text(
                "Copias de seguridad, papelera, propuestas y registro viven junto a tu configuración, fuera de la carpeta de instalación, para que las actualizaciones no los toquen.",
            ));
        });

        card(ui, |ui| {
            card_title(ui, "Apariencia");
            ui.horizontal(|ui| {
                for (value, label) in [("dark", "Oscuro"), ("light", "Claro")] {
                    let selected = self.config.theme == value;
                    let button = egui::Button::new(
                        egui::RichText::new(label).size(13.5).color(if selected {
                            pal().on_accent
                        } else {
                            pal().ink
                        }),
                    )
                    .fill(if selected { pal().accent } else { pal().card })
                    .stroke(egui::Stroke::new(1.0, pal().border))
                    .corner_radius(8.0)
                    .min_size(egui::vec2(0.0, 32.0));
                    if ui.add(button).clicked() && !selected {
                        self.config.theme = value.to_string();
                        let _ = self.save();
                    }
                }
            });
            ui.label(muted_text(
                "Oscuro como Claude, o claro crema. Se aplica al momento y se recuerda.",
            ));
        });

        card(ui, |ui| {
            card_title(ui, "Conexión y arranque");
            let mut auto = self.config.auto_connect;
            if ui
                .checkbox(&mut auto, "Conectar automáticamente al abrir")
                .changed()
            {
                self.config.auto_connect = auto;
                if auto {
                    // Turning it back on also clears a remembered
                    // manual disconnect and connects right away.
                    self.config.user_disconnected = false;
                }
                if self.save() {
                    self.message = Some((
                        if auto {
                            "Al abrir la app, tu Muse se conectará solo.".into()
                        } else {
                            "Conexión automática desactivada. Pulsa Conectar cada vez que abras la app.".into()
                        },
                        false,
                    ));
                    if auto {
                        self.start_auto_connect();
                    }
                }
            }
            ui.label(muted_text(
                "Con Tailscale conectado y una carpeta autorizada, abrir Muse Codex conecta solo. Si pulsas Desconectar se recuerda: no reconectará hasta que pulses Conectar otra vez.",
            ));
            ui.add_space(12.0);
            let mut start_windows = self.config.start_with_windows;
            if ui
                .checkbox(&mut start_windows, "Arrancar con Windows")
                .changed()
            {
                self.config.start_with_windows = start_windows;
                match crate::autostart::apply(start_windows, self.config.start_minimized) {
                    Ok(()) => {
                        if self.save() {
                            self.message = Some((
                                if start_windows {
                                    "Muse Codex arrancará cuando inicies sesión en Windows.".into()
                                } else {
                                    "Muse Codex ya no arrancará con Windows.".into()
                                },
                                false,
                            ));
                        }
                    }
                    Err(e) => {
                        self.config.start_with_windows = !start_windows;
                        self.message = Some((e, true));
                    }
                }
            }
            let mut minimized = self.config.start_minimized;
            if ui
                .add_enabled(
                    self.config.start_with_windows,
                    egui::Checkbox::new(
                        &mut minimized,
                        "Arrancar minimizado en la barra de tareas",
                    ),
                )
                .changed()
            {
                self.config.start_minimized = minimized;
                match crate::autostart::apply(true, minimized) {
                    Ok(()) => {
                        let _ = self.save();
                    }
                    Err(e) => {
                        self.config.start_minimized = !minimized;
                        self.message = Some((e, true));
                    }
                }
            }
            ui.label(muted_text(
                "Entrada de arranque por usuario, sin administrador. Minimizado lo deja en la barra de tareas, a un clic; no hay icono de bandeja.",
            ));
        });

        card(ui, |ui| {
            card_title(ui, "Avisar a tu Muse por correo");
            ui.label(muted_text(
                "Al enviar una orden en el chat, la app manda un correo breve a tu Muse para que revise la bandeja al momento, sin esperar a su revisión programada. El texto de la orden no se manda, solo el título del chat. Usa tu propio correo con una contraseña de aplicación; se guarda solo en este PC y solo se envía, cifrada con TLS, a tu servidor SMTP.",
            ));
            ui.add_space(10.0);
            let mut enabled = self.config.email_notify.enabled;
            if ui
                .checkbox(
                    &mut enabled,
                    "Avisar a tu Muse por correo al enviar una orden",
                )
                .changed()
            {
                self.config.email_notify.enabled = enabled;
            }
            ui.add_space(8.0);
            let field =
                |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str, password: bool| {
                    ui.label(muted_text(label));
                    ui.add(
                        egui::TextEdit::singleline(value)
                            .hint_text(hint)
                            .password(password)
                            .desired_width(360.0),
                    );
                    ui.add_space(6.0);
                };
            field(
                ui,
                "Correo de tu Muse",
                &mut self.config.email_notify.muse_email,
                "nombre@muse.ai",
                false,
            );
            field(
                ui,
                "Tu correo (remitente, verificado con tu Muse si puedes)",
                &mut self.config.email_notify.from_email,
                "tu-correo@gmail.com",
                false,
            );
            field(
                ui,
                "Servidor SMTP",
                &mut self.config.email_notify.smtp_host,
                "smtp.gmail.com",
                false,
            );
            ui.label(muted_text("Puerto"));
            ui.horizontal(|ui| {
                for (port, label) in [(587_u16, "587 · STARTTLS"), (465_u16, "465 · TLS")] {
                    let selected = self.config.email_notify.smtp_port == port;
                    let button = egui::Button::new(
                        egui::RichText::new(label).size(13.5).color(if selected {
                            pal().on_accent
                        } else {
                            pal().ink
                        }),
                    )
                    .fill(if selected { pal().accent } else { pal().card })
                    .stroke(egui::Stroke::new(1.0, pal().border))
                    .corner_radius(8.0)
                    .min_size(egui::vec2(0.0, 32.0));
                    if ui.add(button).clicked() {
                        self.config.email_notify.smtp_port = port;
                    }
                }
            });
            ui.add_space(6.0);
            field(
                ui,
                "Usuario SMTP (normalmente tu correo)",
                &mut self.config.email_notify.smtp_username,
                "tu-correo@gmail.com",
                false,
            );
            field(
                ui,
                "Contraseña de aplicación",
                &mut self.config.email_notify.smtp_password,
                "contraseña de aplicación, no la de tu cuenta",
                true,
            );
            ui.label(muted_text(
                "En Gmail: cuenta de Google, Seguridad, Contraseñas de aplicaciones. Sin cifrar nunca se manda: solo STARTTLS (587) o TLS (465).",
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Guardar aviso por correo").clicked() {
                    if self.config.email_notify.enabled {
                        match self.config.email_notify.validate() {
                            Ok(()) => {
                                if self.save() {
                                    self.message = Some((
                                        "Aviso por correo guardado. Al enviar una orden, tu Muse recibirá un correo.".into(),
                                        false,
                                    ));
                                }
                            }
                            Err(e) => {
                                self.message = Some((format!("{e:#}"), true));
                            }
                        }
                    } else if self.save() {
                        self.message = Some(("Aviso por correo desactivado.".into(), false));
                    }
                }
                let sending = self.email_rx.is_some();
                if ui
                    .add_enabled(!sending, egui::Button::new("Enviar correo de prueba"))
                    .clicked()
                {
                    match self.config.email_notify.validate() {
                        Ok(()) => {
                            let _ = self.save();
                            self.email_is_test = true;
                            self.email_rx = Some(crate::notify::spawn_wake_email(
                                self.config.email_notify.clone(),
                                "prueba".into(),
                                true,
                            ));
                            self.message =
                                Some(("Enviando correo de prueba…".into(), false));
                        }
                        Err(e) => {
                            self.message = Some((format!("{e:#}"), true));
                        }
                    }
                }
            });
        });

        card(ui, |ui| {
            card_title(ui, "Acerca de");
            ui.label(muted_text(&format!(
                "Muse Codex v{}",
                env!("CARGO_PKG_VERSION")
            )));
            ui.label(muted_text(&format!(
                "Config: {}",
                self.config_path.display()
            )));
            ui.label(muted_text(
                "Código abierto: github.com/Sniper865/Muse-Codex",
            ));
        });
        self.message_line(ui);
    }
}

fn step_badge(ui: &mut egui::Ui, number: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), 13.0, pal().accent_soft);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        number,
        egui::FontId::proportional(14.0),
        pal().accent,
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
        // Theme from config, applied live when changed in Settings.
        let dark = self.config.theme != "light";
        set_palette(dark);
        if self.applied_theme != self.config.theme {
            self.applied_theme = self.config.theme.clone();
            apply_theme(ui.ctx(), dark);
        }
        if self.minimize_pending {
            self.minimize_pending = false;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        self.poll_server();
        self.poll_watchdog();
        self.poll_tunnel();
        self.poll_tailscale();
        self.refresh_activity();
        self.refresh_proposals();
        self.refresh_chats();
        self.poll_update();
        self.poll_email();
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        if self.needs_setup() {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(pal().bg)
                        .inner_margin(egui::Margin::same(28)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.set_max_width(520.0);
                            self.setup_page(ui);
                        });
                    });
                });
            return;
        }

        // Narrow, clean sidebar like Claude: Nuevo, Buscar,
        // Proyectos, then the chat/session list; small status text
        // at the bottom. No big buttons, no cards.
        // exact_size, not default_size: in egui 0.38 default_size only
        // sets the initial size and leaves max at infinity, so content
        // that takes the available width (nav rows, chat list) made
        // the sidebar swallow the whole window in v0.6.0.
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(232.0)
            .frame(
                egui::Frame::new()
                    .fill(pal().sidebar)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
                    draw_mark(ui.painter(), rect.center(), 11.0);
                    ui.label(serif("Muse Codex", 15.5));
                });
                ui.add_space(14.0);
                if ui
                    .add_sized(
                        [ui.available_width() - 4.0, 36.0],
                        egui::Button::new(
                            egui::RichText::new(format!("{}  Nuevo chat", ph::PLUS))
                                .size(14.0)
                                .strong()
                                .color(pal().on_accent),
                        )
                        .fill(pal().accent)
                        .corner_radius(10.0),
                    )
                    .clicked()
                {
                    self.new_chat();
                }
                ui.add_space(2.0);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.chat_search)
                            .hint_text("Buscar chats…")
                            .desired_width(ui.available_width() - 4.0),
                    )
                    .changed()
                {
                    self.page = Page::Chat;
                }
                ui.add_space(10.0);
                // All navigation in the sidebar, like Claude
                // (Dani's ask): no top tabs.
                let pending = self.pending_count();
                let approvals = if pending > 0 {
                    format!("Aprobaciones ({pending})")
                } else {
                    "Aprobaciones".to_string()
                };
                for (page, glyph, label) in [
                    (Page::Folders, ph::FOLDER, "Proyectos".to_string()),
                    (Page::Editor, ph::CODE, "Editor".to_string()),
                    (Page::Approvals, ph::CHECK_CIRCLE, approvals),
                    (Page::Activity, ph::PULSE, "Actividad".to_string()),
                    (Page::Status, ph::HOUSE, "Inicio".to_string()),
                    (Page::Settings, ph::GEAR, "Ajustes".to_string()),
                ] {
                    if side_row(ui, glyph, &label, self.page == page) {
                        self.page = page;
                    }
                }
                ui.add_space(16.0);
                // Chats grouped like Claude: Fijados first, then one
                // group per project folder, then the rest. Search
                // matches titles and message text.
                let query = self.chat_search.trim().to_lowercase();
                let roots: Vec<String> = self
                    .config
                    .allowed_roots
                    .iter()
                    .map(|r| r.display().to_string())
                    .collect();
                let mut groups: Vec<(String, Vec<Chat>)> = Vec::new();
                let matches_query = |c: &Chat| {
                    query.is_empty()
                        || c.title.to_lowercase().contains(&query)
                        || c.messages
                            .iter()
                            .any(|m| m.text.to_lowercase().contains(&query))
                };
                let visible: Vec<Chat> = self
                    .chats
                    .iter()
                    .rev()
                    .filter(|c| matches_query(c))
                    .cloned()
                    .collect();
                let pinned: Vec<Chat> = visible.iter().filter(|c| c.pinned).cloned().collect();
                if !pinned.is_empty() {
                    groups.push(("Fijados".into(), pinned));
                }
                for root in &roots {
                    let in_project: Vec<Chat> = visible
                        .iter()
                        .filter(|c| !c.pinned && c.project.as_deref() == Some(root.as_str()))
                        .cloned()
                        .collect();
                    if !in_project.is_empty() {
                        let name = Path::new(root)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| root.clone());
                        groups.push((name, in_project));
                    }
                }
                let rest: Vec<Chat> = visible
                    .iter()
                    .filter(|c| {
                        !c.pinned
                            && c.project
                                .as_ref()
                                .is_none_or(|project| !roots.contains(project))
                    })
                    .cloned()
                    .collect();
                if !rest.is_empty() || groups.is_empty() {
                    groups.push(("Recientes".into(), rest));
                }
                // Reserve room for the bottom status block.
                let list_height = (ui.available_height() - 92.0).max(60.0);
                egui::ScrollArea::vertical()
                    .id_salt("sidebar_chats")
                    .max_height(list_height)
                    .show(ui, |ui| {
                        for (group_name, chats) in &groups {
                            ui.label(
                                egui::RichText::new(group_name)
                                    .size(11.5)
                                    .color(pal().muted),
                            );
                            ui.add_space(3.0);
                            if chats.is_empty() {
                                ui.label(
                                    egui::RichText::new("Sin chats todavía")
                                        .size(12.5)
                                        .color(pal().muted),
                                );
                            }
                            for chat in chats {
                                self.chat_sidebar_row(ui, chat, &roots);
                            }
                            ui.add_space(10.0);
                        }
                    });

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    egui::Frame::new().show(ui, |ui| {
                        ui.set_width(ui.available_width() - 14.0);
                        ui.label(
                            egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .size(11.5)
                                .color(pal().muted),
                        );
                        let (pdot, ptext) = match self.config.permission_mode.as_str() {
                            "full" => (pal().red, "Aprobación total"),
                            "rules" => (pal().amber, "Reglas de permiso"),
                            _ => (pal().green, "Preguntar siempre"),
                        };
                        ui.horizontal(|ui| {
                            status_dot(ui, pdot);
                            ui.label(egui::RichText::new(ptext).size(11.5).color(pal().muted));
                        });
                        let (dot, text) = match &self.tunnel_state {
                            TunnelState::Active(_)
                                if !matches!(self.state, ServerState::Running) =>
                            {
                                (pal().amber, "Reconectando…")
                            }
                            TunnelState::Active(_) if self.paused => (pal().amber, "En pausa"),
                            TunnelState::Active(_) => (pal().green, "Conectado"),
                            TunnelState::Connecting(_) => (pal().amber, "Conectando…"),
                            TunnelState::Failed(_) => (pal().red, "Sin conexión"),
                            TunnelState::Off => match &self.state {
                                ServerState::Running if self.paused => (pal().amber, "En pausa"),
                                ServerState::Running => (pal().green, "Listo"),
                                ServerState::Starting => (pal().amber, "Arrancando…"),
                                ServerState::Waiting => (pal().amber, "Esperando"),
                                ServerState::Stopped => (pal().muted, "Parado"),
                                ServerState::Failed(_) => (pal().red, "Error"),
                            },
                        };
                        ui.horizontal(|ui| {
                            status_dot(ui, dot);
                            ui.label(egui::RichText::new(text).size(11.5).color(pal().muted));
                        });
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal().bg)
                    .inner_margin(egui::Margin::symmetric(24, 16)),
            )
            .show(ui, |ui| {
                // Slim banners, never cards.
                if let Some(version) = self.update_available.clone() {
                    ui.horizontal(|ui| {
                        ui.label(body(&format!(
                            "Muse Codex {version} está disponible."
                        )));
                        if self.update_busy {
                            ui.spinner();
                            ui.label(muted_text("Descargando… la app se reiniciará."));
                        } else if primary_button(ui, "Actualizar ahora").clicked() {
                            self.update_busy = true;
                            std::thread::spawn(|| {
                                let _ = crate::update::download_and_restart();
                            });
                        }
                        if quiet_button(ui, "Más tarde").clicked() {
                            self.update_available = None;
                        }
                    });
                    ui.add_space(10.0);
                }
                if self.config.permission_mode == "full" {
                    ui.horizontal(|ui| {
                        status_dot(ui, pal().red);
                        ui.label(
                            egui::RichText::new(
                                "Aprobación total activada: tu Muse cambia archivos automáticamente, sin preguntar.",
                            )
                            .size(13.0)
                            .color(pal().red),
                        );
                        if quiet_button(ui, "Desactivar").clicked() {
                            self.config.permission_mode = "ask".into();
                            let _ = self.save();
                            self.restart_server();
                        }
                        let pause_label = if self.paused {
                            "Reanudar"
                        } else {
                            "Pausar"
                        };
                        if quiet_button(ui, pause_label).clicked() {
                            self.toggle_pause();
                        }
                    });
                    ui.add_space(10.0);
                }
                if self.page == Page::Chat {
                    // Chat manages its own scrolling/composer layout.
                    self.chat_page(ui);
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.set_max_width(match self.page {
                            Page::Editor => 1400.0,
                            _ => 760.0,
                        });
                        match self.page {
                            Page::Status => self.status_page(ui),
                            Page::Chat => unreachable!(),
                            Page::Folders => self.projects_page(ui),
                            Page::Editor => self.editor_page(ui),
                            Page::Approvals => self.approvals_page(ui),
                            Page::Activity => self.activity_page(ui),
                            Page::Settings => self.settings_page(ui),
                        }
                    });
                }
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Closing the app disconnects: public tunnel dies with its ssh,
        // and our Tailscale serve handler is turned off (only ours).
        self.stop_connection_blocking();
        self.shutdown_server();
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

/// Apply the active palette to egui's own visuals (inputs, scroll
/// bars, checkboxes), dark or light.
fn apply_theme(ctx: &egui::Context, dark: bool) {
    set_palette(dark);
    let mut style = (*ctx.global_style()).clone();
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.panel_fill = pal().bg;
    style.visuals.window_fill = pal().bg;
    style.visuals.extreme_bg_color = pal().card;
    style.visuals.faint_bg_color = pal().sidebar;
    style.visuals.override_text_color = Some(pal().ink);
    style.visuals.hyperlink_color = pal().accent;
    style.visuals.selection.bg_fill = pal().accent_soft;
    style.visuals.selection.stroke = egui::Stroke::new(1.0, pal().accent);
    for widget in [
        &mut style.visuals.widgets.noninteractive,
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.corner_radius = 8.0.into();
        widget.fg_stroke = egui::Stroke::new(1.0, pal().ink);
        widget.bg_stroke = egui::Stroke::new(1.0, pal().border);
    }
    style.visuals.widgets.inactive.bg_fill = pal().card;
    style.visuals.widgets.inactive.weak_bg_fill = pal().card;
    style.visuals.widgets.hovered.bg_fill = pal().hover;
    style.visuals.widgets.hovered.weak_bg_fill = pal().hover;
    style.visuals.widgets.active.bg_fill = pal().accent_soft;
    style.visuals.widgets.active.weak_bg_fill = pal().accent_soft;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    ctx.set_global_style(style);
}

pub fn run(config: Config, config_path: PathBuf, first_run: bool, minimized: bool) -> Result<()> {
    let dark = config.theme != "light";
    set_palette(dark);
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
            apply_theme(&cc.egui_ctx, dark);
            Ok(Box::new(App::new(
                config,
                config_path,
                first_run,
                minimized,
            )))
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

    /// Regression test for v0.6.0: the sidebar swallowed the whole
    /// window because `default_size` leaves the panel max at infinity
    /// and the nav rows take the available width. The sidebar must
    /// stay at 240 px and leave the rest to the central panel.
    #[test]
    fn sidebar_stays_narrow_and_central_panel_gets_the_rest() {
        let ctx = egui::Context::default();
        let mut sidebar_width = 0.0;
        let mut central_width = 0.0;
        let mut recent_right_edge = 0.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        // Two frames: egui panels settle their size on the second pass.
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.clone(), |ui| {
                egui::Panel::left("sidebar")
                    .resizable(false)
                    .exact_size(232.0)
                    .frame(
                        egui::Frame::new()
                            .fill(pal().sidebar)
                            .inner_margin(egui::Margin::same(8)),
                    )
                    .show(ui, |ui| {
                        sidebar_width = ui.max_rect().width();
                        side_row(ui, ph::PLUS, "Nuevo", false);
                        side_row(ui, ph::GEAR, "Ajustes", true);
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            let (_, _, edge) = recent_row(
                                ui,
                                "Prueba ·1 con un título muy largo que no cabe",
                                true,
                                true,
                            );
                            recent_right_edge = edge;
                            recent_row(ui, "New chat", false, false);
                        });
                    });
                egui::CentralPanel::default().show(ui, |ui| {
                    central_width = ui.max_rect().width();
                    ui.label("Hola, Dani");
                });
            });
            output.textures_delta.clear();
        }
        // 232 total - 16 margins - 1 separator line = 215 inner.
        assert!(
            (sidebar_width - 215.0).abs() < 1.0,
            "sidebar inner width should be 215, got {sidebar_width}"
        );
        assert!(
            recent_right_edge <= 224.0,
            "menu button must stay inside the 232px sidebar, right edge {recent_right_edge}"
        );
        assert!(
            central_width > 1000.0,
            "central panel should get the rest of 1280, got {central_width}"
        );
    }

    #[test]
    fn chat_waiting_locks_until_reply_or_done() {
        use musecodex::{ChatMessage, OrderStatus};
        let msg = |role, status| ChatMessage {
            id: "m".into(),
            role,
            text: "x".into(),
            created: String::new(),
            status,
        };
        let chat = |messages| Chat {
            id: "c".into(),
            title: "t".into(),
            created: String::new(),
            updated: String::new(),
            messages,
            pinned: false,
            project: None,
        };
        assert!(!chat_waiting(&chat(vec![])));
        assert!(chat_waiting(&chat(vec![msg(
            ChatRole::User,
            OrderStatus::Pending
        )])));
        assert!(chat_waiting(&chat(vec![msg(
            ChatRole::User,
            OrderStatus::InProgress
        )])));
        assert!(!chat_waiting(&chat(vec![msg(
            ChatRole::User,
            OrderStatus::Done
        )])));
        assert!(!chat_waiting(&chat(vec![
            msg(ChatRole::User, OrderStatus::Pending),
            msg(ChatRole::Muse, OrderStatus::Done),
        ])));
        // Cancelled unlocks the composer.
        assert!(!chat_waiting(&chat(vec![msg(
            ChatRole::User,
            OrderStatus::Cancelled
        )])));
    }

    #[test]
    fn audit_line_formatting() {
        let line =
            r#"{"ts":"2026-12-26T21:59:00+00:00","op":"list","path":"C:\\Docs","result":"ok"}"#;
        assert_eq!(format_audit_line(line), "21:59:00  list  C:\\Docs  → ok");
        assert_eq!(format_audit_line("garbage"), "garbage");
    }
}
