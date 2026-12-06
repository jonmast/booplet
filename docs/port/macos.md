# macOS — the Rune app, packaging and signing

Status: **compile-checked for `aarch64-apple-darwin` from this Linux host; not
linked and not run.** The `.app` recipe, the menu/titlebar wiring and the smoke
checklist are written; the first link, launch, Keychain prompt and signed bundle
need a Mac (the user's smoke run below). Date: 2026-11-16.

Rune is the UI toolkit (`docs/decisions/ui-toolkit.md`). Core macOS work —
Keychain `SecretStore`, `directories` paths, `/proc` and D-Bus gating — landed
earlier and is documented in `docs/research/macos-port.md`; this file covers only
the UI and packaging half.

## What is in place

| Piece | Where | State |
| --- | --- | --- |
| Cmd/⌘ mapping | `crates/ui-rune/src/shortcuts.rs` (P7's table) + `mac.rs` | done, tested on both platform mappings |
| Native menu bar | `crates/ui-rune/src/mac.rs` (`MENU`, `run`) | done, macOS branch compile-checked |
| Titlebar band / traffic lights | `mac.rs` (`titlebar_band`, `body_height`) + `view/mod.rs` | done, unit- and runtime-tested; visual check needs a Mac |
| App entry point | `mac.rs::run`, called by `main.rs` | done; Linux path is exactly `rune::run` |
| `.app` assembly | `scripts/mac-app` | written; unrun on a Mac |
| Info.plist + placeholder icon | script + `crates/ui-rune/assets/AppIcon.png` | written |
| Cross-compile shell | `flake.nix` `.#macos-check` | reused unchanged; the checks below pass |
| Signing / notarization notes | this file | notes, no certificates here |
| Self-update (`edge` channel) | `crates/ui-rune/src/update/`, `.github/workflows/edge.yml`, `scripts/{ship,mac-install,update-keygen}` | written, unit-tested on Linux; never run on a Mac ([auto-update](../research/auto-update.md)) |

**There is no `rune-mac` crate** in the pinned Rune tree
(`vendor/rune/crates/{rune,rune-motion,rune-staging,rune-taffy}`). AppKit menus,
the titlebar, `Titlebar::traffic_lights`, `Cx::chrome_insets` and the platform
key mapping are all in `rune` itself (`src/native_menu/`, `src/window/titlebar.rs`,
`src/input/chord*.rs`), so the port needs no extra platform layer. The vendor
README's bump checklist still applies: a Rune bump re-verifies these APIs.

## Cmd mapping

Every command chord is written once, as Rune `Keybind`/`Chord` syntax with
`mod+…`, in `shortcuts::ROWS`. Rune resolves `mod` to ⌘ on macOS and Ctrl
elsewhere at both match time and label time, so the help sheet and the key
handling read the same table.

| Action | macOS | Linux | Where |
| --- | --- | --- | --- |
| Quick switch | ⌘K | Ctrl+K | `Action::Switch` |
| Find in conversation | ⌘F | Ctrl+F | `Action::FindInChat` (P11) |
| Search all chats | ⌘⇧F | Ctrl+Shift+F | `Action::GlobalSearch` (P11) |
| Keyboard shortcuts | ⌘/ | Ctrl+/ | `Action::Help` |
| Settings / accounts | ⌘, | Ctrl+, | `Action::Settings` |
| Next / previous chat | ⌘↓, ⌘↑ | Ctrl+↓, Ctrl+↑ | `Action::Cycle` |
| Next / previous recent | ⌃⇥, ⌃⇧⇥ | Ctrl+Tab, Ctrl+Shift+Tab | `Action::Recent` |
| Next / previous unread | ⌥↓, ⌥↑ | Alt+↓, Alt+↑ | `Action::Unread` |
| Jump to chat N | ⌘1…⌘9 | Ctrl+1…9 | `Action::ChatAt` |
| Older / newer page | Page Up/Down, Home, End | same | timeline rows |
| Close window / quit | ⌘W, ⌘Q | Ctrl+W, Ctrl+Q | `CloseWindow`, `Quit` |
| Composer's own | ⌘Z/⇧⌘Z, ⌘A, ⌘C/⌘X/⌘V, ⇧↩, ↩ | Ctrl+… | `When::Field`, never claimed |

Evidence that runs on Linux (`crates/ui-rune/tests/macos.rs`, 6 tests):

* every chord in `mac::MENU` parses to `super+…` on `KeyPlatform::Mac` and
  `ctrl+…` on Linux — the macOS menu item therefore gets ⌘K, not ⌃K;
* every menu item names an action that also exists in `shortcuts::ROWS`, with the
  same chord literal;
* the help sheet labels on macOS include `⌘K` (quick switch), `⌘F` (find), `⌘,`,
  `⌘/`, `⌘1`, `⌘W`, `⌘Q` (and `Ctrl+K` … on Linux); the assertion follows the
  table's rows rather than hard-coding which action owns ⌘F;
* clicking a menu item and pressing its chord apply the same state change.

What it cannot prove: a physical ⌘ key press. Rune derives `Mods` from the
build's keyboard, so on this Linux host the macOS half is proven by resolution,
labels and menu key equivalents. Step 3 of the smoke list is the real test.

## Native menu bar

Rune exposes AppKit menus as `rune::MenuItem` (`App::menu_item`,
`AppHandle::set_menu`). `mac::run` installs, once per process:

* **App menu** — `Keyboard Shortcuts` (⌘/), `Settings…` (⌘,), plus winit's
  standard About/Hide/Quit items. Quit stays AppKit's `terminate:` (⌘Q), which
  Rune also routes to `on_close`/`on_quit`.
* **Chat menu** — `Quick Switch…` (⌘K).
* **Edit** and **Window** — Rune's `App::standard_menus` (Undo/Redo/Cut/Copy/
  Paste/Select All, Minimize/Close). These are sent to the first responder, so a
  focused composer gets them, and Rune gives the key back to the view first.

Every custom item is `.keys_first()`: AppKit does not eat the chord before the
view. The shortcut table (and a focused text field) therefore behaves exactly as
it does on Linux, and a menu click is the same `Action` through the same
`shortcuts::apply`. Menu actions are plain `fn(&mut AppState, &mut Tx)` because
AppKit holds them for the app's lifetime.

Gaps (documented, not hidden): no File/Open, no Preferences *window* (Settings is
an in-window layer), no Dock menu, no custom About panel, no Services of our own,
no menu-item enable/disable state (items are always enabled; a click on ⌘1 with
fewer than N chats does nothing), and menu titles are not localized. The standard
items and the app menu are Rune's; the port only adds the three above.

## Titlebar and traffic lights

The window is configured with `Titlebar::new(28.0).traffic_lights(16.0, 8.0)`:
full-size content, so the traffic lights float over the view, and Rune keeps them
at (16, 8) across resizes and full screen. The view reserves exactly that band:

* `view::view` asks `Cx::chrome_insets()`, which the window fills with the real
  leading inset and titlebar height. It mounts `mac::titlebar_band` (28 pt, theme
  background, hairline divider, `.window_drag()`) above the shell and lays the
  shell body at `h - insets.height`. The inbox and chat start below the buttons
  instead of sliding under them; the whole band drags the window, and double-
  clicking it follows the System Settings titlebar action (Rune owns both).
* In full screen the insets become 0, so the band disappears and the shell uses
  the full height.
* On Linux the insets are 0 (native frame), so `body_height(h, 0) == h` and no
  band is mounted. That is why every golden is unchanged; it also means **the
  band has no Linux snapshot**. `tests/macos.rs` proves the arithmetic and, on a
  real runtime, sets a 28 pt inset and asserts the inbox starts below it; the
  visual check is smoke step 2.

## Building the bundle on a Mac

Prerequisites: macOS 11 or later, Xcode Command Line Tools (`xcode-select
--install`), a Rust toolchain (`rustup`), and `git`. Nix is not required on the
Mac. The C dependencies (`aws-lc-sys`, bundled SQLite) build with Apple's clang;
the `macos-check` shell only used Zig because this host has no Darwin compiler.

```sh
git switch main && git pull --ff-only
scripts/mac-app                     # cargo build --release, then dist/Booplet.app
open dist/Booplet.app
```

Other invocations:

```sh
scripts/mac-app --features live      # read-only live backend
scripts/mac-app --features live,live-write,heic
                                      # release shape (read-write); needs Homebrew libheif
scripts/mac-app --sign "Developer ID Application: …" --entitlements entitlements.plist
scripts/mac-app --no-build --open    # repackage/reopen an existing release binary
```

The script builds for the host architecture (Apple silicon on an M-series Mac).
For a universal app, build `--target x86_64-apple-darwin` and
`aarch64-apple-darwin` separately and merge with `lipo`; that path is untested.

Bundle layout:

```
dist/Booplet.app/Contents/
  Info.plist
  MacOS/booplet-rune
  Frameworks/                    # only with heic: libheif + its dylib closure
  Resources/AppIcon.icns         # from crates/ui-rune/assets/AppIcon.png
  _CodeSignature/                # ad-hoc signature
```

Info.plist keys the script writes: `CFBundleIdentifier` (default
`com.booplet.rune`; keep it stable — TCC/notarization/updates key on it),
`CFBundleExecutable`, `CFBundleName`/`DisplayName`, `CFBundleShortVersionString`
(from `git describe`, numeric-only) and `CFBundleVersion` (commit count),
`CFBundlePackageType=APPL`, `CFBundleIconFile=AppIcon`,
`LSApplicationCategoryType=public.app-category.social-networking`,
`LSMinimumSystemVersion=11.0`, `NSHighResolutionCapable=true`,
`NSSupportsAutomaticGraphicsSwitching=true`.

`dist/` is gitignored. The icon is a committed 512 px placeholder (blue tile,
white speech bubble); `--icon your-icon.png|.icns` replaces it without touching
the script.

### HEIC (bundled into the .app)

`--features heic` declares libheif's C API by hand (`timeline_heic.rs`), so
the compiler needs no headers or build script. **Linking** still needs a libheif
dylib that does not ship with macOS (ImageIO can decode HEIC, but this crate
calls libheif, not ImageIO). `scripts/mac-app` handles both halves:

```sh
brew install libheif
scripts/mac-app --features live,live-write,heic
```

When `heic` is in `--features`, the script adds `$(brew --prefix libheif)/lib`
to `LIBRARY_PATH` for the cargo invocation (override the prefix with
`BOOPLET_LIBHEIF_PREFIX`). After copying the executable it walks `otool -L` over
the binary and every copied dylib, copies the non-system closure (libheif,
libde265, x265, aom/dav1d, libwebp, openjpeg, …) into
`Contents/Frameworks`, rewrites each install name to
`@executable_path/../Frameworks/<name>` with `install_name_tool`, re-signs each
dylib (modifying a load command invalidates its signature on arm64), and only
then signs the bundle. A `--no-build` run bundles whatever the existing binary
actually links, so it stays correct when repackaging. `--no-bundle-libs` skips
the copy step.

The result runs on a Mac without Homebrew; the CI job verifies this by checking
that every load command is either a system library or a file inside
`Contents/Frameworks` before zipping. The ad-hoc signature is still local-only;
a distributed build needs the Developer ID flow below, and nested dylibs are
re-signed with the same identity.

## Cross-check (this host, Linux)

```sh
nix develop .#macos-check -c \
  cargo check -p booplet-rune --target aarch64-apple-darwin
#    Finished `dev` profile ... in 1m 54s (exit 0, first run from an empty tree)

nix develop .#macos-check -c \
  cargo check -p booplet-rune --features live --target aarch64-apple-darwin
#    Finished `dev` profile ... (exit 0; 14 matrix-sdk crates in the Darwin tree)

nix develop .#macos-check -c \
  cargo check -p booplet-rune --features heic --target aarch64-apple-darwin
#    Finished `dev` profile ... (exit 0; check does not link libheif)
```

Cross-target artefacts: ~464 MB in `target/aarch64-apple-darwin`. No new shell
packages were needed: it already carries the official Rust 1.99.1 toolchain with
the Darwin std and the Zig C wrappers for `aws-lc-sys`/`blake3`. `cargo check` does
not link, so it cannot catch a missing framework, a wrong `@rpath`, an Info.plist
mistake or an AppKit runtime problem — everything below still needs the Mac.

## Signing and notarization

### Local development (what the script does)

Ad-hoc signature (`codesign --force --sign -`). The app launches from Finder or
`open`; a locally built bundle has no quarantine flag and Gatekeeper does not
challenge it. It is not a distribution signature: another Mac will refuse it
after copying, and notarization does not accept it.

### Distribution

1. Enrol in the Apple Developer Program and create a **Developer ID Application**
   certificate; install it in the login keychain.
2. `security find-identity -v -p codesigning` → copy the exact identity string.
3. Build and sign with the hardened runtime and a secure timestamp:

   ```sh
   scripts/mac-app --sign "Developer ID Application: Name (TEAMID)"
   ```

   The script adds `--options runtime --timestamp` for any identity other than
   `-`. No entitlements file is needed for the current app: it is **not
   sandboxed**, so the login Keychain is reachable without
   `keychain-access-groups`, and Metal shader compilation needs no JIT
   entitlement. If you later sandbox it (App Store) or add microphone access for
   voice notes, add the matching entitlements with `--entitlements`.

4. Notarize and staple:

   ```sh
   ditto -c -k --keepParent dist/Booplet.app dist/Booplet.zip
   xcrun notarytool submit dist/Booplet.zip \
     --keychain-profile "beeper-notary" --wait
   xcrun stapler staple dist/Booplet.app
   spctl -a -vvv dist/Booplet.app     # accepted, source=Notarized Developer ID
   ```

   `notarytool` credentials live in a keychain profile
   (`xcrun notarytool store-credentials beeper-notary --apple-id … --team-id …`);
   never commit them.

5. Archive the stapled `.app` (or a `.dmg`/`.zip` of it) — the ticket is inside
   the bundle after `stapler`.

Notes:

* The bundle id and the Developer ID team must stay the same across releases;
  changing either resets TCC permissions and notarization history.
* Keychain items use service `booplet` and account `{key}|{canonical data
  dir}` (see `docs/research/macos-port.md`). They are **not** keyed by bundle id,
  so the data dir matters: a different `BOOPLET_DATA_DIR` is a different
  item. On the first start of a Booplet build, `core::migrate` moves the
  `beeper-lite` data dir to `booplet` and copies the Keychain item from the old
  service to the new one (then deletes the old item).
* Auto-update is the in-app Rust updater, not Sparkle; see "Updates" below and
  `docs/research/auto-update.md`. A login item is not implemented.

## Updates (the `edge` channel)

The owner's Mac runs CI builds, not local ones: every push to `main` that
touches code builds `Booplet.app` on `macos-15` (`.github/workflows/edge.yml`),
signs the zip's hash with the release Ed25519 key, and replaces `latest.json` on
the rolling `edge` prerelease. The app (built with the `self-update` feature
and `BOOPLET_UPDATE_CHANNEL=edge`) checks 20 s after launch, hourly, and when the
window is focused and the last check is over 10 minutes old. It downloads,
verifies the signature, hash, bundle id and build, unpacks beside the installed
app, and shows **Update** in the inbox header and **Restart to update** in
Settings → About. A click swaps the bundle (`renamex_np` `RENAME_SWAP`) and
relaunches; otherwise the swap happens when the app quits.

```sh
# Linux, once: key + secret (+ optional stable code-signing identity)
scripts/update-keygen [--codesign-cert]      # prints the gh secret commands
# Linux, every time
scripts/ship [--watch]
# Mac, once
curl -fsSL https://raw.githubusercontent.com/jonmast/booplet/main/scripts/mac-install | bash
```

Requirements on the Mac: the app must live in a folder this user can write
(`/Applications` for an admin account, else `scripts/mac-install --dir
~/Applications`) and must not be translocated (a browser-downloaded copy opened
in place is; `mac-install` uses `curl`, which does not quarantine). With an
ad-hoc signature each update is a new app to the Keychain, which asks once
more for the session item; the optional self-signed identity
(`MACOS_SIGNING_P12`) keeps the designated requirement stable across builds.

A local `scripts/mac-app` build has no channel, so it never updates itself (set
`BOOPLET_UPDATE_CHANNEL=edge` and add `--features …,self-update` to try the
updater against the published channel).

## Smoke checklist (run on the Mac)

Build the release shape first (`brew install libheif && scripts/mac-app --features live,live-write,heic`), and
the plain mock build (`scripts/mac-app`) for the visual checks. Tick each item;
failures are the first real data this port gets on AppKit.

1. **It builds and opens.** `scripts/mac-app` exits 0 and prints the bundle; the
   ad-hoc `codesign --verify` passes. `open dist/Booplet.app` shows one window
   (about 1340×900, minimum 360×480), the Dock icon, and no log noise in Console
   for `booplet-rune`.
2. **Titlebar.** The traffic lights sit in the 28 pt band, clear of the inbox and
   the chat; dragging the band moves the window; double-clicking it zooms (per
   System Settings). Resize to 360 pt wide and back. Full screen (⌃⌘F) removes
   the band and gives the content the full height; leaving it restores the band.
3. **Shortcuts with ⌘.** ⌘K opens/closes the switcher; ⌘F finds in the open chat
   and ⌘⇧F searches all chats (Enter/⇧Enter walk hits); ⌘, opens Settings; ⌘/
   opens the shortcut sheet and Escape closes it; ⌘1…⌘9 open chats; ⌘↑/⌘↓ step
   the filter; ⌃⇥/⌃⇧⇥ walk recent chats; ⌥↑/⌥↓ step unread; ⌘W closes and ⌘Q
   quits. With the composer focused, ⌘Z / ⌘A / ⌘C / ⌘V and ⇧↩ stay in the draft
   while ⌘↑/⌘↓ still change chat.
4. **Menu bar.** The app menu shows Keyboard Shortcuts and Settings…; Chat shows
   Quick Switch…; Edit and Window work while the composer has focus (Undo, Copy,
   Paste, Select All, Minimize, Close). Clicking each custom item does what its
   chord does. There is no duplicate ⌘K in two menus.
5. **First launch is the sign-in sheet.** The release is a live build
   (`scripts/mac-app --features live,live-write`); it has no mock data and no env
   var to switch back. With no stored session — or a broken one — the app opens
   the sign-in sheet: enter the account email, then the 6-digit code Beeper
   emails you, then the recovery code to unlock encrypted messages (or **Skip
   for now**). Signing in replaces any stored session and its local stores. The
   session is kept in the Keychain (service `booplet`, account
   `{key}|{canonical data dir}`); the emailed and recovery codes are never stored
   or logged. Recovery unlock can take a few minutes — let it finish.
6. **Signed in.** One Keychain prompt ("… wants to access key … in your
   keychain") or an item created on first save; choose **Always Allow**; the
   inbox fills from the live account. Quit and relaunch: no second prompt and no
   sheet. This is the read-write build (`live-write`), so everything you do — sending,
   reacting, archiving, reading — happens on the real account. Agents never run
   it. Linking chat networks
   (WhatsApp etc.) is not available in the live app yet.

   A plain `scripts/mac-app` build (no features) is still the deterministic
   mock, and remains the build for the visual checks below: 1,000 mock chats,
   media/emoji/stickers render, the emoji picker inserts glyphs. Emoji are
   colour (Apple Color Emoji via CoreText), including flags and skin tones. The
   known family ZWJ glyph is monochrome because of the font artwork (see
   `docs/architecture.md` §10), not a Mac regression.
7. **Resize across the breakpoint.** Drag the window through 700 pt in both
   directions: the sidebar slides in/out at 700, the chat never loses the
   composer, no stale "compact" pin survives a re-widen. Try 400 pt narrow and
   1400 pt wide; open the chat info panel (i) at both widths (dock vs sheet).
8. **Emoji and text at Retina.** On a 2x display check text, emoji and the
   emoji picker are crisp (no half-pixel hairlines); optionally compare with
   the non-live build's `target/release/booplet-rune --snap` (a live build
   refuses every headless tooling flag with exit 2) — the offscreen renderer is
   not a compositor, so treat the screenshot as reference, not proof.
9. **Quit/relaunch keeps the last chat.** Open a chat that is not the first row,
   ⌘Q, relaunch: the same chat opens. `~/Library/Application
   Support/booplet/ui-state.json` contains `last_chat` for it.
10. **Settings persist.** Change theme (Light/Dark), accent and density, quit,
    relaunch: they are restored and there is no width/mode in
    `~/Library/Application Support/booplet/ui-settings.json`.
11. **No crash on the media surfaces.** Open a photo in the lightbox, zoom, close;
    play a voice note and a video if the mock offers the controls; the window
    stays responsive and idle CPU drops to zero after the close (Activity
    Monitor, or Rune's own idle line at debug level).
12. **Record the gaps.** Note anything that differs from the Linux screenshots
    (font metrics, spacing, emoji baseline, focus rings). These are the first
    AppKit observations; none of them can be produced on the Linux host.

If a step fails, the smallest useful artefact is a Console excerpt for
`booplet-rune` plus the exact window size — not a screenshot of the whole
desktop.

## Unverified / known gaps

* **Not linked, not run.** Metal (`wgpu` custom backend), winit's AppKit loop,
  `native_menu` installation, `keyring`'s Keychain calls, the Info.plist and the
  ad-hoc signature are compile-checked or written, never executed.
* **No Linux snapshot of the titlebar band**; it exists only where the platform
  reports insets (`cfg`-free and data-driven: unit-tested arithmetic plus a
  runtime test that sets a 28 pt inset and checks the shell moved down).
* **`scripts/mac-app` has never run on a Mac.** Its `sips`/`iconutil`/`plutil`/
  `codesign` calls follow their documented interfaces; the icon path is
  reproducible but unexercised.
* **Sign-in not exercised live.** In-app email → code → recovery is implemented
  and covered by wiremock/fake-backend tests, but no agent has run it against a
  live Beeper account; the owner tests it. Recovery unlock can take a few
  minutes. The live app cannot link chat networks (WhatsApp etc.) yet. No
  notifications (P11's `Desktop` seam is a no-op), no login item, no Dock/URL
  handles. The self-updater is written but has never run on a Mac.
* HEIC is compiled in for release builds from Homebrew libheif and the closure
  is bundled (see above), but the bundled `libheif` path has not been launched on
  a Mac yet; the CI job's `otool`/`codesign` checks are the only evidence so far.
  Video/voice playback uses the port's Rust paths and is only proven on Linux.
* Universal binary, Intel Macs and macOS 26 Liquid Glass are untested. Minimum is
  11.0 per Rune's own `macos.11.0` build target.
* The Darwin cross-check is a local gate only: no CI job runs it yet (the
  `rust-overlay` toolchain closure is ~1.4 GB on a stock runner). It also does not link, so it cannot catch an AppKit link error.
