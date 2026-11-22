# Booplet

Booplet — a lightweight client for your Beeper inbox.

A lightweight, Beeper-native Linux desktop client (Rust). Phase 1 is a
**read-only spike**: prove Beeper login, recovery-code verification, Simplified
Sliding Sync over the full account, bridge-state/account classification, inbox
semantics and E2EE decryption, then measure startup time and memory.

- Binding constraints and product direction: [PLAN.md](PLAN.md)
- Research: [docs/research/02-beeper-protocol.md](docs/research/02-beeper-protocol.md),
  [docs/research/03-tech-stack.md](docs/research/03-tech-stack.md)
- Current progress and measurements: [docs/STATUS.md](docs/STATUS.md)

## Read-only guarantee

The live account is **never** mutated: no sends, reactions, typing, receipts or
read markers, edits, redactions, room changes or account-data writes. Only the
login/logout calls and the device-key upload inherent in recovery-code
verification are writes. `scripts/check-readonly.sh` greps the source for
forbidden APIs.

## Layout

```
crates/core      UI-agnostic: login, session/secrets, Matrix client, sync, report,
                 room classification (network / DM / infra) and inbox precedence
crates/cli       `booplet` testing CLI (login, recover, sync-report, status, logout, probe)
crates/ui-model  plain view models, mock fixtures and the read-only live adapter
crates/ui-rune   the Rune desktop app (`booplet-rune`), the only UI
```

The GTK app (`crates/app`, `booplet-gtk`) was removed once Rune reached parity;
`booplet-rune` is the app users install as "booplet".

## Development

```console
nix develop
cargo test --workspace
cargo clippy --workspace --all-targets
scripts/check-readonly.sh
```

Use the devshell's Rust toolchain (Nix-managed; rustup is not used). The shared
`CARGO_TARGET_DIR` is `./target`, per PLAN.md.

## CLI

```console
booplet login        # Beeper email + 6-digit code (interactive)
booplet recover      # Beeper recovery code, hidden input
booplet sync-report  # read-only sync + classification + timing/RSS report
booplet status       # local session/E2EE state
booplet logout
booplet probe        # unauthenticated endpoint reachability check
```

`booplet sync-report --json` prints machine-readable output.

## Release builds

`v*` tags (and manual `workflow_dispatch` runs) build the Rune app in
`.github/workflows/release.yml`, compiled with `live,live-send,heic` and
published as a draft release:

- `booplet-<version>-linux-x86_64.tar.gz` — a dynamically linked binary. HEIC
  stills link the distro's **libheif1**, so that package is required to start
  the release binary (Debian/Ubuntu: `apt install libheif1`; Fedora: `libheif`;
  Arch: `libheif`); it pulls its own codec dependencies (libde265, x265, …).
- `booplet-<version>-macos-aarch64.zip` — `Booplet.app` with libheif and its
  non-system dylib closure inside `Contents/Frameworks`, so it does not need
  Homebrew on the target Mac.

The build never starts the app or talks to an account. `live-send` is compiled
in to match the feature set the owner runs; see the read-only guarantee above.

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
