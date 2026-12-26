//! Velopack updates from GitHub Releases. Check on startup, show the
//! user, and only download/restart when they press the button. When the
//! app is not installed via Velopack (portable zip), checking fails
//! quietly and the portable copy simply does not self-update.

use std::sync::mpsc;

pub enum UpdateEvent {
    Available(String),
    UpToDate,
    Failed(#[allow(dead_code)] String),
}

const REPO_URL: &str = "https://github.com/Sniper865/Muse-Codex";

fn manager() -> Result<velopack::UpdateManager, String> {
    let source = velopack::sources::GithubSource::new(REPO_URL, None, false);
    velopack::UpdateManager::new(source, None, None).map_err(|e| e.to_string())
}

pub fn check_in_background() -> mpsc::Receiver<UpdateEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let event = match manager().and_then(|um| um.check_for_updates().map_err(|e| e.to_string()))
        {
            Ok(velopack::UpdateCheck::UpdateAvailable(info)) => {
                UpdateEvent::Available(info.TargetFullRelease.Version.clone())
            }
            Ok(_) => UpdateEvent::UpToDate,
            Err(e) => UpdateEvent::Failed(e),
        };
        let _ = tx.send(event);
    });
    rx
}

/// Download the update and restart into it. Called only from the
/// explicit "Update now" button; never silently.
pub fn download_and_restart() -> Result<(), String> {
    let um = manager()?;
    match um.check_for_updates().map_err(|e| e.to_string())? {
        velopack::UpdateCheck::UpdateAvailable(info) => {
            um.download_updates(&info, None)
                .map_err(|e| e.to_string())?;
            um.apply_updates_and_restart(&*info)
                .map_err(|e| e.to_string())
        }
        _ => Err("No update available anymore.".into()),
    }
}
