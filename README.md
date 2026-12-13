# Booplet

A lightweight desktop client for your Beeper inbox, written in Rust on the Rune
UI toolkit. Linux first, macOS second. You get one unified inbox across your
Beeper networks, end-to-end encryption unlocked with your Beeper recovery code,
and a compact side-window layout.

See [PLAN.md](PLAN.md) for product constraints,
[docs/architecture.md](docs/architecture.md) for design and
[docs/STATUS.md](docs/STATUS.md) for progress.

## Builds

| Features | Data | Writes to the account |
|---|---|---|
| (none) | mock chats | none |
| `live` | your account | none beyond login/logout, device verification and key handling |
| `live,live-write` | your account | everything the UI offers: messages, reactions, receipts, inbox actions… |

All account writes sit in one feature-gated `live-write` transport module.
`scripts/check-readonly.sh` makes sure the default and `live` builds cannot write.

```console
cargo run -p booplet-rune                  # mock data
cargo run -p booplet-rune --features live  # your account, read-only
```

## Layout

```
crates/core      UI-agnostic: login, session/secrets, Matrix client, sync, room classification
crates/cli       `booplet` testing CLI
crates/ui-model  view models, mock fixtures and the live adapter
crates/ui-rune   the Rune desktop app (`booplet-rune`)
```

## Development

```console
nix develop
cargo test --workspace
cargo clippy --workspace --all-targets
scripts/check-readonly.sh
```

The toolchain comes from Nix; rustup is not used.

## CLI

The app has its own sign-in, so you don't need the CLI to use it.

```console
booplet login        # Beeper email + 6-digit code
booplet recover      # Beeper recovery code
booplet verify       # emoji verification against another of your devices
booplet status       # local session/E2EE state
booplet logout
booplet probe        # unauthenticated endpoint reachability check
```

It also has read-only diagnostics (`sync-report`, `inbox-report`, `inspect`,
`key-report`, `media-report`, `timeline-report`, `utd-watch`) and `import-keys`
for Element/Fractal room-key exports. Run `booplet help <command>` for details.

## Releases

Pushing a `v*` tag runs `.github/workflows/release.yml`, which builds a draft
release with `live,live-write,heic`:

- `booplet-<version>-linux-x86_64.tar.gz` needs the distro's `libheif1`
  (Debian/Ubuntu) or `libheif` (Fedora, Arch) package.
- `booplet-<version>-macos-aarch64.zip` bundles libheif inside `Booplet.app`.

Every code push to `main` also publishes the macOS app to the rolling `edge`
prerelease, and an installed `Booplet.app` updates itself from there. To install
it on a Mac:

```sh
curl -fsSL https://raw.githubusercontent.com/jonmast/booplet/main/scripts/mac-install | bash
```

Signing-key setup is covered in [docs/research/auto-update.md](docs/research/auto-update.md).

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
