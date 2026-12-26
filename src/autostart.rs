//! Start with Windows (v0.6): a per-user `HKCU\...\Run` entry, no
//! admin rights needed. Written with the `reg.exe` Windows already
//! ships, so no new dependency. The entry points at the current exe
//! (re-applied on every launch while enabled, so Velopack updates
//! that move the exe never leave a stale path), with `--minimized`
//! when the user asked to open minimized to the taskbar. There is no
//! tray icon: eframe/egui has no tray support, and a minimized
//! taskbar window keeps the connection state one click away.

use std::path::Path;

pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "MuseCodex";

/// The command line stored in the Run entry.
pub fn run_command(exe: &Path, minimized: bool) -> String {
    if minimized {
        format!("\"{}\" --minimized", exe.display())
    } else {
        format!("\"{}\"", exe.display())
    }
}

/// Arguments for `reg.exe` to create or remove the entry.
pub fn reg_args(enabled: bool, exe: &Path, minimized: bool) -> Vec<String> {
    if enabled {
        vec![
            "add".into(),
            RUN_KEY.into(),
            "/v".into(),
            VALUE_NAME.into(),
            "/t".into(),
            "REG_SZ".into(),
            "/d".into(),
            run_command(exe, minimized),
            "/f".into(),
        ]
    } else {
        vec![
            "delete".into(),
            RUN_KEY.into(),
            "/v".into(),
            VALUE_NAME.into(),
            "/f".into(),
        ]
    }
}

/// Create or remove the Run entry. On non-Windows this is a no-op
/// error so the GUI can say the setting is Windows-only.
pub fn apply(enabled: bool, minimized: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Could not find the Muse Codex executable: {e}"))?;
        let mut cmd = std::process::Command::new("reg.exe");
        cmd.args(reg_args(enabled, &exe, minimized));
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("Could not run reg.exe: {e}"))?;
        if out.status.success() {
            Ok(())
        } else if !enabled {
            // Deleting an entry that is not there is fine.
            Ok(())
        } else {
            Err(format!(
                "Windows refused the startup entry: {} {}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, minimized);
        Err("Start with Windows is only available on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn run_entry_command_and_reg_args() {
        let exe = PathBuf::from(r"C:\Users\danie\AppData\Local\MuseCodex\current\musecodex.exe");
        assert_eq!(
            run_command(&exe, true),
            r#""C:\Users\danie\AppData\Local\MuseCodex\current\musecodex.exe" --minimized"#
        );
        assert_eq!(
            run_command(&exe, false),
            r#""C:\Users\danie\AppData\Local\MuseCodex\current\musecodex.exe""#
        );
        let add = reg_args(true, &exe, true);
        assert_eq!(add[0], "add");
        assert!(add.iter().any(|a| a == RUN_KEY));
        assert!(add.iter().any(|a| a.contains("--minimized")));
        let delete = reg_args(false, &exe, false);
        assert_eq!(delete[0], "delete");
        assert!(delete.iter().any(|a| a == VALUE_NAME));
    }
}
