# MuseBridge

A small, fast, native bridge that lets **your own personal Muse** read folders
on **your own PC** through your private [Tailscale](https://tailscale.com)
network — without exposing anything to the internet.

Written in Rust as a single binary with a clean terminal UI. v0.1.0 is
**read-only by design**: no writing, no deleting, no executing.

## Why

The official Muse desktop app is not available everywhere yet. MuseBridge is
a community bridge for the gap: your Muse runs in Meta's cloud, your files
live on your PC, and Tailscale provides the private, encrypted path between
them. MuseBridge is the small, auditable program on your PC that decides
exactly what can be read.

## Security model in one paragraph

MuseBridge only listens where you tell it (default `127.0.0.1`; for Tailscale,
your machine's `100.x` tailnet address — never `0.0.0.0`). Every request
except a minimal `GET /health` needs a bearer token. Only folders in your
`allowed_roots` allow-list can be read; paths are canonicalized, so `..`
traversal and symlinks escaping the allow-list are rejected. You can pause
access instantly from the TUI (`p` key). Every operation is appended to a
JSONL audit log that never contains tokens or file contents.

## Quick start

```sh
cargo build --release
./target/release/musebridge init        # creates musebridge.toml + random token
# Edit musebridge.toml: set allowed_roots, and bind to your 100.x Tailscale IP
./target/release/musebridge serve       # start the bridge
./target/release/musebridge tui         # in another terminal: status + pause
./target/release/musebridge status
```

Test it locally:

```sh
curl http://127.0.0.1:8765/health
curl -H "Authorization: Bearer <your-token>" \
  "http://127.0.0.1:8765/v1/list?path=/home/you/Documents"
```

## API (v0.1, read-only)

| Endpoint | Auth | Description |
|---|---|---|
| `GET /health` | no | Minimal liveness check, no data |
| `GET /v1/status` | yes | Version, paused state, allowed roots |
| `GET /v1/list?path=<abs path>` | yes | List a directory inside the allow-list |
| `GET /v1/read?path=<abs path>` | yes | Read a UTF-8 file up to `max_read_bytes` |

Paths must be absolute. Relative paths, paths outside the allow-list, and
oversized or binary files are rejected.

## Roadmap

- **v0.2**: write support with per-change approval in the TUI, automatic
  backups before every modification, and delete-to-trash.
- Later: Windows service / tray mode, signed releases.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full design and
threat model, [SECURITY.md](SECURITY.md) for reporting issues, and
[CONTRIBUTING.md](CONTRIBUTING.md) to help.

## Español

MuseBridge es un puente pequeño y seguro, escrito en Rust, para que tu Muse
personal pueda leer carpetas de tu propio PC a través de tu red privada de
Tailscale, sin exponer nada a internet. La v0.1.0 es de solo lectura: lista
blanca de carpetas, token obligatorio, pausa instantánea desde la interfaz de
terminal y registro de auditoría de cada operación.

## License

MIT — see [LICENSE](LICENSE).
