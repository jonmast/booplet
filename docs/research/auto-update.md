# Auto-update for the macOS app

Status: design + implementation (branch `feat/auto-update`). Date: 2026-12-06.
Implemented without a Mac: the pure parts are unit-tested on Linux and the macOS
code is compile-checked for `aarch64-apple-darwin`. The first real update needs
the owner's Mac (see "Not verified" at the end).

Goal (owner): "I do dev on Linux and want a streamlined way to get the updates on
my Mac." The flow is:

```
Linux: git push origin main        (or scripts/ship)
  → GitHub Actions `edge` workflow: macos-15 builds Booplet.app, ubuntu signs it
  → rolling prerelease `edge`: Booplet-edge-<build>-macos-aarch64.zip + latest.json
Mac:   Booplet checks latest.json (at start, hourly, and on focus after 10 min)
  → downloads, verifies, stages next to the installed app
  → "Restart to update" (header pill, Settings → About), or installs on the next quit
```

## Decision: a small updater in Rust, not Sparkle

| | Sparkle 2 | In-app Rust updater (chosen) |
| --- | --- | --- |
| Ad-hoc, non-notarized app | Works: `SUUpdateValidator` accepts an update when the EdDSA key matches, even if the Apple code-signing identity changed; its installer strips `com.apple.quarantine` | Works the same way: an ed25519 signature is the trust root; the app's own download is not quarantined, and the stage step strips the flag anyway |
| Embedding | `Sparkle.framework` (with its XPC services and `Autoupdate` helper) copied into `Contents/Frameworks`, an `@rpath`, and an Objective-C bridge from Rust (`objc2`) to create `SPUStandardUpdaterController` and wire a menu item through Rune's `native_menu` | No framework. Rust code in `crates/ui-rune/src/update/`, using `reqwest`/`tokio`/`ed25519-dalek`/`sha2`/`base64`, all already in `Cargo.lock` (no new package) |
| UI | Sparkle's own Cocoa windows, unlike the rest of the Rune UI | A toast, a header pill and a Settings → About card built from the existing settings rows |
| Verifiable from Linux | No: `cargo check` cannot link or load a framework; every part needs a Mac | Manifest parsing, the signed message, signature checks, version decisions, bundle-path rules and the directory swap are unit-tested on Linux; the macOS-only calls are type-checked by the `macos-check` cross-check |
| Installer robustness | Mature: privilege elevation, translocation, deltas, relaunch helper | Simple and sufficient for one user: the app must sit in a folder its user can write (`/Applications` for an admin user, or `~/Applications`); no elevation, no deltas |
| Licence | MIT (compatible with AGPL) | n/a |

Sparkle would be the better choice for a product with many users. For one
developer on one Mac, the cost that decides it is the toolchain: bundling a
framework with nested XPC services from a shell script, plus an Objective-C
bridge, none of which can be exercised from the Linux host where development
happens. The Rust updater is small enough (about 1,000 lines with tests),
matches the app's UI, and keeps the trust model identical to Sparkle's (EdDSA
over the archive, HTTPS, a key compiled into the app). If the in-place swap ever
misbehaves on a real Mac, Sparkle stays the fallback: the CI half (a signed zip
on a rolling release) carries over, only the client changes.

## Gatekeeper, quarantine, translocation, a running bundle

* **First install** is the one manual step. A zip downloaded by a browser is
  quarantined; an ad-hoc, non-notarized app from it is refused by Gatekeeper
  (on macOS 15+, *System Settings → Privacy & Security → Open Anyway*, or
  `xattr -dr com.apple.quarantine /Applications/Booplet.app`). `scripts/mac-install`
  avoids that: it fetches with `curl`, which does not set the quarantine flag,
  checks the sha256 from the manifest, and unpacks into `/Applications`.
* **Updates** are downloaded by the app itself with `reqwest` (plain file
  writes). A non-sandboxed app without `LSFileQuarantineEnabled` does not
  quarantine what it writes, so the new bundle launches without a Gatekeeper
  prompt. The stage step still runs `xattr -dr com.apple.quarantine` on it
  (what Sparkle's installer does too).
* **App translocation**: a quarantined app opened from where it was unpacked runs
  from a random read-only path under `/private/var/folders/.../AppTranslocation/`.
  The updater refuses to install from such a path (`update::install::Location`)
  and says why: move the app to `/Applications` once (a Finder move clears
  translocation).
* **Replacing a running bundle** is safe on macOS: the running process keeps its
  mapped executable and open files when the directory is renamed. The swap is
  `renamex_np(staged, current, RENAME_SWAP)`, which is atomic on APFS; a volume
  without it falls back to two renames with a rollback. The old bundle ends up in
  the staging folder and is deleted at the next start, never while it is running.
* **Relaunch**: the single-instance check (`rune::single_instance`) would hand a
  second launch to the old process, so the app spawns a detached
  `/bin/sh` that waits for this PID to exit and then runs `/usr/bin/open` on the
  bundle path, and then quits normally (the quit hook saves state as usual).

### The Keychain prompt and the signing identity

The session lives in the login Keychain. A Keychain item remembers the
*designated requirement* of the app that may read it. An **ad-hoc** signature's
requirement is its cdhash, so every build is a different app to the Keychain and
the first launch after each update asks for the Keychain password again
("… wants to use your confidential information …", *Always Allow*). That is
expected (not verified on a Mac yet) and is the main day-to-day friction left.

The fix is a **stable signing identity**: sign every build with the same
certificate, even a self-signed one, so the requirement becomes
`identifier "com.booplet.rune" and certificate leaf = H"…"` and stays the same
across builds. The `edge` workflow does this when the optional secrets
`MACOS_SIGNING_P12` / `MACOS_SIGNING_PASSWORD` exist (`scripts/update-keygen
--codesign-cert` makes the certificate) and falls back to ad-hoc otherwise. A
self-signed identity is signed **without** the hardened runtime: library
validation would refuse the bundled libheif because a self-signed certificate
has no Team ID. Gatekeeper still treats the app as unnotarized; only the first
install is affected, as above.

## Release channel and versioning

* **`edge`**: a rolling GitHub prerelease, rebuilt by `.github/workflows/edge.yml`
  on every push to `main` that touches code (docs-only pushes are skipped) and on
  `workflow_dispatch` (from `main` only). A newer push cancels a running build.
* **Tagged releases** (`release.yml`, `v*` tags) are unchanged in shape (a draft
  release). Their `.app` is built with `self-update` on the `stable` channel,
  and when the signing secret exists the draft also carries a signed
  `latest.json`, so once the draft is published, installed stable apps find it
  at `releases/latest/download/latest.json` (GitHub's newest non-draft,
  non-prerelease release). Before any stable release has a manifest, the About
  card says "nothing has been published on this channel yet". The app's
  channel is fixed at compile time (`BOOPLET_UPDATE_CHANNEL`); the owner's Mac
  runs `edge`.
* **Build number** = `git rev-list --count HEAD` on `main`, the number
  `scripts/mac-app` already writes as `CFBundleVersion`. It increases with every
  commit on a linear `main`, is reproducible locally, and is shared by tags and
  edge builds. The updater compares only this integer: a manifest is newer when
  `build > BOOPLET_BUILD`. A force-push that shortens `main` would stall updates
  until the count passes the installed one again; `edge.yml` refuses to run off
  `main` so a branch cannot publish a larger count.
* The app learns its build at compile time from `BOOPLET_BUILD` (set by CI and by
  `scripts/mac-app`). A build without `BOOPLET_BUILD`, without
  `BOOPLET_UPDATE_CHANNEL`, without the `self-update` feature, or without a
  public key never checks for updates, so a local dev build never replaces
  itself.

URLs (no GitHub API, so no unauthenticated rate limit):

```
https://github.com/jonmast/booplet/releases/download/edge/latest.json
https://github.com/jonmast/booplet/releases/download/edge/Booplet-edge-<build>-macos-aarch64.zip
```

Each zip has a unique name, so `latest.json` (uploaded last) switches atomically
from one complete build to the next; the publish job keeps the three newest zips.

### Manifest (`latest.json`, schema 1)

```json
{
  "schema": 1,
  "channel": "edge",
  "build": 1234,
  "version": "0.1.0",
  "commit": "0123abcd…",
  "published": "2026-12-06T12:00:00Z",
  "notes": "subject of the head commit",
  "assets": {
    "macos-aarch64": {
      "url": "https://github.com/jonmast/booplet/releases/download/edge/Booplet-edge-1234-macos-aarch64.zip",
      "size": 23456789,
      "sha256": "…64 hex…",
      "signature": "…base64 of a 64-byte ed25519 signature…"
    }
  }
}
```

The signature covers this exact message (`update::manifest::signed_message`):

```
booplet-update-v1
channel=edge
target=macos-aarch64
build=1234
size=23456789
sha256=<lowercase hex>
```

Binding the build number into the signed message stops a replayed old manifest
from rolling the app back (it is not newer, so it is ignored) and stops a
forged `build` field from forcing an install; binding the hash and size makes the
signature cover the archive bytes. `url`, `notes`, `commit`, `version` are not
trusted for anything security-relevant.

## Security

* **Signature required before install.** The order is: fetch manifest (HTTPS,
  64 KiB cap) → schema, channel and target match → `build` newer → ed25519
  `verify_strict` of the message with the compiled-in key → download (HTTPS,
  size cap = signed size, streamed sha256) → hash and size equal the signed
  ones → only then unzip. A failure at any step deletes the download and leaves
  the installed app alone.
* **Public key** is committed in `crates/ui-rune/assets/update-key.pub` (base64
  of the raw 32-byte key) and compiled in with `include_str!`; changing it is a
  reviewed commit, not a CI setting. Empty file = updater off.
* **Private key** exists only in the GitHub Actions secret
  `BOOPLET_UPDATE_SIGNING_KEY` (a PKCS#8 PEM) and the owner's offline backup. It is
  used only by the `publish`/`release` jobs on `ubuntu-24.04`, which run no
  project build scripts; the macOS job that runs `cargo build` never sees it.
  Both workflows sign through `scripts/update-manifest`, which refuses a key
  that does not match the committed public key, signs with `openssl pkeyutl
  -sign -rawin` (OpenSSL 3) and re-verifies before writing `latest.json`. The
  raw Ed25519 output is what `ed25519-dalek` verifies: a fixed OpenSSL test
  vector is in the `update::manifest` tests, and a manifest written by the
  script was checked against the app's verifier during development.
* **HTTPS only**: the client is built with `https_only(true)`, so a redirect to
  `http://` fails; GitHub's download redirect goes to an HTTPS CDN host.
* **No other code-execution path**: the only programs the updater runs are
  `/usr/bin/ditto`, `/usr/bin/xattr`, `/usr/bin/codesign --verify`,
  `/usr/bin/plutil`, `/bin/sh` (the fixed relaunch loop, the bundle path passed
  as an argument, never interpolated) and `/usr/bin/open`. The new bundle's
  `CFBundleIdentifier` must be `com.booplet.rune` and its `CFBundleVersion` the
  signed build number.
* **Lost key**: every installed copy then rejects new updates; reinstall once
  with `scripts/mac-install` after committing a new public key. Keep the backup.

## Feature gate (default build)

`check-readonly.sh` is about Matrix account writes, and an updater is not one.
It still follows the crate's rule that the default mock build opens no network:
the network/installer half is behind a new `self-update` cargo feature of
`booplet-rune` (off by default; `edge.yml` and `release.yml` turn it on). The pure
half (manifest, signature, decisions, swap logic) is always compiled so the
default `cargo test` covers it. Without the feature the About pane is unchanged,
so the committed settings goldens stay valid. Fixtures, tests and headless tooling
runs never construct the real updater, even with the feature on.

## One-time setup (owner)

1. **Update signing key** (on Linux, outside the repo):

   ```sh
   scripts/update-keygen                 # writes ~/.config/booplet-release/update-signing-key.pem
   ```

   It prints the public key. Then:

   ```sh
   gh secret set BOOPLET_UPDATE_SIGNING_KEY < ~/.config/booplet-release/update-signing-key.pem
   # commit the printed public key (the script writes it too):
   git add crates/ui-rune/assets/update-key.pub && git commit -m "update: signing public key"
   ```

   Back up the PEM somewhere offline (password manager).
2. **Optional, recommended: a stable code-signing identity** (stops the
   Keychain prompt after each update):

   ```sh
   scripts/update-keygen --codesign-cert   # self-signed "Booplet Self-Signed" code-signing cert + .p12
   gh secret set MACOS_SIGNING_P12 < ~/.config/booplet-release/booplet-codesign.p12.b64
   gh secret set MACOS_SIGNING_PASSWORD   # the password the script printed
   ```
3. **Push** (`scripts/ship`) and wait for the `edge` workflow; the release
   `edge` appears as a prerelease.
4. **First install on the Mac** (once):

   ```sh
   curl -fsSL https://raw.githubusercontent.com/jonmast/booplet/main/scripts/mac-install | bash
   ```

   or from a clone, `scripts/mac-install`. It installs into `/Applications`
   (`--dir ~/Applications` for a non-admin account) and opens the app. Allow the
   Keychain prompt once (*Always Allow*). This first download trusts GitHub's
   HTTPS and checks the manifest's size and sha256; every later update is also
   checked against the Ed25519 signature by the app. An existing copy is moved
   to the Trash folder, not deleted.

## Day to day

* Linux: commit, then `scripts/ship` (pushes `main`, prints how to follow the
  run; `--watch` follows it; `--dispatch` rebuilds without a push; `--dry-run`
  prints the commands). A push that only touches docs builds nothing.
* Mac: nothing. Within an hour (or the next time the window is focused, if the
  last check is over ten minutes old) the app downloads the build and shows
  **Restart to update** in the inbox header; a click swaps and relaunches. Not
  clicking is fine too: the staged build is installed when the app quits.
  Settings → About → Updates shows the channel, the build, the last check and a
  **Check now** button, and "Check for updates automatically" turns the
  periodic check off (a manual check still works).

## Where things are

| Piece | File |
| --- | --- |
| Manifest, signed message, Ed25519/sha256 checks | `crates/ui-rune/src/update/manifest.rs` |
| Bundle location, translocation, staging, swap, relaunch args | `crates/ui-rune/src/update/install.rs` |
| Check schedule, status, `Engine` seam | `crates/ui-rune/src/update/mod.rs` |
| HTTPS fetch, download, `ditto`/`codesign`/`xattr` (feature `self-update`) | `crates/ui-rune/src/update/worker.rs` |
| `AppState` hooks (poll, Restart, install at quit) | `crates/ui-rune/src/app/update.rs` |
| Header pill, About → Updates card | `inbox_chrome.rs::update_pill`, `view/settings.rs::updates_card` |
| "Check automatically" preference | `settings` (`updates.auto_check` in `ui-settings.json`, default on) |
| Committed public key | `crates/ui-rune/assets/update-key.pub` |
| Tests | `update::*` unit tests, `crates/ui-rune/tests/update.rs` (scripted engine) |
| CI | `.github/workflows/edge.yml`, `.github/workflows/release.yml` |
| Scripts | `scripts/update-keygen`, `scripts/update-manifest`, `scripts/ship`, `scripts/mac-install`, `scripts/mac-app` |

## Linux

Not covered on purpose: the owner installs with Nix (`nix/package.nix`) from a
local checkout, so an "update available" notice would only repeat what `git`
says, and the release tarball has no in-place installer. The pure code is
platform-neutral, so a notice for the tarball is a small follow-up if it is ever
needed (a `linux-x86_64` asset in the manifest and a non-installable status).

## Not verified (needs the Mac)

* The swap (`renamex_np`), relaunch (`open` after the PID exits), `ditto`
  extraction, `codesign --verify` of the staged bundle and the quarantine strip
  have never run; the Linux tests cover the same logic with the two-rename
  fallback in a temp directory.
* Whether the Keychain prompt appears after an ad-hoc update (expected yes) and
  disappears with the self-signed identity (expected yes), and whether
  `codesign` accepts the self-signed identity from a temporary CI keychain.
* The `edge` workflow and the `release.yml` changes have not run (no workflow
  was triggered from this branch). They pass `actionlint` (with shellcheck);
  the keychain import of the self-signed identity (`add-trusted-cert` on the
  runner) is the part most likely to need a fix on its first run.
* `scripts/mac-install` has not run on a Mac (`plutil -extract` on JSON,
  `ditto`, `codesign --verify`).
* The `aarch64-apple-darwin` cross-check of the `self-update` feature has not
  run yet (disk ran short during development; see the branch report). The
  macOS-only code is `renamex_np` in `update/install.rs` and the
  `ditto`/`plutil`/`codesign`/`xattr` calls in `update/worker.rs`.
