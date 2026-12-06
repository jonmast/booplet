# Booplet

Booplet — a lightweight client for your Beeper inbox.

A lightweight, Beeper-native desktop client for Linux (macOS second) in Rust,
built on the Rune UI toolkit: one unified inbox across your Beeper networks,
end-to-end encryption unlocked with your Beeper recovery code, and a compact
side-window layout — at a fraction of Beeper Desktop's memory.

- Binding constraints and product direction: [PLAN.md](PLAN.md)
- Research: [docs/research/02-beeper-protocol.md](docs/research/02-beeper-protocol.md),
  [docs/research/03-tech-stack.md](docs/research/03-tech-stack.md)
- Current progress and measurements: [docs/STATUS.md](docs/STATUS.md)

## Builds and account writes

| Features | Data | Writes to the account |
|---|---|---|
| (none) | mock chats | none — tests, goldens and headless tooling |
| `live` | your account | none: read-only (only login/logout, device verification and key handling) |
| `live,live-write` | your account | everything the UI offers, when you do it: messages, reactions, receipts, inbox actions… |

Every account write lives in feature-gated code, and
`scripts/check-readonly.sh` greps the source so the default and `live` builds
cannot write: a mutating Matrix API may appear only in the `live-write`
transport module, and the feature is off by default.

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
booplet verify       # emoji verification against another of your devices
booplet status       # local session/E2EE state
booplet logout
booplet probe        # unauthenticated endpoint reachability check
```

Read-only diagnostics: `sync-report`, `inbox-report`, `inspect`, `key-report`,
`media-report`, `timeline-report`, `utd-watch`; `import-keys` imports an
Element/Fractal room-key export (`booplet help <command>`). The app has its own sign-in, so the CLI is not needed to use it.

## Release builds

`v*` tags (and manual `workflow_dispatch` runs) build the Rune app in
`.github/workflows/release.yml`, compiled with `live,live-write,heic` and
published as a draft release:

- `booplet-<version>-linux-x86_64.tar.gz` — a dynamically linked binary. HEIC
  stills link the distro's **libheif1**, so that package is required to start
  the release binary (Debian/Ubuntu: `apt install libheif1`; Fedora: `libheif`;
  Arch: `libheif`); it pulls its own codec dependencies (libde265, x265, …).
- `booplet-<version>-macos-aarch64.zip` — `Booplet.app` with libheif and its
  non-system dylib closure inside `Contents/Frameworks`, so it does not need
  Homebrew on the target Mac.

The build never starts the app or talks to an account. `live-write` is compiled
in to match the feature set the owner runs; see "Builds and account writes" above.

### macOS auto-update (`edge`)

Every push to `main` that touches code also builds the macOS app into the
rolling `edge` prerelease (`.github/workflows/edge.yml`) with a signed
`latest.json`; an installed `Booplet.app` updates itself from it (Settings →
About → Updates, or the **Update** pill in the inbox header). From Linux,
`scripts/ship` pushes `main`; on the Mac, install once with:

```sh
curl -fsSL https://raw.githubusercontent.com/jonmast/booplet/main/scripts/mac-install | bash
```

One-time key setup (`scripts/update-keygen`, the `BOOPLET_UPDATE_SIGNING_KEY`
secret) and the design are in
[docs/research/auto-update.md](docs/research/auto-update.md). Tagged releases
carry the same signed manifest for the `stable` channel once the secret is set.

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
