# Agent Instructions

Booplet: Beeper desktop client in Rust (`crates/core`, `crates/cli`,
`crates/ui-model`, `crates/ui-rune`; Rune is the only UI). The default and `live`
builds are read-only; the `live-write` build is the full read-write client, and
agents never run it against the real account. Product constraints live in
[PLAN.md](PLAN.md); progress in [docs/STATUS.md](docs/STATUS.md). Standing rules
(one live process via `/tmp/blqa/live.lock`, disk, subagents) are in
[docs/AGENT-RULES.md](docs/AGENT-RULES.md).

## Build and check

Run inside `nix develop` (the Nix toolchain; rustup is not used):

```bash
cargo fmt --check
cargo test --workspace
cargo clippy --workspace --all-targets
scripts/check-readonly.sh
```

`cargo fmt --check` covers the workspace crates only. Do not run `cargo fmt --all`: it
also walks the vendored Rune path dependencies under `vendor/`, which keep upstream's
formatting, and would rewrite them.

`check-readonly.sh` must exit 0. It enforces that every account write (sends,
reactions, typing, receipts/read markers, edits, redactions, account-data) sits
in feature-gated `live-write` code, so the default and `live` builds cannot
write. New writes the UI needs belong in that gated code (see booplet-sr9);
never add an ungated write to make a test pass.

## Issue tracking

This repo uses Beads (`bd`) for all task tracking — no markdown TODO lists.

```bash
bd ready                 # unblocked work
bd update <id> --claim   # claim atomically
bd close <id>            # finish
bd prime                 # full workflow context
```

Report changes, validation and issue status at handoff; commit, push and
`bd dolt push` only when asked.
