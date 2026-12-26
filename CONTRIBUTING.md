# Contributing to MuseBridge

Thanks for helping. MuseBridge is security-sensitive software: a bug here can
expose someone's files. Please keep that in mind.

## Ground rules

- **Read-only stays read-only** until the v0.2 approval design in
  `docs/ARCHITECTURE.md` is implemented. Do not add write/delete/execute
  endpoints without a design discussion in an issue first.
- Every path-handling change needs a test (allow-list, `..`, symlinks).
- Never log tokens or file contents.
- Keep dependencies minimal; justify new ones in the PR.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

CI runs the same checks on Linux and Windows.

## Pull requests

Small, focused PRs with tests. Describe the threat you considered, not just
the feature you added.
