//! Terminal UI: status panel, allowed folders, recent audit activity.
//! Keys: `q` quit, `p` pause/resume access, `r` refresh.

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use musebridge::{load_shared_state, save_shared_state, state_path_for, Config};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Wrap},
    Terminal,
};
use std::{io::Stdout, path::Path, time::Duration};

fn audit_tail(config: &Config, max: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(&config.audit_log) else {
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

pub fn run(config: &Config, config_path: &Path) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let result = event_loop(&mut terminal, config, config_path);
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    config: &Config,
    config_path: &Path,
) -> Result<()> {
    let state_path = state_path_for(config_path);
    loop {
        let paused = config.paused || load_shared_state(&state_path).paused;
        let roots = config.canonical_roots();
        let activity = audit_tail(config, 12);

        terminal.draw(|frame| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Length(6),
                    Constraint::Min(5),
                    Constraint::Length(3),
                ])
                .split(frame.area());

            let title = Paragraph::new(Line::from(vec![
                Span::styled(
                    " MuseBridge ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!(
                    "v{} · read-only bridge for your Muse",
                    env!("CARGO_PKG_VERSION")
                )),
            ]))
            .block(Block::default().borders(Borders::ALL));
            frame.render_widget(title, chunks[0]);

            let state_label = if paused {
                Span::styled(
                    "PAUSED — access blocked",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(
                    "ACTIVE — read-only",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )
            };
            let mut status_lines = vec![
                Line::from(vec![Span::raw("State:  "), state_label]),
                Line::from(format!("Listen: http://{}", config.bind)),
                Line::from("Allowed folders:"),
            ];
            if roots.is_empty() {
                status_lines.push(Line::from(Span::styled(
                    "  (none — edit allowed_roots in your config)",
                    Style::default().fg(Color::Yellow),
                )));
            } else {
                for r in &roots {
                    status_lines.push(Line::from(format!("  {}", r.display())));
                }
            }
            let status = Paragraph::new(status_lines)
                .block(Block::default().borders(Borders::ALL).title(" Status "))
                .wrap(Wrap { trim: false });
            frame.render_widget(status, chunks[1]);

            let items: Vec<ListItem> = activity.iter().map(|l| ListItem::new(l.clone())).collect();
            let list = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Recent activity (audit log) "),
            );
            frame.render_widget(list, chunks[2]);

            let help = Paragraph::new(" q quit   p pause/resume access   r refresh ")
                .style(Style::default().fg(Color::DarkGray))
                .block(Block::default().borders(Borders::ALL));
            frame.render_widget(help, chunks[3]);
        })?;

        if event::poll(Duration::from_millis(500))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Char('p') => {
                        let mut state = load_shared_state(&state_path);
                        state.paused = !state.paused;
                        let _ = save_shared_state(&state_path, &state);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
