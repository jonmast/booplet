# macOS

macOS is the second target after Linux. CI builds, links and packages
`Booplet.app` for Apple silicon on `macos-15`. A full session on a real Mac
(launch, Keychain, sign-in, the self-updater) is not yet verified; see
[Known gaps](#known-gaps).

Platform-neutral core work (Keychain `SecretStore`, `directories` paths, no
`/proc` or D-Bus on macOS) is described in
[docs/research/macos-port.md](../research/macos-port.md). The self-updater is
described in [docs/research/auto-update.md](../research/auto-update.md).

## How it works

Rune owns the AppKit window, menus and event loop. There is no separate macOS
platform crate: menus (`native_menu/`), the titlebar and the key mapping are in
`vendor/rune/crates/rune`. A Rune bump must re-check these APIs.

`crates/ui-rune/src/mac.rs` is the thin macOS layer. `main.rs` calls `mac::run`;
on Linux that is exactly `rune::run`.

### ⌘ mapping

Every command chord is written once as `mod+…` in
`crates/ui-rune/src/shortcuts/table.rs`. Rune resolves `mod` to ⌘ on macOS and
Ctrl elsewhere, for both key matching and labels. So ⌘K is quick switch, ⌘F
find, ⌘, settings, ⌘/ the shortcut sheet, ⌘1…⌘9 jump to a chat, ⌘W and ⌘Q close
and quit. Chords written as `ctrl+…` or `alt+…` stay ⌃ and ⌥ (⌃⇥ recent chats,
⌥↑/⌥↓ unread). The full list is in the in-app sheet and is remappable in
Settings → Shortcuts.

`crates/ui-rune/tests/macos.rs` proves on Linux that menu chords resolve to ⌘ on
macOS and Ctrl on Linux, that each menu item matches its shortcut row, that the
help sheet shows ⌘ labels, and that a menu click and its chord do the same thing.
It cannot prove a physical ⌘ press.

### Menu bar

`mac::MENU` adds:

- **App menu:** Keyboard Shortcuts (⌘/), Settings… (⌘,), plus the standard
  About, Hide and Quit.
- **Chat:** Quick Switch… (⌘K), Archive Chat (⌘E), Show Archive (⌘;), Focus
  Inbox (⌘0).
- **Edit** and **Window:** Rune's `App::standard_menus`. They go to the first
  responder, so a focused composer gets Undo, Copy, Paste and Select All.

Custom items are `keys_first`: the view's shortcut table sees the chord before
AppKit, so behaviour matches Linux. Items are always enabled and not localized.
There is no File menu, Dock menu, custom About panel or Preferences window
(Settings is an in-window layer).

### Titlebar

The window uses full-size content with `Titlebar::new(28.0).traffic_lights(16.0,
8.0)`. The view reads `Cx::chrome_insets()` and mounts `mac::titlebar_band` (a
28 pt draggable strip) above the shell, so the inbox and chat start below the
traffic lights. In full screen, and on Linux, the insets are 0 and no band is
drawn. That is why there is no Linux golden of the band.

### Secrets, data and the Dock

- Session secrets go to the login Keychain: service `booplet`, account
  `{key}|{canonical data dir}`. They are keyed by data dir, not bundle id, so a
  different `BOOPLET_DATA_DIR` is a different item. Email and recovery codes are
  never stored.
- Data lives in `~/Library/Application Support/booplet/` (including
  `ui-state.json` and `ui-settings.json`).
- There is no status-bar item. With Close to tray on, closing hides the window
  and the Dock icon brings it back.
- Desktop notifications are not delivered on macOS yet. Start on login writes
  an XDG autostart entry only; there is no macOS login item.

## Installing (the `edge` channel)

The normal way to run Booplet on a Mac is the CI build, not a local one.

```sh
curl -fsSL https://raw.githubusercontent.com/jonmast/booplet/main/scripts/mac-install | bash
```

`scripts/mac-install` installs into `/Applications` (or `--dir ~/Applications`
for a non-admin account; `--channel stable` for the latest tagged release). It
downloads with `curl`, which does not set the quarantine flag, so Gatekeeper
does not block the ad-hoc signed app and the app is not translocated. The app
must live in a folder the user can write, or it cannot update itself.

After that the app updates itself:

- Every code push to `main` runs `.github/workflows/edge.yml`. It builds
  `live,live-write,heic,self-update` with `BOOPLET_UPDATE_CHANNEL=edge` on
  `macos-15`, signs the zip's hash with the release Ed25519 key and replaces
  `latest.json` on the rolling `edge` prerelease.
- The app checks 20 s after launch, hourly, and on focus when the last check is
  over 10 minutes old. It verifies the signature, hash, bundle id and build,
  unpacks beside the installed app, and offers **Update** in the inbox header and
  **Restart to update** in Settings → About. Otherwise it swaps the bundle at
  quit.
- With an ad-hoc signature every update is a new app to the Keychain, which asks
  again for the session item. The optional self-signed identity
  (`MACOS_SIGNING_P12`) keeps the designated requirement stable.

From Linux:

```sh
scripts/update-keygen [--codesign-cert]   # once: key pair, prints the gh secret commands
scripts/ship [--watch]                     # push main; edge builds and publishes
```

Tagged releases (`.github/workflows/release.yml`) build the same `.app` with
`live,live-write,heic` into a draft release and feed the `stable` channel.

## Building locally on a Mac

Needs macOS 11+, Xcode Command Line Tools, a Rust toolchain (`rustup`) and
`git`. Nix is not needed on the Mac; Apple's clang builds the C dependencies.

```sh
scripts/mac-app                                    # mock build → dist/Booplet.app
scripts/mac-app --features live                    # read-only live
brew install libheif
scripts/mac-app --features live,live-write,heic    # release shape (read-write)
scripts/mac-app --no-build --open                  # repackage the existing binary
scripts/mac-app --help                             # all options
```

The script builds for the host architecture. A universal binary (`lipo` of
`x86_64` and `aarch64`) is untested. A local build has no update channel, so it
never replaces itself; add `self-update` and set `BOOPLET_UPDATE_CHANNEL=edge` to
try the updater.

Bundle layout:

```
dist/Booplet.app/Contents/
  Info.plist
  MacOS/booplet-rune
  Frameworks/            # only with heic: libheif and its dylib closure
  Resources/AppIcon.icns # from crates/ui-rune/assets/AppIcon.png (placeholder)
  _CodeSignature/
```

Info.plist sets `CFBundleIdentifier` (default `com.booplet.rune`), the version
from `git describe` and the build number from the commit count,
`LSMinimumSystemVersion=11.0` and `NSHighResolutionCapable`. Keep the bundle id
and the signing team stable: TCC permissions, notarization history and the
updater key on them. `--icon` replaces the placeholder icon. `dist/` is
gitignored.

### HEIC

`--features heic` calls libheif (not ImageIO), which macOS does not ship. With
`heic` the script links Homebrew's libheif (`BOOPLET_LIBHEIF_PREFIX` overrides
the prefix), copies its non-system dylib closure into `Contents/Frameworks`,
rewrites install names to `@executable_path/../Frameworks/`, and re-signs each
dylib before signing the bundle. The result runs without Homebrew; CI checks
every load command is a system library or inside the bundle.
`--no-bundle-libs` skips the copy.

## Signing and notarization

`scripts/mac-app` signs ad-hoc (`--sign -`) by default. That launches locally but
is refused on another Mac and by notarization.

For distribution:

1. Create a **Developer ID Application** certificate and install it in the login
   keychain. Find its name with `security find-identity -v -p codesigning`.
2. `scripts/mac-app --features live,live-write,heic --sign "Developer ID
   Application: Name (TEAMID)"`. A named identity gets `--options runtime
   --timestamp`. A self-signed identity needs `--no-hardened-runtime`, because
   library validation would refuse the bundled libheif.
3. No entitlements are needed: the app is not sandboxed, and Metal needs no JIT
   entitlement. Sandboxing or microphone access would need `--entitlements`.
4. Notarize and staple:

   ```sh
   ditto -c -k --keepParent dist/Booplet.app dist/Booplet.zip
   xcrun notarytool submit dist/Booplet.zip --keychain-profile "booplet-notary" --wait
   xcrun stapler staple dist/Booplet.app
   spctl -a -vvv dist/Booplet.app   # source=Notarized Developer ID
   ```

   Store the credentials once with `xcrun notarytool store-credentials`; never
   commit them.

## Cross-check from Linux

```sh
nix develop .#macos-check -c cargo check -p booplet-rune --target aarch64-apple-darwin
nix develop .#macos-check -c cargo check -p booplet-rune --features live --target aarch64-apple-darwin
```

The `macos-check` shell in `flake.nix` uses Zig as the Darwin C compiler. It only
type-checks: it cannot catch link, Info.plist or AppKit runtime errors. It is a
local gate; CI does not run it (the toolchain closure is ~1.4 GB). The
`macos-15` jobs in `edge.yml` and `release.yml` are the link check.

## Smoke checklist (on a Mac)

Use the release shape for sign-in and the mock build (`scripts/mac-app`) for
visual checks. If a step fails, capture a Console excerpt for `booplet-rune` and
the window size.

1. **Opens.** One window (default 1340×900, minimum 360×480), Dock icon, no
   Console noise.
2. **Titlebar.** Traffic lights sit in the band, clear of the content. Dragging
   the band moves the window; double-click follows System Settings. Full screen
   removes the band; leaving restores it.
3. **⌘ shortcuts.** ⌘K, ⌘F, ⌘⇧F, ⌘,, ⌘/, ⌘1…⌘9, ⌘↑/⌘↓, ⌃⇥, ⌥↑/⌥↓, ⌘W, ⌘Q.
   In the composer, ⌘Z/⌘A/⌘C/⌘V and ⇧↩ stay in the draft.
4. **Menu bar.** Each custom item does what its chord does. Edit and Window work
   with the composer focused.
5. **Sign-in.** A live build with no stored session opens the sign-in sheet:
   email, emailed 6-digit code, then the recovery code (or **Skip for now**).
   Recovery unlock can take a few minutes. The release shape writes to the real
   account; agents never run it.
6. **Keychain.** One prompt on first save; choose **Always Allow**. Relaunch: no
   prompt, no sheet.
7. **Resize.** Cross the 700 pt breakpoint both ways: the sidebar slides in and
   out and the composer stays. Check the chat info panel narrow and wide.
8. **Retina.** Text, colour emoji and the emoji picker are crisp.
9. **Persistence.** Quit and relaunch: the last chat reopens; theme, accent and
   density are restored.
10. **Media.** Lightbox zoom, voice note and video play; idle CPU returns to
    zero after closing.
11. **Gaps.** Note font metrics, spacing or focus-ring differences from Linux.

## Known gaps

- Not yet verified on a real Mac: launch, Metal rendering, the native menu,
  Keychain access, live sign-in, the self-updater swap and `mac-install`.
- No desktop notifications, status-bar item, login item, Dock menu or URL
  handler.
- Adding or linking chat networks is not available in live builds (same as
  Linux).
- Intel Macs, universal binaries and newer macOS visual styles are untested.
