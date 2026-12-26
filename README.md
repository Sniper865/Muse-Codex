# MuseBridge

A small, fast, native bridge that lets **your own personal Muse** read folders
on **your own PC** through your private [Tailscale](https://tailscale.com)
network — without exposing anything to the internet.

Written in Rust as a single binary with a clean terminal UI. v0.1.x is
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

## Quick start (no terminal needed)

1. Download the zip for your platform from
   [Releases](https://github.com/Sniper865/Muse-Bridge/releases) and extract it.
2. **Open `musebridge.exe`** (Windows) or `./musebridge` (Linux).
   On first run it creates `musebridge.toml` next to the app, with a fresh
   random token, and opens the interface.
3. In the interface, press **`a`** and paste a folder path your Muse may
   read, then Enter. The server starts automatically.
4. Press **`c`** to copy the token shown on screen and give it to your Muse.
5. For Tailscale, press **`b`** and set the listen address to this PC's
   `100.x` tailnet address (keep `127.0.0.1:8765` for local testing).

Keys: `a` add folder · `d` remove folder · `↑/↓` select · `b` listen
address · `c` copy token · `t` new token · `s` start/stop server ·
`p` pause/resume access · `q` quit.

### Advanced (optional)

```sh
cargo build --release
./target/release/musebridge init     # create config + token only
./target/release/musebridge serve    # server only, no interface
./target/release/musebridge tui      # interface (same as no arguments)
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
Tailscale, sin exponer nada a internet. La v0.1.x es de solo lectura: lista
blanca de carpetas, token obligatorio, pausa instantánea desde la interfaz de
terminal y registro de auditoría de cada operación.

Uso: descarga el ZIP de tu plataforma, descomprímelo y abre
`musebridge.exe`. La primera vez crea la configuración junto a la app con un
token nuevo y abre la interfaz: pulsa `a` para añadir una carpeta, `c` para
copiar el token y dáselo a tu Muse. Sin terminal ni comandos.

## License

MIT — see [LICENSE](LICENSE).
