mod tui;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use musebridge::{
    generate_token, load_shared_state, state_path_for, Config, DEFAULT_BIND, DEFAULT_MAX_READ_BYTES,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "musebridge",
    version,
    about = "Secure read-only bridge so your personal Muse can reach folders on your own PC over your private Tailscale network."
)]
struct Cli {
    /// Path to the config file
    #[arg(long, global = true, default_value = "musebridge.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a config file with a fresh random token
    Init {
        /// Overwrite an existing config file
        #[arg(long)]
        force: bool,
    },
    /// Start the HTTP server (read-only)
    Serve,
    /// Open the terminal UI (status, activity, pause/resume)
    Tui,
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
    let token = generate_token();
    let text = format!(
        r#"# MuseBridge configuration
# Docs: https://github.com/Sniper865/Muse-Bridge

# Listen address. Keep 127.0.0.1 for local testing.
# For Tailscale, set this to this machine's 100.x tailnet address.
# Never use 0.0.0.0: that would expose the bridge to your whole LAN.
bind = "{DEFAULT_BIND}"

# Bearer token. Your Muse sends it as: Authorization: Bearer <token>
# Treat it like a password. Rotate it by running `musebridge init --force`.
token = "{token}"

# The ONLY folders MuseBridge may read. Use absolute paths.
# Example (Windows): allowed_roots = ["C:\\Users\\you\\Documents"]
# Example (Linux):   allowed_roots = ["/home/you/Documents"]
allowed_roots = []

# Maximum size of a single file read, in bytes (default 1 MiB).
max_read_bytes = {DEFAULT_MAX_READ_BYTES}

# Set to true to block all list/read requests.
paused = false

# Append-only audit log (JSON lines). Never contains tokens or file contents.
audit_log = "musebridge-audit.jsonl"
"#
    );
    std::fs::write(config_path, text)
        .with_context(|| format!("cannot write {}", config_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(config_path, std::fs::Permissions::from_mode(0o600));
    }
    println!("Created {}", config_path.display());
    println!("Next steps:");
    println!("  1. Edit allowed_roots and add the folders your Muse may read.");
    println!("  2. For Tailscale, set bind to this machine's 100.x address.");
    println!("  3. Run: musebridge serve   (and musebridge tui in another terminal)");
    println!("Your token is inside the config file. Keep it private.");
    Ok(())
}

fn cmd_status(config_path: &std::path::Path) -> Result<()> {
    let config = Config::load(config_path)?;
    let shared = load_shared_state(&state_path_for(config_path));
    println!("musebridge {}", env!("CARGO_PKG_VERSION"));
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

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Init { force } => cmd_init(&cli.config, force),
        Command::Status => cmd_status(&cli.config),
        Command::Serve => {
            let config = Config::load(&cli.config)?;
            musebridge::serve(config, &cli.config).await
        }
        Command::Tui => {
            let config = Config::load(&cli.config)?;
            tui::run(&config, &cli.config)
        }
    }
}
