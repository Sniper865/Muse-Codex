# Muse Codex architecture

## Flow

```
Your Muse (Meta cloud)
    |  HTTPS/HTTP over your private tailnet, Bearer token
    v
Tailscale (WireGuard, your devices only)
    |
    v
Muse Codex on your PC (single Rust binary)
    |  allow-list check + canonicalization + audit log
    v
Folders you authorized in allowed_roots
```

Nothing listens on the public internet. The only network path in is your own
Tailscale network, and the only folders reachable are the ones you listed.

## Components

- GUI (default, no arguments) — native egui/eframe window: home/connection
  status, authorized folders, activity (what your Muse has read) and
  settings. It manages the server lifecycle in-process and writes a small
  shared state file (`musecodex.state.json`) that the server checks on every
  request, so pausing is instant and needs no restart.
- `serve` — axum HTTP JSON API on tokio. Read-only endpoints only.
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
| Internet attacker | No public listener; Tailscale-only bind |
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

### v0.3 — writing with approval

Writes will not be a simple endpoint flip. Planned design:

- `POST /v1/write` creates a *pending change* instead of writing directly.
- The GUI shows a diff and requires explicit approval before anything
  touches disk; optional auto-approve only for narrowly scoped folders the
  user opts into.
- Before applying, Muse Codex copies the original to a backup folder with
  a timestamp, so every change is undoable.
- Deletes move files to a Muse Codex trash folder, never unlink directly.

### v0.4 — commands with approval

- `POST /v1/exec` creates a *pending command* with working directory,
  arguments and a plain-language explanation from Muse.
- The GUI shows the exact command and requires approval per command;
  optional allow-listed command patterns the user opts into.
- Output is streamed back, capped, and recorded in the audit log.
- Commands run with the user's normal privileges, inside authorized
  folders by default, with a timeout and a kill button in the window.
