# macOS port — platform audit and core changes

> **History (2026-11-15 core audit).** The current macOS state is in
> [docs/port/macos.md](../port/macos.md). Since this audit the product was renamed to Booplet
> (ADR 0002, [docs/decisions/app-name.md](../decisions/app-name.md)): crates are `booplet-*`,
> the data/cache dir and the Secret Service/Keychain service are `booplet`, the override is
> `BOOPLET_DATA_DIR`, and `core::migrate` moves the old `beeper-lite` dir and secret once.
> The GTK app (`crates/app`) was removed on 2026-11-21; the UI is Rune (ADR 0001).
> Names below are updated; `crates/app` references, test names and line numbers are history.

Status: core + CLI are platform-neutral and `booplet-core` type-checks for
`aarch64-apple-darwin` on this Linux host. The GTK app is intentionally not
ported (it is being replaced); its non-UI live backend is audited below.
Date: 2026-11-15.

Scope: `crates/core`, `crates/cli`, and the reusable non-UI parts of
`crates/app` (`src/live/`, media staging). Linux remains the primary target;
macOS is the planned second target (PLAN.md "Platforms").

## TL;DR

* Secrets now go through a `SecretStore` trait: Linux keeps the existing
  `org.freedesktop.secrets` backend with **byte-identical attributes** (proven by
  a unit test), macOS uses the login Keychain via `keyring` 3.x `apple-native`.
* Standard paths now come from `directories`, which resolves the historical
  Linux paths exactly (`$XDG_DATA_HOME/booplet`, else
  `~/.local/share/booplet`; asserted by a test; originally `beeper-lite`, migrated by
  `core::migrate`). macOS gets
  `~/Library/Application Support/booplet` and `~/Library/Caches/booplet`.
  (Edge case: with `HOME` unset, `directories` uses the passwd home while the old
  code returned an error; no configured install changes path.)
* Linux-only code is `cfg`-gated: `/proc` RSS, the Secret Service crate and its
  D-Bus stack. `std::os::unix` permissions and `libc::umask` are Unix-wide, not
  Linux-only, and stay.
* Verification: Linux tests/builds pass, the live Beeper session still loads,
  and `nix develop .#macos-check -c cargo check -p booplet-core --target
  aarch64-apple-darwin` passes.
* Remaining work is UI/media/packaging: toolkit, GStreamer vs AVFoundation,
  notifications, `.app` bundling, signing/notarization.

## Audit

Line numbers are current unless marked "was" (files changed by this task).

| Item | file:line | Linux assumption | macOS equivalent | Plan / status |
| --- | --- | --- | --- | --- |
| Secret Service connection, search, create/update, delete | `crates/core/src/secrets/linux.rs:39-129` (was `secrets.rs:166-257`) | `org.freedesktop.secrets` over D-Bus (ksecretd/gnome-keyring) | login Keychain (`SecKeychain`/`security-framework`) | **Done**: `LinuxStore` behind `SecretStore`; `MacStore` uses `keyring` 3.6 `apple-native`. |
| Secret item attributes `application` + `key` + `dir` | `crates/core/src/secrets/linux.rs:131-147` (was `secrets.rs:259-271`) | Frozen by the live session record | Keychain (service, account = `key|scope`) | **Done**: Linux layout untouched; unit test asserts the exact bytes. |
| Pre-scope ("legacy") item adoption | `crates/core/src/secrets/linux.rs:103-128` (was `secrets.rs:231-257`) | Older records lack `dir` | n/a (new platform) | Linux-only path kept as-is; no Keychain legacy. |
| 0600 secret-file fallback | `crates/core/src/secrets.rs:93-210` (was `secrets.rs:122-164,274-316`) | POSIX mode bits | Same (`std::os::unix` exists on macOS) | **Done**: shared fallback for both backends; `cfg(unix)` not `cfg(linux)`. |
| Data dir / XDG env | `crates/core/src/config.rs:127-133` (was `config.rs:112-120`) | `$XDG_DATA_HOME` or `~/.local/share` | `~/Library/Application Support/booplet` | **Done**: `directories::ProjectDirs`; Linux path compatibility test. |
| Cache dir | `crates/core/src/config.rs:57` (new) | No core cache dir; app stages media in `/tmp` | `~/Library/Caches/booplet` | **Done**: `Config::default_cache_dir()`; app not migrated yet. |
| `BOOPLET_DATA_DIR` override (was `BEEPERLITE_DATA_DIR`) | `crates/core/src/config.rs:28`, `crates/core/src/emoji.rs:352` | Env override wins over XDG | Same semantics | **Done**: preserved on every platform. |
| Duplicated XDG logic for emoji recents | `crates/core/src/emoji.rs:349-356` | Re-implemented XDG/HOME | Uses core path helper | **Done**: now `Config::default_data_dir()`. |
| `/proc/self/status` RSS/peak | `crates/core/src/util.rs:101-126` (was `101-117`), `crates/core/src/report.rs:735`, `crates/cli/src/main.rs:1772,1961` | procfs | `footprint`, `ps`, `libproc` | **Done**: returns `None` off Linux; reports/JSON omit the field instead of failing. |
| `std::os::unix` permissions | `crates/core/src/secrets.rs:189`, `crates/core/src/config.rs:163`, `crates/core/src/roomlist.rs:602` | None (Unix-wide, not Linux-only) | Same APIs on macOS | No change needed; 0700 dirs/0600 files are valid on macOS. |
| `libc::umask(0o077)` at CLI start | `crates/cli/src/main.rs:188-191`; `libc` dep `crates/cli/Cargo.toml:26` | POSIX | Same | No change; libc builds on macOS. |
| File locking | No `flock`/`lockf` in core/cli; matrix-sdk SQLite uses its own WAL/OS locks | POSIX advisory locks via SQLite | Same (SQLite uses `fcntl` on macOS) | No change; verify SQLite store on a real Mac. |
| D-Bus | Transitive dependency of `secret-service`; `flake.nix:78` `dbus` (GTK/portal, not core) | No D-Bus session on macOS | None needed for Keychain | **Done**: `secret-service` is a Linux-target dep only. |
| `secret-service` / zbus crate | workspace `Cargo.toml:38-39`; `crates/core/Cargo.toml:36-37` | Linux D-Bus stack | `keyring` + `security-framework` | **Done**: target-specific dependencies; macOS never builds the D-Bus stack. |
| Notifications | Not implemented yet (PLAN phase 3) | libnotify / xdg-desktop-portal | `UNUserNotificationCenter` | Future (UI layer). |
| GStreamer media playback | `crates/app/Cargo.toml:47-48`; `crates/app/src/media.rs:11-12,87-160`; `crates/app/src/ui/viewer.rs:14-15,549-605`; `crates/app/src/ui/voice.rs:112`; `flake.nix:92-94,109-112` | GStreamer + Linux audio sinks | GStreamer `applemedia`/`osxaudio` (Homebrew GStreamer) or AVFoundation | Not migrated: lives in the GTK app. New toolkit should prefer AVFoundation/native APIs or a GStreamer framework bundle. |
| Hard-coded staging dir `/tmp/opencode/beeper-lite` | `crates/app/src/media.rs:7,14-17` | Linux dev server path | `FileManager` caches/temp | Move to `Config::default_cache_dir()` when media code moves into the new UI. |
| Voice-player helper process | `crates/app/src/ui/voice.rs:147-155`, `crates/app/src/main.rs:27-30` | Spawns `current_exe --voice-player` | Same works inside a `.app` bundle | Keep; ensure the helper is inside the bundle and signed. |
| Fontconfig / fonts | No direct fontconfig use in core/cli; GTK/Pango uses fontconfig | fontconfig + system fonts | CoreText / `NSFont` | Toolkit decision; the new UI must use platform text APIs, not fontconfig paths. |
| GTK4 / libadwaita | `crates/app/Cargo.toml:21-22`; `flake.nix:81-84` | GTK/Linux integration | GTK-on-macOS is possible but not the plan | **Not invested** per task; app is being replaced. |
| Nix devshell | `flake.nix:17` (`system = "x86_64-linux"`) | Linux package set (GTK/GStreamer) | Homebrew/vcpkg on a Mac; cross-check shell here | **Done (cross-check)**: optional `.#macos-check` shell; a real Mac uses native deps. |
| TLS / C build stack | workspace `rustls-aws-lc-rs`; `aws-lc-sys`, `blake3` compile C/asm | Needs a Darwin C compiler when cross-checking | Xcode CLT / clang on a Mac | `.#macos-check` uses Zig as the Darwin C compiler; no SDK needed for `cargo check`. |

## Core changes

### `SecretStore` trait

`crates/core/src/secrets.rs`:

```rust
pub trait SecretStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>>;
    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage>;
    async fn delete(&self, key: &str) -> Result<()>;
}
```

* `PlatformStore` is the per-platform implementation (`LinuxStore`,
  `MacStore`, or a file-only store on other platforms).
* `Storage::{SecretService, Keychain, File}` reports which backend was used;
  the Linux strings are unchanged (`org.freedesktop.secrets`, `file (0600)`).
* The 0600 file fallback moved into the shared module; both backends use it.

### Why Linux does **not** switch to `keyring`

`keyring`'s secret-service backend identifies items by its own `(service,
username)` pair and does not expose the Secret Service `application`/`key`/`dir`
attributes. Moving Linux to it would orphan the user's live session record.
The task explicitly allows keeping the existing crate in that case. Linux
therefore keeps `secret-service`; `keyring` is compiled only for
`cfg(target_os = "macos")`.

### macOS Keychain mapping

* service: `booplet` (same id as the Linux `application` attribute; was `beeper-lite`
  before ADR 0002, copied once by `core::migrate`)
* account: `"{key}|{canonical data dir}"`, e.g. `session|/Users/me/Library/...`
* secret: the same JSON session record / encrypted-store passphrase bytes
* on failure it falls back to the same 0600 file as Linux.

This keeps throwaway stores (`BOOPLET_DATA_DIR`) isolated without changing
the Linux key format.

## Compatibility evidence (Linux)

1. Unit test `secrets::linux::tests::lookup_attributes_are_byte_identical_to_the_live_record`
   asserts the scoped map is exactly
   `[("application","booplet"), ("dir","<canonical data dir>"), ("key","session")]`
   and the legacy map is exactly `[("application","booplet"), ("key","session")]`
   (`beeper-lite` at the time of this audit).
2. Unit test `secrets::linux::tests::item_label_is_unchanged` asserts
   `beeper-lite session` (the Secret Service item label; now `booplet session`, test
   `item_label_uses_the_new_service`).
3. Unit test `config::tests::linux_data_and_cache_paths_are_unchanged` compares
   `directories` output with the old XDG/HOME logic.
4. `cargo test -p booplet-core` passes (88 unit tests + integration tests
   excluding the opt-in live Secret Service test).
5. `cargo build -p booplet-cli` and the GTK app build (since removed) passed.
6. `scripts/check-readonly.sh` passes.
7. `bl inbox-report` was run once against the live account (no other live
   process running): the session loaded from Secret Service, all 245 rooms and
   decrypted previews were returned. No tokens, codes or message bodies were
   printed or written.

## macOS verification

`flake.nix` now has an optional shell:

```sh
nix develop .#macos-check -c cargo check -p booplet-core --target aarch64-apple-darwin
# Finished `dev` profile ... in 1m 41s (exit 0)
```

What the shell provides:

* official Rust 1.99.1 toolchain (host + `aarch64-apple-darwin` std) from
  `rust-overlay`. `rust-overlay` is not applied to the default shell, so
  existing Linux build artifacts stay valid.
* Zig 0.17.1 wrappers as `CC`/`CXX`/`AR` for the target, because `aws-lc-sys`
  and `blake3` compile C/assembly with cc-rs; Zig accepts the Darwin target and
  emits Mach-O arm64 without a macOS SDK.
* shared `CARGO_TARGET_DIR`.

Disk cost (measured):

* `aarch64-apple-darwin` `rust-std` alone: **146 MB** unpacked.
* matching official toolchain closure (host rustc + std + target std):
  **1.36 GB** — just under the 1.5 GB budget. The nixpkgs rustc cannot use the
  official target std: its source-built rustc metadata is incompatible with the
  official binaries, even at the same version string.
* Zig: ~410 MB unpacked.
* cross-target build artifacts: ~315 MB (`target/aarch64-apple-darwin`).

Limitations:

* `cargo check` does **not** link. Building/running a real binary, running
  `security-framework`/Keychain code, and any `.app` work still require a real
  Mac or an osxcross/WSL setup with an Apple SDK.
* The live `cargo test -p booplet-core --test secrets -- --ignored` needs a
  real Keychain; it is `#[ignore]` and platform-asserts the backend.

## What remains for macOS

1. ~~**UI toolkit decision**~~ — made: Rune (ADR 0001). Native feel, Cmd shortcuts,
   `NSApplication` lifecycle, menu bar and the `.app` bundle are tracked in
   [docs/port/macos.md](../port/macos.md).
2. **Media**: replace GStreamer/GtkVideo with AVFoundation or ship the GStreamer
   framework; audio sinks, permissions (microphone for voice notes), file
   staging under `Config::default_cache_dir()`.
3. **Notifications**: `UNUserNotificationCenter`, permission prompt, click
   handling; Linux libnotify/portal alongside.
4. **Packaging/signing**: `.app` bundle, hardened runtime, notarization,
   Keychain entitlements, auto-update decision.
5. **CI**: a macOS runner (or osxcross) for link/run tests; `cargo check` here is
   a compile-time guard, not a substitute.
6. **Login-item/service lifecycle** if the app should start at login.

## Files changed

* `crates/core/src/secrets.rs` — trait, `PlatformStore`, shared file fallback.
* `crates/core/src/secrets/linux.rs` — existing Secret Service backend, frozen
  attributes + compatibility tests.
* `crates/core/src/secrets/macos.rs` — Keychain backend.
* `crates/core/src/config.rs` — `directories` paths, cache-dir helper, tests.
* `crates/core/src/{session,emoji,util}.rs` — use the trait/store and
  platform paths; `/proc` gated.
* `crates/core/tests/secrets.rs` — uses `PlatformStore`.
* `Cargo.toml`, `crates/core/Cargo.toml` — target-specific secret deps,
  `directories`.
* `flake.nix`, `flake.lock` — optional `macos-check` devshell.
