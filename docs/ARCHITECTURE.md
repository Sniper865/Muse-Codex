# Muse Codex architecture

## Brain in the cloud, hands on the PC

Your Muse — the brain — lives in Meta's cloud: it decides what to look at
and what to do, with your memory and your chats. Muse Codex — the hands —
runs locally on your PC and does the heavy lifting there, so work is fast:
one request can walk a whole folder tree, search text across a project or
read fifty files in a single local pass, instead of a tunnel round trip
per file. The brain sends intent and gets back results; the files never
leave the PC except the exact contents your Muse asked to read.

## Flow

```
Your Muse (Meta cloud)  <- the brain: decides
    |  HTTPS, Bearer token
    v
Your private Tailscale network (tailscale serve, HTTPS MagicDNS name)
    |
    v
Muse Codex on your PC (single Rust binary)  <- the hands: execute locally
    |  allow-list check + canonicalization + audit log
    v
Folders you authorized in allowed_roots
```

The bridge itself only listens on 127.0.0.1. Connecting runs
`tailscale serve --bg --https=<port> http://127.0.0.1:<local>`, which
publishes it inside the tailnet only as
`https://<machine>.<tailnet>.ts.net` with a publicly trusted certificate
for that MagicDNS name — the only shape a Muse can use with a token
saved in its secure card (a 100.x IP or plain http cannot carry that
credential). Never `tailscale funnel`: that would publish the PC to the
internet.

Serve ownership rules: before enabling, Muse Codex reads
`tailscale serve status --json`. Port 443 is used only when free or
already proxying to this bridge; if another program serves 443, it falls
back to 8443/10000/8444/8445 rather than taking over. Disconnect runs
`tailscale serve --https=<port> off` for exactly its own port after
re-checking the handler still proxies to this bridge. It never runs
`tailscale serve reset`. Every Tailscale CLI call has a timeout, so the
GUI always lands in a clear state (not installed / needs login / stopped
/ MagicDNS off / connected) instead of Connecting forever.

The localhost.run public tunnel remains as a clearly marked secondary
option for people without Tailscale: temporary public address, token and
per-IP failed-attempt rate limit, dies on disconnect. Either way, the
only folders reachable are the ones you listed.

## Components

- GUI (default, no arguments) — native egui/eframe window: home/connection
  status, projects, built-in editor (syntax highlighting, tabs, Ctrl+S),
  approvals with visual diffs and change history with undo, live activity
  and settings (including permission modes and always-allow rules). It manages the server lifecycle in-process and writes a small
  shared state file (`musecodex.state.json`) that the server checks on every
  request, so pausing is instant and needs no restart.
- `serve` — axum HTTP JSON API on tokio. Read endpoints plus write
  proposals (`POST /v1/write|edit|delete`, `GET /v1/proposals`) gated by
  the permission system below, and local batch work: `GET /v1/tree` (summarized folder tree with
  sizes and dates), `GET /v1/search` (literal text search done locally)
  and `POST /v1/read-many` (up to 50 files per request). All capped,
  allow-listed and audited like the single-file endpoints. Directory
  listings are cached briefly, invalidated by directory mtime.
- `init` — creates the config with a random 32-byte token (0600 on Unix).
- `status` — prints the effective configuration (never the token).

## Path safety

1. Requested paths must be absolute; relative paths are rejected (400).
2. The path is canonicalized, resolving `..` and symlinks.
3. The canonical path must start with a canonicalized allow-list root,
   otherwise 403.
4. Reads are capped at `max_read_bytes` (default 1 MiB) and must be UTF-8.

## Audit log

Append-only JSONL: timestamp, operation, requested path, result. It never
records the token or file contents. Rejected attempts are logged too.

## Threat model

| Threat | Mitigation |
|---|---|
| Internet attacker | Bridge binds 127.0.0.1 only; Tailscale serve is tailnet-only (never Funnel); optional public tunnel is token-protected with per-IP brute-force lockout |
| Other tailnet device | Bearer token required on every data endpoint |
| Path traversal / symlink escape | Canonicalization + allow-list prefix check |
| Token leak via logs | Token never logged; config 0600 on Unix |
| Runaway reads | Size cap, UTF-8 only, pause switch |
| Malicious prompt asking Muse to read secrets | Allow-list is the hard boundary; audit log shows every read |

Out of scope: a compromised PC, a compromised Tailscale account, or someone
who can already read the config file.

## Roadmap design

The vision: your personal Muse, exactly as it is, with hands on your PC.
Each phase keeps the human as the approver in the window.

### v0.4 — editor, projects, permissions, installer (shipped)

- `POST /v1/write|edit|delete` creates a *proposal* with a line diff in
  `proposals.json` next to the config; it never writes directly.
- Permission modes, global and per project: **ask every time** (approve /
  deny / always-allow-this in the window), **always-allow rules** (that
  kind of action in that project applies without asking; revocable in
  Settings), and **full approval** (automatic, permanent red indicator
  and Pause always visible). Every mode keeps the allow-list, automatic
  backup before writing, trash for deletes, full audit and Pause; full
  approval never jumps the allow-list.
- Applied changes are undoable from the change history (restore backup /
  trash). Denied proposals write nothing and are audited.
- Distribution: Velopack `MuseCodex-win-Setup.exe` (per-user, no UAC),
  delta updates from GitHub Releases, in-app update banner that only
  downloads/restarts on the user's button. Config/token/proposals/
  backups/trash/audit live in `%AppData%\MuseCodex`, outside the install
  folder, with automatic migration from the portable layout.

### v0.5 — chat inbox, commands, better icons (shipped)

- Chat is an order inbox: the window stores chats in `chats.json` next
  to the config; the Muse polls `GET /v1/inbox` for pending orders,
  marks them in progress/done (`POST /v1/inbox/ack`) and answers into
  the same chat (`POST /v1/reply`). The app never calls the cloud; the
  Muse pulls, over Tailscale, with token, pause and audit like
  everything else.
- `POST /v1/command` creates a *pending command* proposal with the exact
  command line and working directory, shown in Approvals. The same
  permission system governs it: ask / always-allow rules for the
  `command` kind in that project / full approval.
- On approval it runs locally (`cmd /C` on Windows) inside an
  allow-listed folder — in every mode — with a timeout (default 120 s,
  max 600 s), stdout+stderr captured and capped at 64 KiB, exit code
  and output stored in the change history and audited. Commands run
  with the user's normal privileges and cannot be undone.
- Projects and files can be created, renamed and deleted (to the app
  trash) from the window; icons are Phosphor via egui-phosphor.

### v0.6 — Claude-clean interface, auto-connect (shipped)

- Interface redesigned clean like Claude, in Spanish: narrow sidebar
  (Nuevo, Buscar, Proyectos, chat/session list with truncated titles,
  small connection/permission/version status at the bottom), centered
  greeting and rounded composer with in-box send button on a new chat,
  user bubbles right, Muse replies as plain text left, no giant
  cards anywhere. Dark theme by default; warm-cream light theme in
  Settings (`theme = "dark" | "light"` in the config).
- Auto-connect on open: with `auto_connect` on (default), folders
  authorized and a first manual connection already done
  (`has_connected_once`; configs predating v0.6 count as connected),
  opening the app starts the local server and `tailscale serve` in a
  background retry thread (up to two minutes while Tailscale itself
  starts), so it also works when the window opens minimized.
  Pressing Disconnect/Cancel sets `user_disconnected` and is
  remembered across restarts until the user presses Connect again.
- Optional start with Windows: per-user `HKCU\...\Run` entry written
  with `reg.exe` (no admin), re-applied on launch so Velopack updates
  never leave a stale path; `--minimized` opens to the taskbar (no
  tray icon: eframe/egui has no tray support).
- `POST /v1/write` into folders that do not exist yet creates the
  parent folders on approval: the deepest existing ancestor must
  canonicalize inside the allow-list and every missing component must
  be a plain name, so `..` and symlink escapes stay refused.
- `tailscale serve` output is streamed while it runs; when HTTPS
  Certificates are not enabled, the consent link the CLI prints is
  surfaced immediately (with a button to open it) instead of being
  killed silently at the 60 s timeout.
