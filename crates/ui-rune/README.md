# booplet-rune

The Rune port of Booplet: inbox, virtualised timeline, multi-line composer,
Ctrl+K switcher and the responsive shell.

- Architecture, conventions, verification and the parallel work packages:
  [`docs/port/rune-port.md`](../../docs/port/rune-port.md)
- Why Rune: [`docs/decisions/ui-toolkit.md`](../../docs/decisions/ui-toolkit.md)
- Bake-off numbers and screenshots: [`docs/experiments/rune/REPORT.md`](../../docs/experiments/rune/REPORT.md)

```sh
# tests (mock; no display, session or network)
nix develop -c cargo test -p booplet-rune -p booplet-ui-model

# golden snapshots + motion sheet + trace lint
scripts/qa/rune-snap.sh

# one frame at a virtual time
target/debug/booplet-rune --snap out.png --size 400x900 --scale 2 --at 0.4
```

Mock by default: the plain build has 1,000 mock chats, all headless tooling
(`--snap`, `--strip`, `--trace`, `--script`, `--scene`) and all tests. CI and the
goldens use it.

`--features live` is the real app. It is always live — there is no env var to
switch it back to mock, and mock fixtures, photos, the stream, add-account flows,
QR and scenes are not compiled in; the tooling flags exit 2. With no stored
session (or a broken one) it opens the sign-in sheet: email → 6-digit code from
Beeper → recovery code to unlock encrypted messages, or **Skip for now**. The
session is kept in the Keychain (macOS) / Secret Service (Linux); sign-in codes
are never stored or logged. Recovery unlock can take a few minutes. A `booplet`
CLI login is not needed for the app.

`live-send` is off by default and must never be run by an agent
(`scripts/check-readonly.sh`). The release adds it:
`--features live,live-send`. Linking chat networks (WhatsApp etc.) is not
available in the live app yet.
