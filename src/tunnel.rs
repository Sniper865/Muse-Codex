//! Built-in outbound tunnel via localhost.run over SSH, so a Muse can
//! reach this PC without Tailscale and without opening any port.
//!
//! Why SSH: Windows 10/11 already ship the OpenSSH client
//! (`C:\Windows\System32\OpenSSH\ssh.exe`), so there is nothing to
//! download or bundle. localhost.run's documented free tier needs no
//! account: `ssh -R 80:127.0.0.1:<port> nokey@localhost.run` prints a
//! temporary public https address (free domains rotate and bandwidth is
//! shared, per their docs). We ask for `--output json` so the address is
//! machine-readable.
//!
//! This replaced the Cloudflare Quick Tunnel in v0.2.2: trycloudflare.com
//! is heavily abused for malware C2, and Cloudflare's bot management
//! answered 403 "Your request was blocked" to requests coming from
//! datacenter/proxy IPs — exactly where a Muse runs — before they ever
//! reached the PC.
//!
//! Host-key checking: `StrictHostKeyChecking=accept-new` with a dedicated
//! known-hosts file next to the config. The first connection trusts the
//! key localhost.run presents (TOFU, like a first manual ssh), and every
//! later connection verifies against that pinned key; a changed key
//! fails instead of silently connecting to an impostor.
//!
//! Isolation from the user's own SSH setup (v0.2.3): `-F none` tells
//! OpenSSH to read no configuration files at all, neither the user's
//! `~/.ssh/config` nor the system-wide one. Without it, a user config
//! with loose permissions kills the tunnel before it starts ("Bad owner
//! or permissions on .../.ssh/config"), even though the tunnel needs
//! nothing from that file. `GlobalKnownHostsFile=none` and
//! `IdentityAgent=none` close the other doors to the user's SSH files
//! and agent; the only SSH state the tunnel touches is its own
//! known-hosts file. Everything the tunnel needs is passed explicitly
//! on the command line, so `nokey@localhost.run` is unaffected.

use std::path::{Path, PathBuf};

/// Dedicated known-hosts file, next to the config, so Muse Codex never
/// touches the user's own `~/.ssh/known_hosts`.
pub fn known_hosts_path(dir: &Path) -> PathBuf {
    dir.join("musecodex-known_hosts")
}

/// Locate the OpenSSH client. On Windows prefer the system copy Windows
/// ships; fall back to `ssh.exe`/`ssh` on PATH. Returns None when no
/// client exists so the GUI can say so clearly.
pub fn find_ssh() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(root) = std::env::var("SystemRoot") {
            let system = PathBuf::from(root)
                .join("System32")
                .join("OpenSSH")
                .join("ssh.exe");
            if system.exists() {
                return Some(system);
            }
        }
    }
    let exe = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(exe))
        .find(|candidate| candidate.exists())
}

/// Arguments for the tunnel ssh process. Kept separate so tests can pin
/// the security-relevant options.
pub fn ssh_args(port: u16, known_hosts: &Path) -> Vec<String> {
    vec![
        "-F".into(),
        "none".into(), // read no config files: not ~/.ssh/config, not the system one
        "-T".into(),   // no pseudo-terminal; we only read its output
        "-o".into(),
        "StrictHostKeyChecking=accept-new".into(),
        "-o".into(),
        format!("UserKnownHostsFile={}", known_hosts.display()),
        "-o".into(),
        "GlobalKnownHostsFile=none".into(), // only our own known-hosts file
        "-o".into(),
        "BatchMode=yes".into(), // never prompt; fail instead of hanging
        "-o".into(),
        "ExitOnForwardFailure=yes".into(),
        "-o".into(),
        "ConnectTimeout=15".into(),
        "-o".into(),
        "ServerAliveInterval=60".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        // Offer no identity files: `nokey` needs none, and the user's own
        // keys must not be presented to a third-party tunnel service.
        // IdentityAgent=none also keeps the user's ssh-agent out of it.
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "IdentityAgent=none".into(),
        "-R".into(),
        format!("80:127.0.0.1:{port}"),
        "nokey@localhost.run".into(),
        "--".into(),
        "--output".into(),
        "json".into(),
    ]
}

/// Is this hostname a localhost.run tunnel address (as opposed to their
/// own site, admin portal or docs)?
fn is_tunnel_host(host: &str) -> bool {
    if host.ends_with(".lhr.life") {
        return true;
    }
    host.ends_with(".localhost.run")
        && !matches!(
            host,
            "admin.localhost.run" | "docs.localhost.run" | "www.localhost.run"
        )
}

fn valid_tunnel_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    if is_tunnel_host(host) {
        Some(format!("https://{host}"))
    } else {
        None
    }
}

/// Extract the public https tunnel address from one line of ssh output.
/// With `--output json` localhost.run prints JSON events carrying the
/// address; fall back to scanning plain text in case that ever changes.
pub fn parse_tunnel_url(line: &str) -> Option<String> {
    let line = line.trim();
    if line.starts_with('{') {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            for key in ["address", "url"] {
                if let Some(url) = value.get(key).and_then(|v| v.as_str()) {
                    if let Some(valid) = valid_tunnel_url(url.trim()) {
                        return Some(valid);
                    }
                }
            }
        }
    }
    let mut rest = line;
    while let Some(start) = rest.find("https://") {
        let candidate = &rest[start..];
        let end = candidate
            .find(|c: char| c.is_whitespace() || c == '"' || c == ',' || c == '\'')
            .unwrap_or(candidate.len());
        if let Some(valid) = valid_tunnel_url(candidate[..end].trim_end_matches('/')) {
            return Some(valid);
        }
        rest = &candidate[end.max(8)..];
    }
    None
}

/// A plain-language hint for recognisable ssh failures, shown under the
/// raw last line so the user is not left decoding OpenSSH. Returns None
/// when the line is not one we know how to explain.
pub fn error_hint(line: &str) -> Option<&'static str> {
    let line = line.to_ascii_lowercase();
    if line.contains("bad owner or permissions") || line.contains("bad permissions") {
        // Should be impossible since v0.2.3 (-F none), but if some other
        // SSH file still trips it, say whose problem it is not.
        Some("An SSH file on this PC has permissions OpenSSH rejects. Muse Codex does not need it; updating Muse Codex should avoid it entirely.")
    } else if line.contains("host key verification failed")
        || line.contains("remote host identification has changed")
    {
        Some("localhost.run presented a different host key than the one pinned on first connect. If you did not expect that, do not retry blindly; deleting musecodex-known_hosts next to the app resets the pin.")
    } else if line.contains("could not resolve hostname")
        || line.contains("name or service not known")
    {
        Some("This PC could not resolve localhost.run. Check the internet connection and DNS, then try again.")
    } else if line.contains("connection timed out")
        || line.contains("connection refused")
        || line.contains("network is unreachable")
        || line.contains("connection reset")
    {
        Some("The connection to localhost.run did not get through. A firewall, antivirus or network filter may be blocking outbound SSH (port 22).")
    } else if line.contains("permission denied") {
        Some("localhost.run refused the anonymous login. The free tunnel service may be down or rate-limiting; wait a bit and try again.")
    } else if line.contains("remote port forwarding failed") || line.contains("forwarding failed") {
        Some("localhost.run accepted the connection but refused the tunnel. The free service may be full; wait a bit and try again.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_address_event() {
        let line = r#"{"event":"tcpip-forward","address":"https://a1b2c3.lhr.life","port":80}"#;
        assert_eq!(
            parse_tunnel_url(line).as_deref(),
            Some("https://a1b2c3.lhr.life")
        );
        let line = r#"{"address": "https://xyz-123.localhost.run"}"#;
        assert_eq!(
            parse_tunnel_url(line).as_deref(),
            Some("https://xyz-123.localhost.run")
        );
    }

    #[test]
    fn parses_text_banner_and_rejects_non_tunnel_hosts() {
        let line = "a1b2c3.lhr.life tunneled with tls termination, https://a1b2c3.lhr.life";
        assert_eq!(
            parse_tunnel_url(line).as_deref(),
            Some("https://a1b2c3.lhr.life")
        );
        assert_eq!(parse_tunnel_url("Welcome to localhost.run!"), None);
        assert_eq!(
            parse_tunnel_url("To manage domains go to https://admin.localhost.run/"),
            None
        );
        assert_eq!(parse_tunnel_url("see https://localhost.run/docs/"), None);
        assert_eq!(
            parse_tunnel_url("old https://x.trycloudflare.com address"),
            None
        );
    }

    #[test]
    fn ssh_args_are_non_interactive_and_pinned() {
        let args = ssh_args(8765, Path::new("C:\\app\\musecodex-known_hosts"));
        let joined = args.join(" ");
        assert!(joined.contains("StrictHostKeyChecking=accept-new"));
        assert!(joined.contains("UserKnownHostsFile=C:\\app\\musecodex-known_hosts"));
        assert!(joined.contains("BatchMode=yes"));
        assert!(joined.contains("ExitOnForwardFailure=yes"));
        assert!(joined.contains("-R 80:127.0.0.1:8765"));
        assert!(joined.contains("nokey@localhost.run"));
        assert!(joined.ends_with("--output json"));
        assert!(!joined.contains("StrictHostKeyChecking=no"));
        // v0.2.3: fully isolated from the user's own SSH setup, so a
        // ~/.ssh/config with loose permissions cannot kill the tunnel.
        assert!(joined.starts_with("-F none "));
        assert!(joined.contains("GlobalKnownHostsFile=none"));
        assert!(joined.contains("IdentityAgent=none"));
        assert!(joined.contains("IdentitiesOnly=yes"));
    }

    #[test]
    fn error_hints_cover_known_ssh_failures() {
        assert!(error_hint("Bad owner or permissions on C:\\Users\\danie/.ssh/config").is_some());
        assert!(error_hint("Host key verification failed.").is_some());
        assert!(error_hint("ssh: Could not resolve hostname localhost.run").is_some());
        assert!(
            error_hint("connect to host localhost.run port 22: Connection timed out").is_some()
        );
        assert!(error_hint("Permission denied (publickey).").is_some());
        assert!(error_hint("Error: remote port forwarding failed for listen port 80").is_some());
        assert_eq!(error_hint("something entirely new"), None);
    }
}
