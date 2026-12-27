// GUI subsystem on Windows: double-clicking opens the window with no
// console behind it. When subcommands are used from a terminal we
// re-attach to the parent console so their output is still visible.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg_attr(not(windows), allow(dead_code))]
mod autostart;
mod gui;
mod notify;
mod tailscale;
mod tunnel;
mod update;

use anyhow::Result;
use clap::{Parser, Subcommand};
use musecodex::{default_config_path, ensure_config, load_shared_state, state_path_for, Config};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "musecodex",
    version,
    about = "Secure bridge with editor, projects and write-with-approval so your personal Muse can reach folders on your own PC over your private Tailscale network."
)]
struct Cli {
    /// Path to the config file (default: %AppData%\\MuseCodex\\musecodex.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Open minimized to the taskbar (used by Start with Windows)
    #[arg(long, global = true)]
    minimized: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Create a config file with a fresh random token
    Init {
        /// Overwrite an existing config file
        #[arg(long)]
        force: bool,
    },
    /// Start the HTTP server
    Serve,
    /// Open the desktop GUI (same as running with no arguments)
    Gui,
    /// Print configuration status without starting anything
    Status,
}

fn cmd_init(config_path: &std::path::Path, force: bool) -> Result<()> {
    if config_path.exists() && !force {
        anyhow::bail!(
            "{} already exists (use --force to overwrite)",
            config_path.display()
        );
    }
    let cfg = Config::new_default();
    cfg.save(config_path)?;
    println!("Created {}", config_path.display());
    println!("Just open musecodex with no arguments: setup happens in the interface.");
    Ok(())
}

fn cmd_status(config_path: &std::path::Path) -> Result<()> {
    let config = Config::load(config_path)?;
    let shared = load_shared_state(&state_path_for(config_path));
    println!("musecodex {}", env!("CARGO_PKG_VERSION"));
    println!("config:        {}", config_path.display());
    println!("bind:          {}", config.bind);
    println!("paused:        {}", config.paused || shared.paused);
    println!("max_read:      {} bytes", config.max_read_bytes);
    println!("audit log:     {}", config.audit_log.display());
    let roots = config.canonical_roots();
    if roots.is_empty() {
        println!("allowed roots: (none existing — check allowed_roots)");
    } else {
        println!("allowed roots:");
        for r in roots {
            println!("  {}", r.display());
        }
    }
    Ok(())
}

/// Single instance (v0.6.5): a second double-click used to open a
/// second window whose server fought the first one for the port.
/// A named mutex makes the second launch exit quietly; the first
/// window keeps serving. The handle is leaked on purpose: it must
/// live as long as the process.
#[cfg(windows)]
fn acquire_single_instance() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "Local\\MuseCodex.SingleInstance"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return true; // Cannot tell: do not block the app.
        }
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

#[cfg(not(windows))]
fn acquire_single_instance() -> bool {
    true
}

#[cfg(windows)]
fn attach_parent_console() {
    // ATTACH_PARENT_PROCESS = -1. Ignore failure (e.g. double-click).
    unsafe {
        let _ = windows_sys::Win32::System::Console::AttachConsole(u32::MAX);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Velopack first: during install/update/uninstall it re-launches
    // this exe with special arguments and exits from inside run().
    velopack::VelopackApp::build().run();
    #[cfg(windows)]
    if std::env::args().len() > 1 {
        attach_parent_console();
    }
    let cli = Cli::parse();
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);
    match cli.command {
        // Double-clicking the executable: create the config next to it on
        // first run, then open the GUI. The server auto-starts once a
        // folder is authorized. No terminal commands needed.
        None => {
            if !acquire_single_instance() {
                return Ok(());
            }
            let (config, first_run) = ensure_config(&config_path)?;
            gui::run(config, config_path, first_run, cli.minimized)
        }
        Some(Command::Init { force }) => cmd_init(&config_path, force),
        Some(Command::Status) => cmd_status(&config_path),
        Some(Command::Serve) => {
            let config = Config::load(&config_path)?;
            musecodex::serve(config, &config_path).await
        }
        Some(Command::Gui) => {
            if !acquire_single_instance() {
                return Ok(());
            }
            let (config, first_run) = ensure_config(&config_path)?;
            gui::run(config, config_path, first_run, cli.minimized)
        }
    }
}
