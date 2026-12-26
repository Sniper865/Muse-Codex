//! Terminal UI: the whole app. Double-clicking the executable lands here.
//! First-run setup (token, folders, bind address), server start/stop,
//! pause/resume and recent audit activity — no terminal commands needed.
//!
//! Keys: `a` add folder, `d`/Del remove folder, arrows select,
//! `b` edit bind address, `c` copy token, `t` new token,
//! `s` start/stop server, `p` pause/resume access, `q` quit.

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use musebridge::{
    audit_path, is_unspecified_bind, load_shared_state, save_shared_state, state_path_for, Config,
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Wrap},
    Terminal,
};
use std::{
    io::{Stdout, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinHandle};

#[derive(Clone, PartialEq)]
enum Mode {
    Normal,
    AddFolder,
    EditBind,
    ConfirmRemove,
    ConfirmNewToken,
}

#[derive(Clone, PartialEq)]
enum ServerState {
    Stopped,
    WaitingForFolder,
    Running,
    Error(String),
}

struct Server {
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
    state: ServerState,
    manual_stop: bool,
}

impl Server {
    fn new() -> Self {
        Self {
            shutdown: None,
            task: None,
            state: ServerState::Stopped,
            manual_stop: false,
        }
    }

    fn start(&mut self, config: &Config, config_path: &Path) {
        self.stop();
        if config.canonical_roots().is_empty() {
            self.state = ServerState::WaitingForFolder;
            return;
        }
        let (tx, rx) = oneshot::channel::<()>();
        let cfg = config.clone();
        let path = config_path.to_path_buf();
        let handle = tokio::runtime::Handle::current();
        self.task = Some(handle.spawn(async move {
            let _ = musebridge::serve_with_shutdown(cfg, &path, async move {
                let _ = rx.await;
            })
            .await;
        }));
        self.shutdown = Some(tx);
        self.state = ServerState::Running;
    }

    fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if self.state == ServerState::Running {
            self.state = ServerState::Stopped;
        }
    }

    /// Auto-start when folders exist, unless the user stopped it manually.
    /// Also surfaces a server task that died (e.g. bind already in use).
    fn reconcile(&mut self, config: &Config, config_path: &Path) {
        if let Some(task) = &self.task {
            if task.is_finished() && self.state == ServerState::Running {
                self.state = ServerState::Error(
                    "server stopped — address may already be in use; press s to retry".into(),
                );
                self.task = None;
                self.shutdown = None;
            }
        }
        if self.manual_stop {
            return;
        }
        match self.state {
            ServerState::Stopped | ServerState::WaitingForFolder => {
                if config.canonical_roots().is_empty() {
                    self.state = ServerState::WaitingForFolder;
                } else {
                    self.start(config, config_path);
                }
            }
            _ => {}
        }
    }
}

fn audit_tail(config: &Config, config_path: &Path, max: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(audit_path(config, config_path)) else {
        return vec!["(no activity yet)".to_string()];
    };
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .take(max)
        .map(|l| l.to_string())
        .collect();
    if lines.is_empty() {
        lines.push("(no activity yet)".to_string());
    }
    lines.reverse();
    lines
}

/// Copy via OSC 52 escape sequence: supported by Windows Terminal and most
/// modern terminals, no extra dependency needed.
fn copy_to_clipboard(text: &str) {
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    let mut stdout = std::io::stdout();
    let _ = write!(stdout, "\x1b]52;c;{out}\x07");
    let _ = stdout.flush();
}

pub fn run(config: Config, config_path: PathBuf, first_run: bool) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let result = event_loop(&mut terminal, config, &config_path, first_run);
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    mut config: Config,
    config_path: &Path,
    first_run: bool,
) -> Result<()> {
    let state_path = state_path_for(config_path);
    let mut server = Server::new();
    let mut mode = Mode::Normal;
    let mut input = String::new();
    let mut selected = 0usize;
    let mut message = if first_run {
        "Welcome! Config created next to the app. Press a to add a folder your Muse may read."
            .to_string()
    } else {
        String::new()
    };

    loop {
        server.reconcile(&config, config_path);
        let paused = config.paused || load_shared_state(&state_path).paused;
        let activity = audit_tail(&config, config_path, 10);
        if selected >= config.allowed_roots.len() && selected > 0 {
            selected = config.allowed_roots.len() - 1;
        }

        terminal.draw(|frame| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Length(13),
                    Constraint::Min(4),
                    Constraint::Length(4),
                ])
                .split(frame.area());

            let server_span = match &server.state {
                ServerState::Running => Span::styled(
                    format!("● listening on http://{}", config.bind),
                    Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
                ),
                ServerState::WaitingForFolder => Span::styled(
                    "○ waiting — add a folder (a) to start the server",
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ),
                ServerState::Stopped => Span::styled(
                    "○ server stopped (s to start)",
                    Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD),
                ),
                ServerState::Error(e) => Span::styled(
                    format!("● {e}"),
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                ),
            };
            let access_span = if paused {
                Span::styled(
                    "  PAUSED",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("  read-only", Style::default().fg(Color::DarkGray))
            };
            let title = Paragraph::new(Line::from(vec![
                Span::styled(
                    " MuseBridge ",
                    Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("v{}  ", env!("CARGO_PKG_VERSION"))),
                server_span,
                access_span,
            ]))
            .block(Block::default().borders(Borders::ALL));
            frame.render_widget(title, chunks[0]);

            let mut lines: Vec<Line> = Vec::new();
            if config.allowed_roots.is_empty() {
                lines.push(Line::from(Span::styled(
                    "Setup: press a and paste a folder path your Muse may read.",
                    Style::default().fg(Color::Yellow),
                )));
            }
            lines.push(Line::from(vec![
                Span::raw("Token (give this to your Muse): "),
                Span::styled(
                    config.token.clone(),
                    Style::default().fg(Color::Cyan),
                ),
            ]));
            lines.push(Line::from(format!(
                "Listen address: {}   (b to change; for Tailscale use this PC's 100.x address)",
                config.bind
            )));
            if is_unspecified_bind(&config.bind) {
                lines.push(Line::from(Span::styled(
                    "WARNING: 0.0.0.0 exposes MuseBridge to your whole LAN. Use 127.0.0.1 or your Tailscale 100.x address.",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )));
            }
            lines.push(Line::from("Allowed folders (↑/↓ select):"));
            if config.allowed_roots.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  (none yet)",
                    Style::default().fg(Color::Yellow),
                )));
            } else {
                for (i, r) in config.allowed_roots.iter().enumerate() {
                    let marker = if i == selected { "› " } else { "  " };
                    let style = if i == selected {
                        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                    lines.push(Line::from(Span::styled(
                        format!("{marker}{}", r.display()),
                        style,
                    )));
                }
            }
            if !message.is_empty() {
                lines.push(Line::from(Span::styled(
                    message.clone(),
                    Style::default().fg(Color::Yellow),
                )));
            }
            let panel = Paragraph::new(lines)
                .block(Block::default().borders(Borders::ALL).title(" Setup "))
                .wrap(Wrap { trim: false });
            frame.render_widget(panel, chunks[1]);

            let items: Vec<ListItem> = activity.iter().map(|l| ListItem::new(l.clone())).collect();
            let list = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Recent activity (audit log) "),
            );
            frame.render_widget(list, chunks[2]);

            let footer_text = match mode {
                Mode::AddFolder => format!(" Add folder path, Enter to save, Esc to cancel:\n > {input}"),
                Mode::EditBind => format!(" Listen address IP:port, Enter to save, Esc to cancel:\n > {input}"),
                Mode::ConfirmRemove => {
                    " Remove the selected folder?  y = yes, any other key = no".to_string()
                }
                Mode::ConfirmNewToken => {
                    " Generate a NEW token? Your Muse will need the new one.  y = yes, any other key = no"
                        .to_string()
                }
                Mode::Normal => {
                    " a add folder   d remove   b address   c copy token   t new token\n s start/stop server   p pause/resume   q quit"
                        .to_string()
                }
            };
            let footer = Paragraph::new(footer_text)
                .style(Style::default().fg(Color::DarkGray))
                .block(Block::default().borders(Borders::ALL))
                .wrap(Wrap { trim: false });
            frame.render_widget(footer, chunks[3]);
        })?;

        if !event::poll(Duration::from_millis(400))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            break;
        }

        match mode {
            Mode::AddFolder | Mode::EditBind => match key.code {
                KeyCode::Esc => {
                    mode = Mode::Normal;
                    input.clear();
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Enter => {
                    let value = input.trim().to_string();
                    let result = if mode == Mode::AddFolder {
                        config.add_root(&value).map(|r| {
                            selected = config.allowed_roots.len() - 1;
                            format!("Folder added: {}", r.display())
                        })
                    } else {
                        config
                            .set_bind(&value)
                            .map(|a| format!("Listen address set to {a}"))
                    };
                    match result {
                        Ok(msg) => match config.save(config_path) {
                            Ok(()) => {
                                message = msg;
                                // Apply new folder/bind/token immediately.
                                server.manual_stop = false;
                                server.stop();
                                server.state = ServerState::Stopped;
                            }
                            Err(e) => message = format!("Could not save config: {e:#}"),
                        },
                        Err(e) => message = format!("{e:#}"),
                    }
                    mode = Mode::Normal;
                    input.clear();
                }
                KeyCode::Char(c) => input.push(c),
                _ => {}
            },
            Mode::ConfirmRemove => {
                if key.code == KeyCode::Char('y') {
                    if let Some(removed) = config.remove_root(selected) {
                        match config.save(config_path) {
                            Ok(()) => {
                                message = format!("Folder removed: {}", removed.display());
                                server.stop();
                                server.state = ServerState::Stopped;
                            }
                            Err(e) => message = format!("Could not save config: {e:#}"),
                        }
                    }
                }
                mode = Mode::Normal;
            }
            Mode::ConfirmNewToken => {
                if key.code == KeyCode::Char('y') {
                    config.regenerate_token();
                    match config.save(config_path) {
                        Ok(()) => {
                            message =
                                "New token generated — copy it with c and give it to your Muse."
                                    .into();
                            server.stop();
                            server.state = ServerState::Stopped;
                        }
                        Err(e) => message = format!("Could not save config: {e:#}"),
                    }
                }
                mode = Mode::Normal;
            }
            Mode::Normal => match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Up => selected = selected.saturating_sub(1),
                KeyCode::Down => {
                    if selected + 1 < config.allowed_roots.len() {
                        selected += 1;
                    }
                }
                KeyCode::Char('a') => {
                    mode = Mode::AddFolder;
                    input.clear();
                }
                KeyCode::Char('b') => {
                    mode = Mode::EditBind;
                    input = config.bind.clone();
                }
                KeyCode::Char('d') | KeyCode::Delete => {
                    if !config.allowed_roots.is_empty() {
                        mode = Mode::ConfirmRemove;
                    }
                }
                KeyCode::Char('c') => {
                    copy_to_clipboard(&config.token);
                    message =
                        "Token copied (if your terminal supports it). It is also shown above."
                            .into();
                }
                KeyCode::Char('t') => mode = Mode::ConfirmNewToken,
                KeyCode::Char('p') => {
                    let mut state = load_shared_state(&state_path);
                    state.paused = !state.paused;
                    let _ = save_shared_state(&state_path, &state);
                    message = if state.paused {
                        "Access paused.".into()
                    } else {
                        "Access resumed.".into()
                    };
                }
                KeyCode::Char('s') => {
                    if server.state == ServerState::Running {
                        server.manual_stop = true;
                        server.stop();
                        message = "Server stopped.".into();
                    } else {
                        server.manual_stop = false;
                        server.state = ServerState::Stopped;
                        server.reconcile(&config, config_path);
                        message = match &server.state {
                            ServerState::Running => "Server started.".into(),
                            ServerState::WaitingForFolder => {
                                "Add a folder first (a), then the server starts.".into()
                            }
                            _ => String::new(),
                        };
                    }
                }
                _ => {}
            },
        }
    }
    server.stop();
    Ok(())
}
