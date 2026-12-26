# MuseBridge architecture

## Flow

```
Your Muse (Meta cloud)
    |  HTTPS/HTTP over your private tailnet, Bearer token
    v
Tailscale (WireGuard, your devices only)
    |
    v
MuseBridge on your PC (single Rust binary)
    |  allow-list check + canonicalization + audit log
    v
Folders you authorized in allowed_roots
```

Nothing listens on the public internet. The only network path in is your own
Tailscale network, and the only folders reachable are the ones you listed.

## Components

- `serve` — axum HTTP JSON API on tokio. Read-only endpoints only.
- `tui` — ratatui terminal UI: status, allowed folders, recent audit
  activity, pause/resume with the `p` key. It writes a small shared state
  file (`musebridge.state.json`) that the server checks on every request, so
  pausing is instant and needs no restart.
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

## v0.2 design (write support)

Writes will not be a simple endpoint flip. Planned design:

- `POST /v1/write` creates a *pending change* instead of writing directly.
- The TUI shows a diff and requires explicit approval (`a` approve,
  `d` deny) before anything touches disk; optional auto-approve only for
  narrowly scoped folders the user opts into.
- Before applying, MuseBridge copies the original to a backup folder with
  a timestamp, so every change is undoable.
- Deletes move files to a MuseBridge trash folder, never unlink directly.
- No execute endpoint. Ever. Running programs is out of scope for the bridge.
