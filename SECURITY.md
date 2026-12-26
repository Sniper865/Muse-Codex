# Security Policy

MuseBridge guards access to files on your PC, so security reports are taken
seriously.

## Reporting a vulnerability

Please **do not** open a public issue for security problems. Use GitHub's
private vulnerability reporting on this repository (Security tab → Report a
vulnerability). Include steps to reproduce and the version affected.

## Scope

In scope: allow-list escapes (traversal, symlinks, case sensitivity on
Windows), token handling, audit-log leaks, pause bypass, bind-address
mistakes.

Out of scope: attacks that already require local access to the PC or the
config file (whoever can read `musebridge.toml` already has the token), and
Tailscale account compromise.

## Hardening checklist for users

- Bind only to `127.0.0.1` or your `100.x` Tailscale address. Never `0.0.0.0`.
- Keep `allowed_roots` as narrow as possible.
- Treat the token like a password; rotate with `musebridge init --force`.
- Pause access (`p` in the TUI) when you do not need it.
