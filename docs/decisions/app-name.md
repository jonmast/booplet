# ADR 0002 — Product name: Booplet

- **Status:** accepted (2026-11-18)
- **Scope:** display name, crate/binary names, docs, app bundle and on-disk paths (`beeper-lite`
  service/config dirs).

## Context

"beeper-lite" puts Beeper's trademark in the product name and reads like an official Beeper
build. A nod to Beeper is fine; confusion with the official client is not. The differentiator is
that the client is lightweight (startup time, memory), not that it runs on Linux.

## Decision

Rename the product to **Booplet** — "a little boop", a play on the beep-boop robot noise, with
"-let" signalling small/lightweight. Describe the Beeper relationship in the tagline only, e.g.
"Booplet — a lightweight client for your Beeper inbox."

## Alternatives considered

- **Trill** — a fast, read-only "Trill" messages client with a Beeper adapter already exists
  (nebelhaus/trill, archived 2026-08), plus Trillian (multi-network IM) and TrillApp/TrillChat.
  Rejected for confusion risk.
- **Booper** — too close to "Beeper" and reads as "blooper".
- **Boopy** — too close to "poopy". Avoid any `-oopy`/`-ooper` form.
- **Beep Boop** — acceptable nod, but leads with "Beep"; hyphen is awkward in crate/binary names.
- **Bleep Bloop**, **Patchbay**, **Wren**, **Switchboard**, **Pager** — longer, taken, or
  colliding with existing tools (`$PAGER`, the Wren language).

## Prior uses of "Booplet" (checked 2026-11-17)

- booplet.com — AI app builder (Singapore, 2025), now discontinued; still ranks first in search.
- booplets.com — "Booplets", a desktop robot companion for kids. Different category.
- Minor: DeviantArt/TikTok handles, a Minecraft mod mob, a Postknight 2 pet.
- No messaging/chat client and nothing Beeper-related uses the name.
- crates.io, npm, PyPI: free. GitHub user/org `booplet` is taken.

## Before accepting

- Check domains (e.g. booplet.app) and trademark databases.
- Then rename: crates `booplet-*`, `bl` → `booplet` (or `boop`), README/PLAN.md, macOS bundle,
  keychain service and config/data dirs (with a migration from `beeper-lite` paths).

## Outcome (2026-11-18)

- **Status: accepted by the owner.** The code rename is complete. Domain and trademark
  checks are still open; the owner accepted the name anyway.
- Crates: `booplet-core`, `booplet-cli`, `booplet-app`, `booplet-ui-model`,
  `booplet-rune` (the GTK `booplet-app`/`booplet-gtk` were later removed; see the amendment).
- Binaries: the CLI is `booplet`; the Rune app is `booplet-rune`; the GTK app is
  `booplet-gtk` (the CLI and an app must not share a binary name — they use the same
  target dir).
- macOS bundle: `Booplet.app`, display name Booplet, bundle id `com.booplet.rune`.
- Stored data: the data/cache dirs are `booplet` and the Secret Service/Keychain
  service is `booplet`. `core::migrate` moves the old `beeper-lite` dir and copies
  the old secret once, idempotently and without overwriting new-location data.
- App-level variables moved too: `BEEPERLITE_*` and the UI/test `BEEPER_*` knobs are
  now `BOOPLET_*`. Beeper-service variables (`BEEPER_PUBLIC_API_TOKEN`,
  `BEEPER_LIVE`, `BEEPER_PROVISION_BASE`) keep their names.
- Deliberately unchanged: Beeper service URLs and `BEEPER_*` service variables, the
  wire identifier `appType = "beeper-lite"` in `crates/core/src/api.rs`, and historical
  logs.

### Amendment (2026-11-22)

- The GTK app was removed on 2026-11-21 (`babbc31`, booplet-e6y). `booplet-app` and
  `booplet-gtk` no longer exist.
- Crates are now `crates/{core,cli,ui-model,ui-rune}` = `booplet-core`, `booplet-cli`,
  `booplet-ui-model`, `booplet-rune`.
- Binaries: the CLI is still `booplet` (cargo). The app binary is `booplet-rune`;
  `nix/package.nix` builds only `booplet-rune` and installs a launcher script named `booplet`
  (desktop entry `booplet.desktop`) that execs it, so in a Nix install `booplet` is the app.

### Amendment (2026-12-06)

- The GitHub repository is now `jonmast/booplet` (GitHub redirects the old
  `jonmast/beeper-lite` URLs). The checkout lives at `/home/jon/booplet` and worktrees under
  `/home/jon/booplet-wt/`; the git and beads (`bd dolt`) remotes point at the new URL.
- Still `beeper-lite` on purpose: the `appType` wire identifier, the legacy names that
  `core::migrate` reads, and historical docs (archive, research, experiment reviews).
