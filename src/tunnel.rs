//! Built-in outbound tunnel (Cloudflare Quick Tunnel) so a Muse can reach
//! this PC without Tailscale and without opening any port.
//!
//! Why download-on-first-use instead of bundling: the official
//! `cloudflared-windows-amd64.exe` is ~54 MB, which would bloat every
//! release zip. Instead the app downloads that exact official binary once,
//! from Cloudflare's GitHub releases, and verifies it against the SHA-256
//! pinned below (the checksum Cloudflare publishes for that release)
//! before it is ever executed. A mismatch deletes the file and fails.
//! cloudflared is Apache-2.0; see THIRD-PARTY-NOTICES.md.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const CLOUDFLARED_VERSION: &str = "2026.12.2";
pub const CLOUDFLARED_URL: &str = "https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-windows-amd64.exe";
/// SHA-256 published by Cloudflare for cloudflared-windows-amd64.exe
/// v2026.12.2, re-verified against the downloaded file at build time.
pub const CLOUDFLARED_SHA256: &str =
    "6957105acaf646bd45a85f651057bde93738a7124dc41d6324f8abfe530a7264";

pub fn cloudflared_path(dir: &Path) -> PathBuf {
    dir.join("cloudflared.exe")
}

pub fn sha256_hex(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub fn verify_cloudflared(path: &Path) -> Result<()> {
    let actual = sha256_hex(path)?;
    if actual != CLOUDFLARED_SHA256 {
        anyhow::bail!(
            "cloudflared checksum mismatch (expected {CLOUDFLARED_SHA256}, got {actual}); refusing to run it"
        );
    }
    Ok(())
}

/// Make sure the pinned official cloudflared exists in `dir`, downloading
/// and checksum-verifying it on first use. Returns its path.
pub fn ensure_cloudflared(dir: &Path) -> Result<PathBuf> {
    let dest = cloudflared_path(dir);
    if dest.exists() && verify_cloudflared(&dest).is_ok() {
        return Ok(dest);
    }
    let tmp = dir.join("cloudflared.exe.download");
    let _ = std::fs::remove_file(&tmp);
    download(CLOUDFLARED_URL, &tmp)
        .context("could not download cloudflared from Cloudflare's official GitHub release")?;
    if let Err(e) = verify_cloudflared(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let _ = std::fs::remove_file(&dest);
    std::fs::rename(&tmp, &dest).context("could not place cloudflared.exe next to the app")?;
    Ok(dest)
}

fn download(url: &str, dest: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        // Windows ships PowerShell; using it avoids bundling an HTTP/TLS
        // stack just for this one pinned download. The file is verified
        // against the pinned SHA-256 before it runs, so the transport
        // cannot smuggle a different binary in.
        let script = format!(
            "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri '{url}' -OutFile '{}' -UseBasicParsing",
            dest.display()
        );
        let status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .context("could not start PowerShell to download cloudflared")?;
        if !status.success() {
            anyhow::bail!("download failed (PowerShell exit {status})");
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let status = std::process::Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(dest)
            .arg(url)
            .status()
            .context("could not start curl to download cloudflared")?;
        if !status.success() {
            anyhow::bail!("download failed (curl exit {status})");
        }
        Ok(())
    }
}

/// Extract the https://<random>.trycloudflare.com URL from a cloudflared
/// log line, if present.
pub fn parse_tunnel_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '|' || c == '"')
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches('/');
    // cloudflared also logs api.trycloudflare.com / login.trycloudflare.com;
    // only the random tunnel hostname counts.
    if url.ends_with(".trycloudflare.com")
        && !url.starts_with("https://api.")
        && !url.starts_with("https://login.")
    {
        Some(url.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trycloudflare_url_from_log_banner() {
        let line = "INF |  https://seasonal-deck-organisms-sf.trycloudflare.com  |";
        assert_eq!(
            parse_tunnel_url(line).as_deref(),
            Some("https://seasonal-deck-organisms-sf.trycloudflare.com")
        );
        assert_eq!(parse_tunnel_url("INF Requesting new quick Tunnel"), None);
        assert_eq!(parse_tunnel_url("see https://example.com/x"), None);
        assert_eq!(
            parse_tunnel_url("Post \"https://api.trycloudflare.com/tunnel\""),
            None
        );
    }

    #[test]
    fn sha256_of_known_content() {
        let dir = std::env::temp_dir().join(format!("musecodex-sha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("abc.txt");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(
            sha256_hex(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(verify_cloudflared(&file).is_err());
    }
}
