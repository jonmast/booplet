# 01 — Environment & Toolchain Recon

> **2026-11-14 recon, kept as history.** The UI is Rune since ADR 0001
> ([docs/decisions/ui-toolkit.md](../decisions/ui-toolkit.md)); the GTK conclusions below are
> superseded. Host facts (machine, compositor, Fractal baseline) still describe the setup.

Recon date: 2026-11-14. Host `diogenes` (Framework 13 AMD). No secrets recorded; Fractal
session tokens were never read or printed.

## OS / session

- NixOS 26.11 "Zokor" (`VERSION_ID=26.11`, build `26.11.20261105.f9a75f4`), kernel `7.3.1 #1-NixOS`.
- **Wayland**, `XDG_SESSION_TYPE=wayland`, `WAYLAND_DISPLAY=wayland-1`; `DISPLAY=:0` present (XWayland).
- Compositor: **Hyprland 0.57.1** (branch `v0.57.1-b`, commit `acc1aa0`, 2026-11-03), started via **uwsm** (`hyprland-uwsm`).
  - Not GNOME/KDE. No GNOME Shell/GTK portal desktop; `xdg-desktop-portal-hyprland 1.4.1` present.
  - Apps are launched into transient `app-Hyprland-*.scope` systemd user scopes (useful for memory accounting).
- Monitor: eDP-1 2256x1504 @ 60 Hz, scale 1.5667.
- Secret Service available: `org.freedesktop.secrets` → `.ksecretd-wrapp` (KDE ksecretd). No `gnome-keyring-daemon` binary on PATH.
- Disk (2026-11-14, historical): root 211 G, **16 G free (93 % used)** — build-artifact space is the tightest constraint. Swap 16 G (unused). On 2026-11-22 `df -h /` showed 11 G free (95 % used); see [docs/AGENT-RULES.md](../AGENT-RULES.md) for the current disk rules.

## Hardware

- CPU: AMD Ryzen 7 7840U, 8 cores / 16 threads.
- RAM: 14 GiB total, ~6.9 GiB in use, 8.0 GiB available.
- GPU: AMD Radeon 780M (Phoenix1, `1002:15bf`), `amdgpu`, `/dev/dri/renderD128`, Mesa 26.2.6, Vulkan loader 1.4.363.
- Battery currently 100 %.

## Toolchain (what is on PATH)

| Tool | Version / state |
|---|---|
| nix | 2.34.9, flakes + nix-command enabled; `nix eval nixpkgs#gtk4.version` → 4.22.4 (network OK) |
| rustc | **1.99.0** (nixpkgs tarball build), host `x86_64-unknown-linux-gnu` |
| cargo | 1.99.0 |
| rustup | **missing** (toolchain fully managed by Nix) |
| clippy / rustfmt | **not installed** (rustc sysroot has only rustc, rustdoc, rust-gdb/gdbgui/lldb) |
| gcc / cc | 16.2.0 |
| clang | missing on PATH (clang 21.1.8 exists in /nix/store) |
| pkg-config | **missing on PATH** (pkg-config 0.29.2 + wrapper present in /nix/store) |
| cmake / meson / ninja | missing (not needed for Rust; would come from a devshell) |
| sqlite3 CLI | missing (library 3.53.3 present in store) |
| node / npm / bun | 24.21.0 / 11.19.0 / 1.4.4 |
| python3 | 3.14.8 (no `pip`) |
| go, deno, flatpak, just, secret-tool | all missing |
| git | 2.56.0 |
| Qt6 | no `qmake6` on PATH; qtbase 6.11.1/6.11.2 present in /nix/store only |
| WebKitGTK | not present (Fractal 14 doesn't need it) |

Cargo setup: `~/.cargo/config.toml` sets `build.rustc-wrapper = "kache"` (`/home/jon/.local/bin/kache`,
content-addressed rustc artifact cache, 562 MB registry already warm, 397 MB extracted sources).

### GUI/system libraries (versions present as Fractal 14.1 runtime deps)

`gtk4 4.22.4`, `libadwaita 1.9.3`, `glib 2.88.3`, `gstreamer 1.28.7` (+ base/good/bad, gst-plugins-rs 0.15.3),
`pipewire 1.6.9`, `gtksourceview 5.20.0`, `libshumate 1.6.3`, `glycin 2.1.5`, `librsvg 2.62.3`,
`graphene 1.10.8`, `pango 1.57.1`, `harfbuzz 13.2.1`, `sqlite 3.53.3`, `openssl 3.5.8/3.6.3`.
Only `sqlite-3.53.3-dev` outputs are already in the store; gtk4/libadwaita `-dev` outputs would be fetched from cache.nixos.org on first devshell build.

### Current Rust crate versions (crates.io, 2026-11-14)

- `gtk4` **0.11.5** (2026-09-20), `libadwaita` **0.9.2** (2026-07-07), `relm4` 0.11.0, `slint` 1.18.1, `iced` 0.14.0
- `matrix-sdk` **0.19.1**, `matrix-sdk-ui` 0.19.1, `matrix-sdk-sqlite` 0.19.1 (all 2026-09-18), `tokio` 1.54.1

## Fractal installation & state

- **Native Nix package**, not Flatpak (`flatpak` is not installed; `~/.var/app` only has browsers).
  `~/.nix-profile/bin/fractal` → `/nix/store/jx2sq43qr3xfycagjxfxly7j5h0lm13b-fractal-14.1/bin/fractal`.
- Version **14.1 (stable)**, app id `org.gnome.Fractal`. Closure 1.2 GiB / 298 store paths.
- Architecture: Rust + GTK4 + libadwaita + matrix-sdk (no WebKit), GStreamer/PipeWire for media, glycin for images.
- Data dir: `~/.local/share/fractal/jO8hKd45/` (~50 MB, session id `jO8hKd45`; dconf `org/gnome/Fractal/` holds session list + window size 971x766, `markdown-enabled=false`):
  - `matrix-sdk-state.sqlite3` 42 MB (+ 3.4 MB WAL)
  - `matrix-sdk-crypto.sqlite3` 5.8 MB (+ 0.6 MB WAL)
  - `tokens` 475 B
- **Both stores are encrypted at rest**: matrix-sdk-sqlite cipher `Pbkdf2ToChaCha20Poly1305` (ChaCha20-Poly1305 payloads, HMAC'd/hashed row keys, base64/hex-ish `ciphertext`/`nonce`/`kdf_info` blobs). `tokens` is likewise ciphertext only. The passphrase lives in Secret Service, so neither session nor room content is readable offline.
- Fractal was **not running** during the first pass (`pgrep fractal` empty) → no live RSS sample there;
  a live launch was measured in the second pass (see "Fractal UX observations").

### Memory observed (systemd scope accounting, journal, 2026-11-13)

- Run A: `MemoryPeak 1.2 G`, 20.4 s CPU over 2 m 32 s wall.
- Run B: `MemoryPeak 422 M`, 15.8 s CPU over 1 m 33 s wall.
- => Fractal settles around **~400 MB RSS** and spikes past **1 GB** (likely image/media loading + sync).
- No Beeper desktop app installed anywhere (not in /nix/store, /opt, ~/Applications, ~/.config). No other Matrix clients (nheko/gomuks/pantalaimon absent).

## Account / bridges (what is knowable offline)

- Store contents: **923 rooms** (`room_info`), 3188 memberships, 3123 profiles, 2415 display names, 14 441 state events, 3274 receipts, 1538 room account-data rows.
- Readable plaintext leaks only room IDs: **858 unique `!opaque:beeper.local`** room IDs (10 325 occurrences) plus **1 room on `:beeper.com`**.
  → Rooms live in Beeper's Matrix namespace; the account is a Beeper-hosted Matrix account (`matrix.beeper.com`-style), though the exact homeserver domain and MXID are not readable (encrypted session/profile rows).
- **Bridge networks cannot be determined offline**: room names, member user IDs, bot IDs (`@whatsappbot:*`, `@signalbot:*`, …) are all encrypted. A case-insensitive scan for whatsapp/signal/telegram/instagram/discord/imessage/slack/facebook/etc. across the DB found zero real hits. The only "custom server" trace is dconf `explore_custom_servers=["wonder-lair.io"]` in the room-explore history.
- Consequence: network/bridge detection (and any per-network UX) must be designed against live room metadata (`m.bridge` / Beeper-specific account data / bot member IDs) observed at runtime, not against local cache. Expect roughly 900 rooms, so UI list virtualization and incremental sync matter.

## Implications for beeper-lite (facts → consequences)

The original bullets here recommended GTK4/libadwaita; that was reversed by ADR 0001 (Rune) and
the GTK app was removed on 2026-11-21. The facts that still hold:

- `matrix-sdk 0.19.1` + `matrix-sdk-sqlite` is available and is what Fractal uses; it does not expose Beeper's bridge metadata by itself.
- The toolchain comes from Nix (`nix develop`), never rustup. The devshell supplies `clippy`,
  `rustfmt`, `pkg-config`, `openssl`, `sqlite` and Rune's GUI stack (`libxkbcommon`, `wayland`,
  `vulkan-loader`, `fontconfig`); see `flake.nix`.
- Fractal's real-world memory (~0.4 GB idle / 1.2 GB peak with ~900 rooms) is the bar a "lightweight" clone should beat measurably.
- Disk is tight and `kache` wraps rustc: keep `target/` lean and use release-with-debuginfo sparingly (see [kache-investigation.md](kache-investigation.md)).

## Open items

- Homeserver hostname + account MXID: needs live login (secret) — not read here.
- Active bridge list: needs live `/sync` or Beeper account API.
- No live Fractal RSS sample (was closed at the time of the first pass; measured live in the second pass, see below).

---

# Fractal UX observations

Method: read-only live observation. Fractal 14.1 launched on the real account, driven by
synthetic keyboard input (`wtype` over the Wayland virtual-keyboard protocol) with window
focus set via `hyprctl` (Hyprland 0.57 Lua dispatch, syntax as recorded and not re-verified: `hyprctl dispatch 'hl.dsp.focus({window=…})'`),
screenshots via `grim`. **Nothing was sent, no reactions added, no settings changed**; two
already-read rooms were opened (a read receipt is emitted by the client on room open, unavoidable).
Fractal was quit afterwards, `input:follow_mouse` was restored to 1, scratch apps closed.

## Startup and memory (live, this machine)

| t | RSS (scope `MemoryCurrent`) |
|---|---|
| window mapped | **0.93 s** after exec |
| 2 s | 340 MB |
| 4 s | 449 MB |
| 6 s | 605 MB |
| 8 s | 758 MB (room list already usable) |
| 20 s | 836 MB |
| 40 s | 834 MB (plateau) |
| ~10 min, idle | **1.0–1.1 GB**, `MemoryPeak` 1005 MB |

- CPU: 12.5 s consumed in the first 40 s (~31 % of one core while syncing/decoding),
  24.7 s total after a few minutes, then quiet.
- Startup always lands on **"No Room Selected"** — no last-room restore, no skeleton list
  before sync (list appears fully populated at once, not streamed).

## How the bridged account actually looks

**Sidebar** contains only three things: `Explore` (public room directory — pure clutter for a
Beeper user), `Favorites`, `Rooms`. No Spaces section, no per-network grouping, no inbox tabs,
no filter for unread/DMs/bots.

- Rows are `avatar + name + unread count badge`; unread rows are bold, and a small dot marks
  mention/highlight (seen on "News Digest").
- **No network/source indicator at all** — WhatsApp, Signal, Telegram, iMessage/SMS and Discord
  conversations are visually identical. Multi-network presence is only inferable from content:
  Discord bot DMs (`MEE6`, `Dyno`, `Carl-bot`), a wall of E.164 group chats
  (`(555) 555-0142, and 2 others`, `(555) 555-0143, and 2 others`, …) and SMS shortcodes
  (`55501`, `55502`, `55503`, `55504`, `55505`, `55506`) that all render as meaningless numbers.
- **Group titles are member-derived, not native**: "Contact A, and 2 others",
  "Contact B, and 2 others". Bridged group chats do not show their WhatsApp/Signal group subject
  — Fractal falls back to the `m.room.name`-absent heuristic over members.
- Titles are clamped at ~30 chars with "…", so the distinguishing part of a phone-number group
  ("(555) 555-0142, and 2 othe…") is exactly what gets cut off.
- **Duplicate indistinguishable rows**: searching `55502` returned three separate rooms all named
  "55502, and 2 others", same generated avatar, no subtitle, no way to tell them apart.
- Avatars are generated coloured letter circles for bridged chats (`(O`, `30`, `PA`, `SO`) rather
  than the contact's real photo; only rooms that carry their own avatar show a photo (News Digest, family).
- Favourite rooms come across (Beeper favourite → Fractal "Favorites"), but there is no
  pin/mute/archive affordance visible, and no aggregated "all unread" view.

## Chat view

- Header: centred room name; right side = member avatar stack with `5 +` overflow, then the room
  `⋮` menu; no bridge badge, no network icon, no "connected via …" line.
- Messages: grouped by sender, bold display name, right-aligned `HH:MM` (24 h), centred date
  separators ("Tuesday, November 10"); quoted replies in a left-bordered block; reactions as
  emoji + count pills; state events as grey eyebrow text ("Contact C changed their avatar.").
- **No delivery/sent status of any kind** per message — only Matrix read receipts, drawn as a row
  of tiny reader avatars at the right edge, plus a blue "New Messages" divider. Nothing maps to
  Beeper's per-network ✓ / ✓✓ / "delivered" / "SMS sent", so you cannot tell whether an iMessage
  actually went out.
- **Raw Matrix plumbing leaks into bridged rooms**: a fresh SMS portal room shows
  "The conversation starts here.", a collapsed "3 room changes" row and "55502 joined this room."
  — the bridge's ghost-user join is exposed as a membership event instead of being hidden.
- No bridge onboarding/health messaging: no "you are now connected to …" notice, no bot-status
  banner, no "bridge disconnected" warning anywhere in the list or room header.
- **Encryption/verification is invisible in the room**: no lock/shield in the header and no
  unverified-session banner appeared. (Room-info dialog not opened — see interaction limits — so
  per-room encryption state was not confirmed either way.)
- Composer: attach, emoji, text field, `…`, send. No network-aware affordances (no SMS character
  counter / segment count, no tapback hint), and reply/edit appear only on hover, i.e. mouse-only.

## Interaction / accessibility friction (also a build constraint)

- **No visible keyboard focus ring anywhere** in the sidebar or header; `Tab`/`Shift+Tab` move
  focus invisibly, so the app is effectively unusable keyboard-only.
- Only discoverable shortcuts found: **Ctrl+K** = search, **Ctrl+Q** = quit. `F10` does not open
  the primary menu; `Shift+F10` only opens the text-entry context menu. The room `⋮` menu and room
  info were unreachable without a pointer.
- Search (Ctrl+K) is **server-side full-text over message bodies**: typing `bridge` returned a list
  of rooms whose *messages* contain the word, with no snippet, no highlight, no message-level hit
  list. Searching `Bridge Bot` returned "No Rooms" → no bridge-management rooms are surfaced in
  the sidebar (consistent with Beeper hiding them, but it means the clone must hide them too).

## Gap list vs a Beeper-native experience (ranked for a clone)

1. **Network identity**: no source icon/badge per conversation, no network filter, no
   network-aware composer hints. This is the single biggest "feels wrong" gap.
2. **Native chat titles + avatars**: bridged groups show member lists instead of their real subject
   and contact photo; long auto-names get truncated; duplicates are indistinguishable.
3. **Delivery/read state per message** (bridge-provided), not just Matrix read-receipt avatars.
4. **Noise suppression**: hide membership events ("X joined this room"), "3 room changes",
   "The conversation starts here", and bridge bot rooms; Beeper hides all of this.
5. **Unified inbox**: no unread aggregation, no pin/mute/archive, `Explore` public-directory entry
   competing with real chats.
6. **Session/resume**: opens with "No Room Selected"; no last-room restore, no skeleton loading.
7. **Memory**: 0.8–1.1 GB for 923 rooms on a 16 GB machine — the stated bar to beat.
8. **Keyboard/a11y**: invisible focus, mouse-only hover actions.

Not observable without more invasive clicking (out of scope here): per-room encryption/verification
state, bridge-manager rooms, per-network message send semantics, media/GIF playback.
