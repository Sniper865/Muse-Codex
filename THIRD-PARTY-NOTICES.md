# Third-party notices

## cloudflared (Cloudflare Tunnel client)

Muse Codex's built-in tunnel uses **cloudflared**, the open-source
Cloudflare Tunnel client, licensed under the **Apache License 2.0**
(https://github.com/cloudflare/cloudflared/blob/master/LICENSE).

cloudflared is **not bundled** in the release zip. On first use of the
tunnel, Muse Codex downloads the pinned official Windows binary
(v2026.12.2) from Cloudflare's GitHub releases and verifies it against
the SHA-256 checksum published by Cloudflare for that release before
running it. The downloaded `cloudflared.exe` sits next to
`musecodex.exe`; delete it any time and it will be re-downloaded and
re-verified on next use.
