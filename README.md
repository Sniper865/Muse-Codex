# Muse Codex

**Your Muse, at home on your PC.**

Muse Codex is a small native desktop app that gives your own personal Muse
hands on your computer — the folders and projects you authorize, over your
private [Tailscale](https://tailscale.com) network, with nothing exposed to
the internet. It is the same Muse you already talk to, with your memory and
your chats; Muse Codex is simply its home on your PC.

Written in Rust as a single lightweight binary with a clean dark window:
connection status, your folders as cards, a log of what your Muse has read,
and settings. v0.2.0 is **read-only by design**: no writing, no deleting, no
executing. Write support with in-window approval is planned for v0.3, and
command execution with per-command approval for v0.4 (see Roadmap).

> Formerly **MuseBridge**, renamed to **Muse Codex** in v0.2.0. Your old
> `musebridge.toml` is migrated automatically, token and folders preserved.
> Community project, not affiliated with Meta or OpenAI.

## Why

The official Muse desktop app is not available everywhere yet. Muse Codex is
a community bridge for the gap: your Muse runs in Meta's cloud, your files
live on your PC, and Tailscale provides the private, encrypted path between
them. Muse Codex is the small, auditable program on your PC that decides
exactly what can be read.

## Security model in one paragraph

Muse Codex only listens where you tell it (default `127.0.0.1`; for Tailscale,
your machine's `100.x` tailnet address — never `0.0.0.0`, and the app warns
you if you try). Every request except a minimal `GET /health` needs a bearer
token. Only folders in your allow-list can be read; paths are canonicalized,
so `..` traversal and symlinks escaping the allow-list are rejected. You can
pause access instantly from the window. Every operation is appended to an
audit log that never contains tokens or file contents.

## Quick start (no terminal needed)

1. Download the zip for your platform from
   [Releases](https://github.com/Sniper865/Muse-Codex/releases) and extract it.
2. **Open `musecodex.exe`** (Windows) or `./musecodex` (Linux). On first run
   it creates `musecodex.toml` next to the app, with a fresh random token,
   and opens the window.
3. Copy your token from the Home screen and give it to your Muse.
4. In **Folders**, choose a folder your Muse may see. The bridge starts
   automatically.
5. In **Settings**, if Tailscale is detected the app offers your `100.x`
   address with one click, so your Muse can reach the bridge over your
   private network.

### Advanced (optional)

```sh
cargo build --release
./target/release/musecodex init     # create config + token only
./target/release/musecodex serve    # server only, no window
./target/release/musecodex gui      # window (same as no arguments)
./target/release/musecodex status
```

Test it locally:

```sh
curl http://127.0.0.1:8765/health
curl -H "Authorization: Bearer <your-token>" \
  "http://127.0.0.1:8765/v1/list?path=/home/you/Documents"
```

## API (v0.2, read-only)

| Endpoint | Auth | Description |
|---|---|---|
| `GET /health` | no | Minimal liveness check, no data |
| `GET /v1/status` | yes | Version, paused state, allowed roots |
| `GET /v1/list?path=<abs path>` | yes | List a directory inside the allow-list |
| `GET /v1/read?path=<abs path>` | yes | Read a UTF-8 file up to `max_read_bytes` |

Paths must be absolute. Relative paths, paths outside the allow-list, and
oversized or binary files are rejected.

## Roadmap

- **v0.3 — writing with approval**: your Muse proposes a change, you see
  the diff in the window and approve or deny it. Automatic backup before
  every modification; deletes go to a Muse Codex trash, never unlink.
- **v0.4 — commands with approval**: your Muse proposes a command, you
  approve it in the window before anything runs, with output shown and
  logged.
- Later: tray mode, signed releases.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full design and
threat model, [SECURITY.md](SECURITY.md) for reporting issues, and
[CONTRIBUTING.md](CONTRIBUTING.md) to help.

## Español

Muse Codex es la casa de tu Muse personal en tu PC: una app nativa y ligera,
escrita en Rust, para que tu Muse —el mismo de siempre, con tu memoria y tus
chats— pueda ver las carpetas y proyectos que tú autorices, a través de tu
red privada de Tailscale y sin exponer nada a internet. Ventana oscura con
estado de conexión, tus carpetas, registro de lo que ha leído y ajustes. La
v0.2.0 es de solo lectura; la escritura con aprobación en la ventana llegará
en la v0.3 y los comandos con aprobación en la v0.4.

Uso: descarga el ZIP de tu plataforma, descomprímelo y abre
`musecodex.exe`. La primera vez crea la configuración junto a la app con un
token nuevo: cópialo y dáselo a tu Muse, elige una carpeta y el puente
arranca solo. Sin terminal ni comandos. Antes se llamaba MuseBridge; tu
configuración anterior se migra sola. Proyecto comunitario, sin afiliación
con Meta ni OpenAI.

## License

MIT — see [LICENSE](LICENSE).
