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

Written in Rust as a single lightweight binary with a clean,
Claude-style window — dark by default (warm-cream light theme in
Settings), interface in Spanish, narrow sidebar with your chats and
sessions, no giant cards. In-app **chat** to give your Muse orders,
projects, a built-in editor with syntax highlighting and tabs,
approvals with visual diffs, a live activity log, and settings. Setup
is two steps: choose a folder, press Connect — **only the first
time**. From then on, opening the app connects automatically over
Tailscale (setting "Connect automatically on start", on by default;
pressing Disconnect is remembered until you press Connect again).
Optionally it can also start with Windows, minimized to the taskbar.
Writing and running commands happen **only with your permission**
(see Permissions below). Writing a file into folders that do not
exist yet creates those folders inside the allow-list.

## Chat: giving orders from the app

Your Muse lives in the cloud, so the app cannot call it directly — the
**Chat** page is an order inbox instead. You write in the app ("create a
project called MiJuego and a README"), the message is stored locally in
`%AppData%\MuseCodex\chats.json` with a Pending state, and your Muse
reads pending orders over your Tailscale connection (`GET /v1/inbox`).
There is no public webhook into a personal Muse, so the app cannot
push orders to it; instead `GET /v1/inbox/wait` long-polls for up to
25 seconds and answers the moment an order lands, so a Muse that is
watching reacts in seconds, and one that checks on a schedule (for
example every minute) still picks orders up on its next check.
Optionally, **Settings → "Avisar a tu Muse por correo"** makes the
app email your Muse's own address (e.g. `name@muse.ai`) the moment
you send an order, so it wakes up and checks the inbox right away.
It sends through your own mailbox over SMTP with TLS only (STARTTLS
587 or implicit TLS 465) using an app password that stays in your
local config and is only sent to your SMTP server; the order text
itself is not emailed, only the chat title. Send from an address you
verified with your Muse so the wake-up counts as your request,
marks them In progress / Done, does the work under your permission
settings, and answers back into the same chat (`POST /v1/reply`). You
can keep several chats, create new ones and delete old ones; replies and
order states appear in the window as they arrive. While an order is
pending you can cancel it from the composer — a cancelled order leaves
the inbox and is never executed. Each chat's "…" menu renames, pins,
duplicates and exports it (Markdown) and moves it to a project group;
the sidebar groups chats under Fijados, each project and Recientes,
and search matches titles and message text. The bridge server is
supervised: it never starts twice, Running means the port really
bound, a watchdog repairs a dead bridge or serve handler, and a
second launch of the app exits instead of fighting for the port.

## Install and updates

Download **`MuseCodex-win-Setup.exe`** from
[Releases](https://github.com/Sniper865/Muse-Codex/releases) and run it: it
installs per user in `%LocalAppData%\MuseCodex`, no admin prompt. On
startup the app checks GitHub Releases for a newer version and shows a
banner in the window; it downloads and restarts **only when you press
"Update now"** — never silently. Updates are delta packages when
possible. Your config, token, proposals, backups, trash and audit log
live in `%AppData%\MuseCodex`, outside the install folder, so updates
never touch them; a config left next to the old portable `.exe` is
migrated there automatically, token and folders preserved. A portable
Windows zip is still published for anyone who prefers it (it does not
self-update).

## Permissions

Like Claude Code, you choose how much your Muse may do on its own —
globally and per project:

1. **Ask every time** (default): every write, edit and delete arrives as
   a proposal with a visual diff in **Approvals**. Approve, Deny, or
   "Always allow this".
2. **Always-allow rules**: actions you marked "Always allow this" (that
   kind of change, in that project) apply without asking; everything
   else still asks. Rules are listed and revocable in Settings.
3. **Full approval**: your Muse writes, edits and deletes automatically,
   with no confirmation. The window shows a permanent red indicator and
   a Pause button while it is on.

In **every** mode: only allow-listed folders can be touched (full
approval never jumps the allow-list), every modification keeps an
automatic backup first, deletes go to the app trash instead of being
unlinked, everything is written to the audit log, Pause stops access
instantly, and applied changes can be undone from the change history.
Commands use the same system: your Muse proposes the exact command and
working folder, you approve it in Approvals (or it runs automatically
under always-allow rules / full approval), it runs locally with a
timeout, and its output and exit code are captured, shown in the change
history and written to the audit log. The working folder must stay
inside the allow-list in every mode.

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
2. Download **`MuseCodex-win-Setup.exe`** from
   [Releases](https://github.com/Sniper865/Muse-Codex/releases) and run it
   (per-user install, no admin prompt), or use the portable zip.
3. **Open Muse Codex**. On first run it creates its config in
   `%AppData%\MuseCodex` with a fresh random token, and opens the window.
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

## API (v0.6.6)

| Endpoint | Auth | Description |
|---|---|---|
| `GET /health` | no | Minimal liveness check, no data |
| `GET /v1/status` | yes | Version, paused state, allowed roots |
| `GET /v1/list?path=<abs path>` | yes | List a directory inside the allow-list |
| `GET /v1/read?path=<abs path>` | yes | Read a UTF-8 file up to `max_read_bytes` |
| `GET /v1/tree?path=<abs path>&depth=3` | yes | Summarized folder tree with sizes and dates, one request |
| `GET /v1/search?path=<abs path>&q=<text>` | yes | Literal text search done locally across the folder |
| `POST /v1/read-many` `{"paths":[...]}` | yes | Read up to 50 files in one request, per-file results |
| `POST /v1/write` `{"path":...,"content":...}` | yes | Propose writing a file; applied only per your permission mode |
| `POST /v1/edit` `{"path":...,"old_text":...,"new_text":...}` | yes | Propose an exact-once text replacement, with diff |
| `POST /v1/delete` `{"path":...}` | yes | Propose deleting a file (to the app trash when approved) |
| `GET /v1/proposals` | yes | Proposal history and statuses |
| `POST /v1/command` `{"command":...,"cwd":...}` | yes | Propose running a command in an allowed folder; output captured on approval |
| `GET /v1/inbox` | yes | Pending and in-progress chat orders from the window |
| `GET /v1/inbox/wait?timeout=25` | yes | Long-poll: waits up to 25 s, answers as soon as an order is pending |
| `POST /v1/inbox/ack` `{"message_id":...,"status":"in_progress"}` | yes | Mark a chat order in progress or done |
| `POST /v1/reply` `{"chat_id":...,"text":...}` | yes | Answer into the in-app chat (marks the order done with `in_reply_to`) |

Paths must be absolute. Relative paths, paths outside the allow-list, and
oversized or binary files are rejected.

## Roadmap

- **v0.3 — Tailscale first** (this release): private https MagicDNS address
  via `tailscale serve`, clear setup states, public tunnel demoted to a
  secondary option.
- **v0.4 — editor, projects, permissions, installer** (this release):
  built-in editor, project management, Claude-Code-style permission
  modes (ask / always-allow rules / full approval), diffs, change
  history with undo, Velopack Setup.exe and in-app updates.
- **v0.5 — chat inbox, commands, better icons**: give orders from
  inside the app and get answers there, create projects and files
  from the window, commands with approval and captured output,
  Phosphor icon set.
- **v0.6 — Claude-clean interface, auto-connect** (this release):
  dark Claude-style redesign in Spanish (narrow sidebar with chats,
  centered greeting and composer, no giant cards; light cream theme
  optional), automatic connection on open, optional start with
  Windows minimized, writes create missing parent folders, and the
  Tailscale HTTPS-consent link is shown instead of timing out.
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
de varios archivos en una sola petición), así va rápido. La v0.6 rehace la
interfaz limpia como Claude: tema oscuro por defecto (claro crema en
Ajustes), barra lateral estrecha con tus chats y sesiones, saludo y caja de
texto centrados, sin tarjetas gigantes, todo en español. El setup son dos
pasos: elegir carpeta y pulsar Conectar, **solo la primera vez**; después,
al abrir la app se conecta sola por Tailscale (ajuste «Conectar
automáticamente al abrir», activado por defecto; si desconectas a mano se
recuerda hasta que vuelvas a conectar). También puede arrancar con Windows,
minimizada en la barra de tareas. Trae además **chat interno** para dar
órdenes a tu Muse desde la app, editor con resaltado y pestañas, gestión
de proyectos, permisos estilo Claude Code, comandos con aprobación e
instalador con actualizaciones. Escribir en carpetas que aún no existen las
crea dentro de la lista autorizada.

Chat: tu Muse vive en la nube y la app no puede llamarlo directamente,
así que la página **Chat** es un buzón de órdenes. Escribes en la app
(«crea un proyecto llamado MiJuego y un README»), el mensaje se guarda
en tu PC como pendiente, tu Muse lo lee por Tailscale, lo marca en
curso/hecho, hace el trabajo según tus permisos y responde en el mismo
chat. Puedes crear chats nuevos, borrarlos y ver el estado de cada
orden; mientras espera respuesta puedes cancelarla y nunca se
ejecutará. El menú «…» de cada chat lo renombra, fija, duplica,
exporta en Markdown y lo mueve a un proyecto; la barra lateral agrupa
por Fijados, proyecto y Recientes, y el buscador mira títulos y
mensajes. Opcionalmente, en **Ajustes → «Avisar a tu Muse por correo»**
la app manda un correo breve a la dirección de tu Muse
(`nombre@muse.ai`) al enviar una orden, para que revise la bandeja
al momento en vez de esperar a su revisión programada. Sale de tu
propio correo por SMTP solo con TLS (STARTTLS 587 o TLS 465) y una
contraseña de aplicación que se guarda solo en tu PC; el texto de la
orden no se manda, solo el título del chat.

Instalación y actualizaciones: descarga **`MuseCodex-win-Setup.exe`** de
Releases y ejecútalo; instala por usuario en `%LocalAppData%\MuseCodex`,
sin pedir administrador. Al arrancar, la app comprueba si hay versión
nueva en GitHub Releases y te avisa en la ventana; solo descarga y
reinicia cuando pulsas «Update now», nunca en silencio. Tu configuración,
token, propuestas, copias de seguridad, papelera y registro viven en
`%AppData%\MuseCodex`, fuera de la carpeta de instalación, así que las
actualizaciones no los tocan; la configuración del antiguo `.exe`
portable se migra sola conservando token y carpetas.

Permisos, como en Claude Code, globales y por proyecto: **preguntar
siempre** (cada escritura, edición y borrado llega como propuesta con
diff visual a Approvals: aprobar, denegar o «permitir siempre esto»);
**reglas de permitir siempre** por tipo de acción y carpeta, revocables
en Settings; y **aprobación total**, donde tu Muse hace todo automático
sin confirmación, con indicador rojo permanente y botón de pausa siempre
a mano. En todos los modos se mantienen la lista blanca de carpetas (la
aprobación total nunca la salta), copia de seguridad automática antes de
escribir, papelera propia para borrados, auditoría completa, pausa
global e historial de cambios con deshacer. Los comandos usan el mismo
sistema: tu Muse propone el comando exacto y la carpeta, tú lo
apruebas en Approvals (o se ejecuta automático con reglas/aprobación
total), corre en tu PC con tiempo límite y su salida queda capturada,
visible en el historial y registrada en la auditoría.

Uso paso a paso:

1. Instala [Tailscale para Windows](https://tailscale.com/download/windows),
   inicia sesión y aprueba a tu Muse como dispositivo de tu red privada
   cuando te lo pida. En la consola de administración de Tailscale, página
   **DNS**, activa **MagicDNS** y **HTTPS Certificates**: eso le da a tu PC
   su nombre privado `https://<tu-pc>.<tu-tailnet>.ts.net`.
2. Descarga **`MuseCodex-win-Setup.exe`** de Releases y ejecútalo
   (instalación por usuario, sin administrador), o usa el ZIP portable.
   La primera vez crea la configuración en `%AppData%\MuseCodex` con un
   token nuevo.
3. Elige una carpeta que tu Muse pueda ver.
4. Pulsa **Conecta tu Muse** (solo la primera vez; después conecta sola al abrir). La app comprueba Tailscale, activa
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
recomendada. Antes se llamaba MuseBridge; tu configuración
anterior se migra sola. Proyecto comunitario, sin afiliación con Meta ni
OpenAI.

## License

MIT — see [LICENSE](LICENSE).
