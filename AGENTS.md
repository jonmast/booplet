# Agent Instructions

Booplet: Beeper desktop client in Rust (`crates/core`, `crates/cli`,
`crates/ui-model`, `crates/ui-rune`; Rune is the only UI). Read-only by default:
the default build is mock data and a `live` build reads the real account. The
`live-write` build is the full read-write client (every account write the UI
offers), and agents never run it against the real account. Product constraints
live in [PLAN.md](PLAN.md); progress in [docs/STATUS.md](docs/STATUS.md).
Standing rules (one live process via `/tmp/blqa/live.lock`, disk, subagents) are
in [docs/AGENT-RULES.md](docs/AGENT-RULES.md).

## Build and check

Run inside `nix develop` (the Nix toolchain; rustup is not used):

```bash
cargo fmt --check
cargo test --workspace
cargo clippy --workspace --all-targets
scripts/check-readonly.sh
# Every crates/*/src file must be declared by a `mod`; a file a split forgot to
# declare is never compiled and its tests vanish silently (booplet-8zm).
scripts/qa/check-orphan-modules.sh
# The composer's live-write unit tests: `--workspace` compiles the hand-offs out.
cargo test -p booplet-rune --features live-write --lib
```

`cargo fmt --check` covers the workspace crates only. Do not run `cargo fmt --all`: it
also walks the vendored Rune path dependencies under `vendor/`, which keep upstream's
formatting, and would rewrite them.

`check-readonly.sh` must exit 0. It enforces the shape of the split: every
mutating Matrix API (sends, reactions, typing, receipts/read markers, edits,
redactions, account-data/tags, leave, room creation) must sit in the single
feature-gated `live-write` transport module, and the feature must be off by
default, so the default and `live` builds cannot write. New writes the UI needs
belong in that gated module; never add an ungated write to make a test pass.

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
