# Muse Codex

**Your Muse, at home on your PC.**

Muse Codex is a small native desktop app that gives your own personal Muse
hands on your computer — the folders and projects you authorize, over your
private [Tailscale](https://tailscale.com) network. That is the recommended
way to connect: private, stable, nothing exposed to the internet. A
temporary public tunnel remains as a secondary option if you don't want
Tailscale (see below). It is the same Muse you already talk to, with your memory and
your chats; Muse Codex is simply its home on your PC.

The architecture is **brain in the cloud, hands on your PC**: your Muse
decides, and Muse Codex executes locally — folder trees, text search and
batch file reads happen in one pass on your machine instead of a round
trip per file, so it feels fast.

Written in Rust as a single lightweight binary with a warm, clean window:
connection status, your folders as cards, a log of what your Muse has read,
and settings. Setup is two steps: choose a folder, press Connect. The current version is **read-only by design**: no writing, no deleting, no
executing. Write support with in-window approval is planned for v0.4, and
command execution with per-command approval for v0.5 (see Roadmap).

> Formerly **MuseBridge**, renamed to **Muse Codex** in v0.2.0. Your old
> `musebridge.toml` is migrated automatically, token and folders preserved.
> Community project, not affiliated with Meta or OpenAI.

## Why

The official Muse desktop app is not available everywhere yet. Muse Codex is
a community bridge for the gap: your Muse runs in Meta's cloud, your files
live on your PC, and your private Tailscale network provides the path
between them. Muse Codex is the small, auditable program on your PC that decides
exactly what can be read.

## Security model in one paragraph

Muse Codex only listens on `127.0.0.1` (never `0.0.0.0`, and the app warns
you if you try). Connecting publishes that local port inside your tailnet
only, as `https://<your-pc>.<your-tailnet>.ts.net` through
`tailscale serve` — never Tailscale Funnel, nothing on the public internet. Every request except a minimal `GET /health` needs a bearer
token. Only folders in your allow-list can be read; paths are canonicalized,
so `..` traversal and symlinks escaping the allow-list are rejected. You can
pause access instantly from the window. Every operation is appended to an
audit log that never contains tokens or file contents. Failed token
attempts are rate-limited per IP (10 failures in 5 minutes blocks that IP
for 15 minutes) and logged, without recording the attempted token.

## Quick start (no terminal needed)

1. Install [Tailscale for Windows](https://tailscale.com/download/windows),
   sign in, and approve your Muse as a device on your tailnet when it asks.
   In the Tailscale admin console, **DNS** page, make sure **MagicDNS** and
   **HTTPS Certificates** are enabled — that is what gives your PC its
   private `https://<your-pc>.<your-tailnet>.ts.net` name.
2. Download the Windows zip from
   [Releases](https://github.com/Sniper865/Muse-Codex/releases) and extract it.
3. **Open `musecodex.exe`**. On first run it creates `musecodex.toml` next to
   the app, with a fresh random token, and opens the window.
4. Choose a folder your Muse may see.
5. Press **Connect your Muse**. The app checks Tailscale, turns on
   `tailscale serve` for the bridge, and shows your private address,
   `https://<your-pc>.<your-tailnet>.ts.net`, ready to copy. If Tailscale is
   missing, signed out, or MagicDNS/HTTPS is off, the window says exactly
   that and what to do next — it never sits in "Connecting…" forever.
6. Paste the address to your Muse. When it asks for the token, copy the
   token from the app and enter it only in the secure card your Muse shows
   you — never in chat. The token stays hidden in the app unless you
   explicitly reveal it.
7. **Disconnect** (or closing the app) turns off exactly the serve handler
   Muse Codex created. It never runs `tailscale serve reset`, so serves
   belonging to other programs are untouched. If port 443 is already
   served by something else, Muse Codex uses 8443 instead of taking over.

That address is stable across restarts, private to your tailnet, and has a
real certificate — which is also the only shape a Muse can use with a
token saved in its secure card. A `100.x` IP address or plain http cannot
carry that credential, so don't use those.

### Without Tailscale (secondary option)

**No Tailscale? Use a temporary public tunnel instead** on the Home screen
opens an SSH tunnel to [localhost.run](https://localhost.run) using the
OpenSSH client Windows already includes — nothing is downloaded — and shows
a temporary public `https://….lhr.life` address. Be aware: that address is
on the internet, protected by your token and the failed-attempt rate
limit; it changes every time and dies when you disconnect or close the
app. It can also fail on networks that block outbound SSH, which is why
Tailscale is the recommended way. (v0.2.1 used a Cloudflare Quick Tunnel;
Cloudflare blocked Muse's requests to trycloudflare.com, so it was
replaced in v0.2.2.)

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
| `GET /v1/tree?path=<abs path>&depth=3` | yes | Summarized folder tree with sizes and dates, one request |
| `GET /v1/search?path=<abs path>&q=<text>` | yes | Literal text search done locally across the folder |
| `POST /v1/read-many` `{"paths":[...]}` | yes | Read up to 50 files in one request, per-file results |

Paths must be absolute. Relative paths, paths outside the allow-list, and
oversized or binary files are rejected.

## Roadmap

- **v0.3 — Tailscale first** (this release): private https MagicDNS address
  via `tailscale serve`, clear setup states, public tunnel demoted to a
  secondary option.
- **v0.4 — writing with approval**: your Muse proposes a change, you see
  the diff in the window and approve or deny it. Automatic backup before
  every modification; deletes go to a Muse Codex trash, never unlink.
- **v0.5 — commands with approval**: your Muse proposes a command, you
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
red privada de Tailscale o, si no quieres Tailscale, el túnel saliente integrado.
La arquitectura es **cerebro en la nube, manos en tu PC**: tu Muse decide y
Muse Codex trabaja localmente (árbol de carpetas, búsqueda de texto y lectura
de varios archivos en una sola petición), así va rápido. Ventana cálida y clara
con estado de conexión, tus carpetas, registro de lo que ha leído y ajustes;
el setup son dos pasos: elegir carpeta y pulsar Connect. La versión actual es
de solo lectura; la escritura con aprobación en la ventana llegará en la v0.4
y los comandos con aprobación en la v0.5, que es donde la velocidad local se
nota de verdad.

Uso paso a paso:

1. Instala [Tailscale para Windows](https://tailscale.com/download/windows),
   inicia sesión y aprueba a tu Muse como dispositivo de tu red privada
   cuando te lo pida. En la consola de administración de Tailscale, página
   **DNS**, activa **MagicDNS** y **HTTPS Certificates**: eso le da a tu PC
   su nombre privado `https://<tu-pc>.<tu-tailnet>.ts.net`.
2. Descarga el ZIP de Windows, descomprímelo y abre `musecodex.exe`. La
   primera vez crea la configuración junto a la app con un token nuevo.
3. Elige una carpeta que tu Muse pueda ver.
4. Pulsa **Connect your Muse**. La app comprueba Tailscale, activa
   `tailscale serve` para el puente y te muestra tu dirección privada
   `https://<tu-pc>.<tu-tailnet>.ts.net`, lista para copiar. Si falta
   Tailscale, no has iniciado sesión o MagicDNS/HTTPS está apagado, la
   ventana te lo dice en claro y qué hacer; nunca se queda en
   «Connecting…» para siempre.
5. Pega la dirección a tu Muse. Cuando te pida el token, cópialo de la
   app y mételo solo en la tarjeta segura que te muestre, nunca en el
   chat. El token permanece oculto en la app salvo que lo muestres tú.
6. Al desconectar o cerrar la app se apaga solo el serve que creó Muse
   Codex; nunca se ejecuta `tailscale serve reset`, así que los serves de
   otros programas no se tocan. Si el puerto 443 ya lo sirve otra cosa,
   Muse Codex usa el 8443 en vez de quitarle el sitio.

Esa dirección es estable, privada dentro de tu red de Tailscale y con
certificado real: es además la única forma en la que un Muse puede usar
el token guardado en su tarjeta segura. Una IP `100.x` o http a secas no
pueden llevar esa credencial, así que no uses eso.

Sin Tailscale (opción secundaria): **No Tailscale? Use a temporary public
tunnel instead** abre un túnel SSH a localhost.run con el cliente OpenSSH
que ya trae Windows y te da una dirección pública temporal
`https://….lhr.life`. Esa dirección queda en internet protegida por el
token, cambia en cada arranque y muere al desconectar; además puede fallar
en redes que bloquean el SSH saliente. Por eso Tailscale es la vía
recomendada. La escritura con aprobación llegará en la v0.4 y los comandos
con aprobación en la v0.5. Antes se llamaba MuseBridge; tu configuración
anterior se migra sola. Proyecto comunitario, sin afiliación con Meta ni
OpenAI.

## License

MIT — see [LICENSE](LICENSE).
