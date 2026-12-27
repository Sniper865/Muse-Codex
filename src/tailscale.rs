//! Tailscale as the primary connection path (v0.3.0).
//!
//! Why: the public localhost.run tunnel could sit in "Connecting…"
//! forever on some networks, and a public address is the wrong default
//! anyway. Tailscale keeps everything inside the user's private tailnet:
//! `tailscale serve --bg --https=<port> http://127.0.0.1:<local>` puts
//! the bridge at `https://<machine>.<tailnet>.ts.net` with a publicly
//! trusted certificate for that MagicDNS name, reachable only from the
//! tailnet. That full MagicDNS name over HTTPS is also the only shape a
//! Muse can use with a token saved in its secure card; a 100.x IP or
//! plain http cannot carry that credential. Never `tailscale funnel`:
//! that would publish the PC to the internet.
//!
//! Not clobbering other serves: before enabling we read
//! `tailscale serve status --json`. Port 443 is used only when it is
//! free or already proxies to this bridge; if another program serves
//! 443 we fall back to 8443, then 10000, then 8444+. Disconnect runs
//! `tailscale serve --https=<port> off` for exactly our port, and only
//! after re-checking that the handler still proxies to this bridge.
//! `tailscale serve reset` is never run: it would wipe every serve on
//! the machine, including ones Muse Codex did not create.
//!
//! Every CLI call runs with a timeout and is killed past it, so the GUI
//! can never sit in "Connecting…" permanently: it lands in a clear
//! state with a next step instead.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DOWNLOAD_URL: &str = "https://tailscale.com/download/windows";
pub const ADMIN_DNS_URL: &str = "https://login.tailscale.com/admin/dns";

/// HTTPS ports to try, in order. 443 gives the clean root address;
/// the rest avoid taking over a serve another program owns.
const HTTPS_PORT_CANDIDATES: [u16; 5] = [443, 8443, 10000, 8444, 8445];

#[derive(Clone, Debug, PartialEq)]
pub enum TsStatus {
    /// tailscale.exe not found anywhere we look.
    NotInstalled,
    /// Installed but signed out / needs login. Carries the auth URL
    /// when the CLI reported one.
    NeedsLogin(Option<String>),
    /// Installed and signed in, but the backend is stopped.
    Stopped,
    /// Running, with the full MagicDNS name (no trailing dot).
    Running { dns_name: String },
    /// Running but no MagicDNS name: MagicDNS is off in the tailnet.
    NoMagicDns,
    /// Anything else, with what the CLI said.
    Error(String),
}

/// Locate tailscale.exe: the default Windows install locations first,
/// then PATH.
pub fn find_tailscale() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(root) = std::env::var(var) {
                let candidate = PathBuf::from(root).join("Tailscale").join("tailscale.exe");
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
        let system = PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe");
        if system.exists() {
            return Some(system);
        }
    }
    let exe = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(exe))
        .find(|candidate| candidate.exists())
}

pub struct CliOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// The consent link `tailscale serve` prints when HTTPS Certificates
/// are not enabled yet, e.g. "HTTPS is not enabled... visit
/// https://login.tailscale.com/admin/dns ...". The CLI then waits
/// instead of failing, so we watch the output while it runs and
/// surface the link at once instead of killing it silently at the
/// timeout (the v0.3.0 bug: 60s of Connecting, no link shown).
pub fn consent_url_in(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let asks_consent = lower.contains("not enabled")
        || lower.contains("enable https")
        || lower.contains("https certificates")
        || (lower.contains("certificate") && lower.contains("enable"));
    if !asks_consent {
        return None;
    }
    extract_https_url(text).or_else(|| Some(ADMIN_DNS_URL.to_string()))
}

/// Run the Tailscale CLI with a hard timeout. Output is drained by
/// reader threads while the process runs (no pipe deadlock, and the
/// HTTPS-consent link can be spotted the moment it is printed). On
/// timeout the process is killed and an error returned, so nothing
/// can hang forever.
fn run_cli(exe: &std::path::Path, args: &[&str], timeout: Duration) -> Result<CliOutput, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not run {}: {e}", exe.display()))?;
    let drain = |stream: Option<Box<dyn Read + Send>>| {
        let buf = Arc::new(Mutex::new(String::new()));
        if let Some(mut stream) = stream {
            let buf = Arc::clone(&buf);
            std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.lock()
                                .unwrap()
                                .push_str(&String::from_utf8_lossy(&chunk[..n]));
                        }
                    }
                }
            });
        }
        buf
    };
    let stdout_buf = drain(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let stderr_buf = drain(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    // Only `serve --bg` can block on the HTTPS consent prompt.
    let watch_consent = args.first() == Some(&"serve") && args.contains(&"--bg");
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if watch_consent {
                    let seen = format!(
                        "{} {}",
                        stdout_buf.lock().unwrap(),
                        stderr_buf.lock().unwrap()
                    );
                    if let Some(url) = consent_url_in(&seen) {
                        let _ = child.kill();
                        let _ = child.wait();
                        // Give the reader threads a beat to flush.
                        std::thread::sleep(Duration::from_millis(50));
                        return Ok(CliOutput {
                            success: false,
                            stdout: stdout_buf.lock().unwrap().clone(),
                            stderr: format!(
                                "{} HTTPS certificates are not enabled yet. Open {url} and enable HTTPS Certificates, then press Connect again.",
                                stderr_buf.lock().unwrap().trim()
                            ),
                        });
                    }
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "Tailscale did not answer in {} seconds (tailscale {}). \
                         Check that Tailscale is running, then try again.",
                        timeout.as_secs(),
                        args.join(" ")
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("Tailscale CLI failed: {e}")),
        }
    };
    // Readers finish when the pipes close; brief grace for the flush.
    std::thread::sleep(Duration::from_millis(50));
    let stdout = stdout_buf.lock().unwrap().clone();
    let stderr = stderr_buf.lock().unwrap().clone();
    Ok(CliOutput {
        success: status.success(),
        stdout,
        stderr,
    })
}

/// Parse `tailscale status --json`. BackendState is one of Running,
/// Stopped, NeedsLogin, NeedsMachineAuth, Starting, NoState; Self.DNSName
/// is the full MagicDNS name with a trailing dot.
pub fn parse_status_json(text: &str) -> TsStatus {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return TsStatus::Error(format!(
            "Tailscale answered something unexpected: {}",
            text.trim().chars().take(200).collect::<String>()
        ));
    };
    let backend = value["BackendState"].as_str().unwrap_or("");
    match backend {
        "Running" => {
            let dns = value["Self"]["DNSName"]
                .as_str()
                .unwrap_or("")
                .trim()
                .trim_end_matches('.')
                .to_string();
            if dns.is_empty() || !dns.contains('.') {
                TsStatus::NoMagicDns
            } else {
                TsStatus::Running { dns_name: dns }
            }
        }
        "NeedsLogin" | "NeedsMachineAuth" | "NoState" => {
            let auth = value["AuthURL"]
                .as_str()
                .map(str::trim)
                .filter(|u| u.starts_with("https://"))
                .map(str::to_string);
            TsStatus::NeedsLogin(auth)
        }
        "Stopped" => TsStatus::Stopped,
        other => TsStatus::Error(format!(
            "Tailscale is in state \"{other}\". Open Tailscale and check it is connected, then try again."
        )),
    }
}

/// Detect install + login + MagicDNS state. Never hangs: 8s timeout.
pub fn detect() -> TsStatus {
    let Some(exe) = find_tailscale() else {
        return TsStatus::NotInstalled;
    };
    match run_cli(&exe, &["status", "--json"], Duration::from_secs(8)) {
        Ok(out) => {
            // `status --json` prints JSON even when signed out; if it
            // failed without JSON, surface its own words.
            if out.stdout.trim_start().starts_with('{') {
                parse_status_json(&out.stdout)
            } else {
                let said = if out.stderr.trim().is_empty() {
                    out.stdout.trim().to_string()
                } else {
                    out.stderr.trim().to_string()
                };
                if said.to_ascii_lowercase().contains("logged out")
                    || said.to_ascii_lowercase().contains("needs login")
                {
                    TsStatus::NeedsLogin(None)
                } else {
                    TsStatus::Error(format!("Tailscale said: {said}"))
                }
            }
        }
        Err(e) => TsStatus::Error(e),
    }
}

/// The proxy target of the root handler on an HTTPS port in
/// `tailscale serve status --json`, if any. Shape:
/// {"TCP":{"443":{"HTTPS":true}},"Web":{"host:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8765"}}}}}
/// Foreground serves nest the same shape under "Foreground".
pub fn serve_handler_proxy(status_json: &str, https_port: u16) -> Option<Option<String>> {
    // Outer None: unparseable, caller must not touch anything.
    // Inner None: port free. Inner Some: proxy target (may be empty for
    // non-proxy handlers like static paths).
    let text = status_json.trim();
    if text.is_empty() || text == "No serve config" || text == "null" || text == "{}" {
        return Some(None);
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    fn find_in(value: &serde_json::Value, https_port: u16) -> Option<Option<String>> {
        let suffix = format!(":{https_port}");
        if let Some(web) = value["Web"].as_object() {
            for (host_port, site) in web {
                if host_port.ends_with(&suffix) {
                    let proxy = site["Handlers"]["/"]["Proxy"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    return Some(Some(proxy));
                }
            }
        }
        if let Some(tcp) = value["TCP"].as_object() {
            if tcp.contains_key(&https_port.to_string()) {
                return Some(Some(String::new()));
            }
        }
        None
    }
    if let Some(found) = find_in(&value, https_port) {
        return Some(found);
    }
    if let Some(foreground) = value["Foreground"].as_object() {
        for (_, session) in foreground {
            if let Some(found) = find_in(session, https_port) {
                return Some(found);
            }
        }
    }
    Some(None)
}

fn is_our_proxy(proxy: &str, local_port: u16) -> bool {
    let p = proxy.trim().trim_end_matches('/');
    p == format!("http://127.0.0.1:{local_port}") || p == format!("http://localhost:{local_port}")
}

/// Pick the HTTPS port to serve on: first candidate that is free or
/// already proxies to this bridge. None when all are taken by others.
pub fn choose_https_port(status_json: &str, local_port: u16) -> Option<Option<u16>> {
    for port in HTTPS_PORT_CANDIDATES {
        match serve_handler_proxy(status_json, port)? {
            None => return Some(Some(port)),
            Some(proxy) if is_our_proxy(&proxy, local_port) => return Some(Some(port)),
            Some(_) => continue,
        }
    }
    Some(None)
}

pub fn serve_url(dns_name: &str, https_port: u16) -> String {
    if https_port == 443 {
        format!("https://{dns_name}")
    } else {
        format!("https://{dns_name}:{https_port}")
    }
}

pub fn extract_https_url(text: &str) -> Option<String> {
    // Prefer the Tailscale admin/login link when several URLs appear.
    let mut first: Option<String> = None;
    let mut rest = text;
    while let Some(start) = rest.find("https://") {
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(tail.len());
        let url = tail[..end].trim_end_matches(['.', ',']).to_string();
        if url.contains("login.tailscale.com") {
            return Some(url);
        }
        if first.is_none() {
            first = Some(url);
        }
        rest = &tail[end.min(tail.len())..];
        if rest.is_empty() {
            break;
        }
    }
    first
}

/// Plain-language hint for recognisable serve failures.
pub fn serve_error_hint(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("https") && (lower.contains("not enabled") || lower.contains("enable")) {
        let url = extract_https_url(text).unwrap_or_else(|| ADMIN_DNS_URL.to_string());
        Some(format!(
            "HTTPS certificates are not enabled for your tailnet yet. Open {url} , enable MagicDNS and HTTPS Certificates, then press Connect again."
        ))
    } else if lower.contains("magicdns") {
        Some(format!(
            "MagicDNS is off for your tailnet. Open {ADMIN_DNS_URL} , turn on MagicDNS and HTTPS Certificates, then press Connect again."
        ))
    } else if lower.contains("access denied") || lower.contains("permission") {
        Some(
            "Tailscale refused the change. Open Tailscale, make sure you are signed in as the owner of this PC, then try again."
                .into(),
        )
    } else if lower.contains("not running") || lower.contains("failed to connect") {
        Some(
            "The Tailscale service is not answering. Open Tailscale and check it is connected, then try again."
                .into(),
        )
    } else {
        None
    }
}

pub struct ServeOn {
    pub url: String,
    pub https_port: u16,
}

/// The bridge itself must answer on loopback before we claim
/// Connected: serve proxying to a dead 127.0.0.1 port is exactly
/// the 502 Dani hit while the UI said Conectado. Retries briefly
/// because the server thread may still be starting.
/// One quick /health probe, no retries: the watchdog's heartbeat.
pub fn bridge_answers_once(local_port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], local_port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(b"GET /health HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = String::new();
    stream.read_to_string(&mut buf).is_ok()
        && (buf.starts_with("HTTP/1.1 200") || buf.starts_with("HTTP/1.0 200"))
}

pub fn bridge_answers(local_port: u16) -> bool {
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        if bridge_answers_once(local_port) {
            return true;
        }
    }
    false
}

/// Watchdog check: is our serve handler still up and still pointing
/// at this bridge? None when the CLI cannot be read (do not act on
/// a guess), Some(false) when it is definitely gone or taken over.
pub fn serve_is_ours(https_port: u16, local_port: u16) -> Option<bool> {
    let exe = find_tailscale()?;
    let status = run_cli(
        &exe,
        &["serve", "status", "--json"],
        Duration::from_secs(10),
    )
    .ok()?;
    match serve_handler_proxy(&status.stdout, https_port) {
        Some(Some(proxy)) => Some(is_our_proxy(&proxy, local_port)),
        Some(None) => Some(false),
        None => None,
    }
}

/// Turn on `tailscale serve` for the bridge. Returns the https MagicDNS
/// address. Errors are full sentences with the next step.
pub fn enable_serve(local_port: u16) -> Result<ServeOn, String> {
    let exe = find_tailscale().ok_or_else(|| {
        format!(
            "Tailscale is not installed on this PC. Download it from {DOWNLOAD_URL} , install it, sign in, then press Connect again."
        )
    })?;
    let dns_name = match detect() {
        TsStatus::Running { dns_name } => dns_name,
        TsStatus::NotInstalled => {
            return Err(format!(
                "Tailscale is not installed on this PC. Download it from {DOWNLOAD_URL} , install it, sign in, then press Connect again."
            ))
        }
        TsStatus::NeedsLogin(auth) => {
            return Err(match auth {
                Some(url) => format!(
                    "Tailscale needs you to sign in. Open {url} , approve this PC, then press Connect again."
                ),
                None => "Tailscale needs you to sign in. Open Tailscale from the system tray, sign in, then press Connect again.".into(),
            })
        }
        TsStatus::Stopped => {
            return Err(
                "Tailscale is installed but stopped. Open Tailscale and connect it, then press Connect again."
                    .into(),
            )
        }
        TsStatus::NoMagicDns => {
            return Err(format!(
                "MagicDNS is off for your tailnet, so this PC has no https name. Open {ADMIN_DNS_URL} , turn on MagicDNS and HTTPS Certificates, then press Connect again."
            ))
        }
        TsStatus::Error(e) => return Err(e),
    };

    let status = run_cli(
        &exe,
        &["serve", "status", "--json"],
        Duration::from_secs(10),
    )?;
    let https_port = match choose_https_port(&status.stdout, local_port) {
        Some(Some(port)) => port,
        Some(None) => {
            return Err(
                "Every HTTPS port Muse Codex can use (443, 8443, 10000, 8444, 8445) is already served by another program, and Muse Codex will not take over someone else's serve. Free one of those ports or use the public tunnel option."
                    .into(),
            )
        }
        None => {
            return Err(
                "Muse Codex could not read the current Tailscale serve configuration, so it changed nothing. Run \"tailscale serve status\" to check it, then try again."
                    .into(),
            )
        }
    };

    // Already serving this bridge (e.g. left on from last time):
    // adopt only if the bridge really answers on loopback.
    if let Some(Some(proxy)) = serve_handler_proxy(&status.stdout, https_port) {
        if is_our_proxy(&proxy, local_port) {
            if bridge_answers(local_port) {
                return Ok(ServeOn {
                    url: serve_url(&dns_name, https_port),
                    https_port,
                });
            }
            return Err(format!(
                "El puente no responde en 127.0.0.1:{local_port}, así que la dirección privada daría error. Cierra Muse Codex, ábrelo otra vez y pulsa Reintentar; si sigue, comprueba que ningún otro programa usa el puerto {local_port}."
            ));
        }
    }

    let https_arg = format!("--https={https_port}");
    let target = format!("http://127.0.0.1:{local_port}");
    // First run may need to issue the certificate; allow a minute, but
    // never hang forever.
    let out = run_cli(
        &exe,
        &["serve", "--bg", &https_arg, &target],
        Duration::from_secs(60),
    )?;
    if !out.success {
        let said = format!("{} {}", out.stdout.trim(), out.stderr.trim())
            .trim()
            .to_string();
        return Err(match serve_error_hint(&said) {
            Some(hint) => format!("{hint}\nTailscale said: {said}"),
            None => format!(
                "Tailscale could not turn on the private https address. Tailscale said: {said}"
            ),
        });
    }

    // Verify the handler is really there and points at this bridge.
    let verify = run_cli(
        &exe,
        &["serve", "status", "--json"],
        Duration::from_secs(10),
    )?;
    match serve_handler_proxy(&verify.stdout, https_port) {
        Some(Some(proxy)) if is_our_proxy(&proxy, local_port) => {
            if bridge_answers(local_port) {
                Ok(ServeOn {
                    url: serve_url(&dns_name, https_port),
                    https_port,
                })
            } else {
                Err(format!(
                    "Tailscale activó la dirección privada, pero el puente no responde en 127.0.0.1:{local_port}. Pulsa Reintentar; si sigue, cierra y abre Muse Codex."
                ))
            }
        }
        _ => Err(
            "Tailscale reported success but the private https address is not serving this bridge. Press Connect again; if it keeps happening, check \"tailscale serve status\"."
                .into(),
        ),
    }
}

/// Turn off exactly our serve handler. Re-checks ownership first and
/// never runs `serve reset`, so other programs' serves are untouched.
pub fn disable_serve(https_port: u16, local_port: u16) -> Result<(), String> {
    let Some(exe) = find_tailscale() else {
        return Ok(()); // Nothing installed, nothing to turn off.
    };
    let status = run_cli(
        &exe,
        &["serve", "status", "--json"],
        Duration::from_secs(10),
    )?;
    match serve_handler_proxy(&status.stdout, https_port) {
        Some(None) => Ok(()), // Already off.
        Some(Some(proxy)) if is_our_proxy(&proxy, local_port) => {
            let https_arg = format!("--https={https_port}");
            let out = run_cli(&exe, &["serve", &https_arg, "off"], Duration::from_secs(15))?;
            if out.success {
                Ok(())
            } else {
                Err(format!(
                    "Could not turn off the Tailscale serve on port {https_port}: {} {}",
                    out.stdout.trim(),
                    out.stderr.trim()
                ))
            }
        }
        Some(Some(_)) => Ok(()), // Someone else's handler now; leave it.
        None => Err(
            "Could not read the Tailscale serve configuration, so nothing was turned off.".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_running_status_with_magicdns() {
        let json = r#"{"BackendState":"Running","Self":{"HostName":"pc-dani","DNSName":"pc-dani.tail1234.ts.net.","Online":true},"MagicDNSSuffix":"tail1234.ts.net"}"#;
        assert_eq!(
            parse_status_json(json),
            TsStatus::Running {
                dns_name: "pc-dani.tail1234.ts.net".into()
            }
        );
    }

    #[test]
    fn parses_needs_login_stopped_and_no_magicdns() {
        assert_eq!(
            parse_status_json(
                r#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com/a/abc"}"#
            ),
            TsStatus::NeedsLogin(Some("https://login.tailscale.com/a/abc".into()))
        );
        assert_eq!(
            parse_status_json(r#"{"BackendState":"Stopped","Self":{}}"#),
            TsStatus::Stopped
        );
        assert_eq!(
            parse_status_json(r#"{"BackendState":"Running","Self":{"DNSName":""}}"#),
            TsStatus::NoMagicDns
        );
        assert!(matches!(parse_status_json("not json"), TsStatus::Error(_)));
    }

    #[test]
    fn serve_port_choice_never_takes_others() {
        // Nothing served: 443.
        assert_eq!(choose_https_port("{}", 8765), Some(Some(443)));
        assert_eq!(choose_https_port("No serve config", 8765), Some(Some(443)));
        // 443 is another program's: fall back, do not take it.
        let other = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"pc.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3000"}}}}}"#;
        assert_eq!(choose_https_port(other, 8765), Some(Some(8443)));
        // 443 already proxies to this bridge: adopt it.
        let ours = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"pc.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8765"}}}}}"#;
        assert_eq!(choose_https_port(ours, 8765), Some(Some(443)));
        // Foreground serves count as occupied too.
        let fg = r#"{"Foreground":{"s1":{"TCP":{"443":{"HTTPS":true}},"Web":{"pc.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:9000"}}}}}}}"#;
        assert_eq!(choose_https_port(fg, 8765), Some(Some(8443)));
        // Unparseable: refuse to touch anything.
        assert_eq!(choose_https_port("garbage", 8765), None);
    }

    #[test]
    fn bridge_health_check_needs_a_real_answer() {
        // Nothing listening: never claim Connected.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(!bridge_answers(port));
        // A tiny HTTP responder: Connected is earned.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 256];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
            }
        });
        assert!(bridge_answers(port));
    }

    #[test]
    fn serve_urls_and_hints() {
        assert_eq!(serve_url("pc.tail1.ts.net", 443), "https://pc.tail1.ts.net");
        assert_eq!(
            serve_url("pc.tail1.ts.net", 8443),
            "https://pc.tail1.ts.net:8443"
        );
        let hint = serve_error_hint(
            "HTTPS is not enabled. Visit https://login.tailscale.com/admin/dns to enable.",
        )
        .unwrap();
        assert!(hint.contains("HTTPS certificates are not enabled"));
        assert!(hint.contains("https://login.tailscale.com/admin/dns"));
        assert!(serve_error_hint("something else").is_none());
        // The consent link is spotted in live serve output, and the
        // admin URL wins over any other link in the same text.
        assert_eq!(
            consent_url_in(
                "To enable HTTPS, visit https://login.tailscale.com/admin/dns and turn on HTTPS Certificates. See https://tailscale.com/kb/1153/enabling-https"
            ),
            Some("https://login.tailscale.com/admin/dns".into())
        );
        assert_eq!(consent_url_in("serve is running"), None);
        assert_eq!(
            extract_https_url("see https://example.com then https://login.tailscale.com/a/b"),
            Some("https://login.tailscale.com/a/b".into())
        );
    }
}
