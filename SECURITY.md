# Security Policy

Muse Codex guards access to files on your PC, so security reports are taken
seriously.

## Reporting a vulnerability

Please **do not** open a public issue for security problems. Use GitHub's
private vulnerability reporting on this repository (Security tab → Report a
vulnerability). Include steps to reproduce and the version affected.

## Scope

In scope: allow-list escapes (traversal, symlinks, case sensitivity on
Windows), token handling, audit-log leaks, pause bypass, bind-address
mistakes, permission-mode bypasses (writing or running a command
without the approval the mode requires, or outside the allow-list in
full-approval mode), chat-inbox leaks.

Out of scope: attacks that already require local access to the PC or the
config file (whoever can read `musecodex.toml` already has the token), and
Tailscale account compromise.

## Hardening checklist for users

- Bind only to `127.0.0.1`. Connect publishes it inside your tailnet via
  `tailscale serve` (HTTPS MagicDNS name), never Funnel. Never `0.0.0.0`.
- Keep `allowed_roots` as narrow as possible.
- Treat the token like a password; rotate with `musecodex init --force`.
- Pause access from the window when you do not need it.
- Permission modes: "ask every time" is the default. Full approval makes
  writes/edits/deletes and commands automatic inside the allow-list;
  backups, trash, audit and Pause still apply, but only enable it if you
  mean it. Commands run with your normal Windows privileges.
