# Rune upgrade: 2c4cf4d9 → d8ddf640 (2026-12-06)

The first bump of the vendored Rune UI toolkit since the bake-off pin. Done on branch
`rune/upgrade`; the runbook is "Bumping Rune" in `docs/decisions/ui-toolkit.md`.

## Is there a published release?

No (checked 2026-12-06):

- `github.com/anomalyco/rune`: no git tags, no GitHub releases. Branches include `dev` (default)
  and `production`, but `production` stopped on 2026-10-23 (4,360 commits behind `dev`) and is the
  site deploy branch, not a release line.
- `crates/rune/Cargo.toml` is still `version = "0.0.1"`; `CHANGELOG.md` opens with "Rune has no
  releases yet; consumers pin `dev` revs" and the README says "Rune is pre-release. Pin a rev of
  `dev`".
- crates.io: upstream's `scripts/publish-crates.sh` (added in #2250) can stage `0.0.0-dev.N`
  snapshots under the name `rune-ui` plus twelve `rune-ui-*` crates, but `rune-ui` does not exist
  on crates.io (nor `rune-motion`, `rune-taffy`, `rune-staging`). `rune` on crates.io is the
  unrelated rune-rs scripting language (0.14.2).

Even if `rune-ui` snapshots appear, the README says consumers still need the same
`[patch.crates-io]` block (nine patched crates) pinned to the snapshot's commit, so a registry
dependency would remove only the vendored `crates/` half, not the patched-crate half, and would
reintroduce a network dependency the vendoring removed. Vendoring `dev` stays the right call.

## Target

`dev` tip `d8ddf640d0ce12484654522433c08d3dbcdac420` (2026-12-06 01:50 UTC), 2,098 commits after
the old pin. The changelog marks no stable point in between, and the port turned out small.
Toolchain unchanged (Rust 1.99.1 on both sides).

## What changed upstream that affects us

### Structure (build wiring)

- `rune` was split: its path closure grew from 4 crates (rune, rune-motion, rune-staging,
  rune-taffy, plus optional procwatch) to 12: rune-core, rune-edit, rune-gpu, rune-image,
  rune-justify, rune-media, rune-spell and rune-text are new. They inherit dependency versions
  from upstream's `[workspace.dependencies]`, so `vendor/rune/Cargo.toml` now mirrors those too.
- Patched third-party crates went from 6 to 10: `naga`, `sctk-adwaita`,
  `accesskit_atspi_common` and `accesskit_unix` are new; `tiny-skia-path` is now packaged as
  `rune-tiny-skia-path` and is a path dep of rune-text instead of rune.
- Size: 29 MB → 71 MB vendored (44 MB `crates/rune`, 13 MB other crates, 14 MB patched crates).
- `naga` patch: our lock had wgpu 30.0.2, upstream's has 30.0.1 and vendors naga 30.0.1, so the
  patch went unused (`[[patch.unused]]`). The wgpu family was re-locked to 30.0.1 with
  `cargo update -p <pkg>@30.0.2 --precise 30.0.1`, matching upstream's lock. `check-rune-pin.sh`
  now fails on any unused patch.

### API breaks in code we use

The changelog diff has ~2,050 new entries and ~475 lines mentioning renames/removals/"no longer";
almost all are in subsystems we don't touch (rune-kit, overlays, Windows/macOS hosts, web,
Luau). Grepping our 87k lines for every rune item we import found exactly one compile break:

| Upstream change | Our use | Fix |
|---|---|---|
| `ChordMod::Hyper` added (#3196, Linux XKB Hyper) | exhaustive `match` in `shortcuts/help.rs` `event_for_chord` | `Mods` has no Hyper bit, so `keymap::bindable` now refuses a chord using it and `event_for_chord` ignores it |

### Behaviour changes that hit our tests

- Anchored overlays whose anchor isn't in the tree are now suppressed instead of drawn at the
  window origin (`4c72ab576`, #1339). `tests/forward.rs`
  `the_message_menu_forward_item_opens_the_picker` opened the message menu on the *oldest* fixture
  message, which the bottom-anchored timeline never lays out; it had only passed by clicking a menu
  drawn at the origin. The test now uses the newest message. Runtime effect in the app: a message
  menu whose bubble scrolls out of the virtualised list disappears instead of jumping to (0,0).
- Pixels: see "Goldens" below.

### Local patch 0001 (booplet-mvu)

Still needed. Upstream's paint build still computes the hit opacity with the hover group assumed
hovered (`hit_own = entering_own * g_hov`). Re-made against the restructured
`runtime/paint/build.rs` (now `g_hit`, the group factor at full hover only while the group is
hovered) and a comment in `runtime/paint/build/finish.rs`. Still worth filing upstream.

## Goldens

Committed goldens on `main` were already stale: a fresh render of unchanged main differed from
them in 20 scenes by 0.3–8.5% of pixels. So the bump was compared against that fresh main render
(kept at `/tmp/rune-baseline` during the work), not the committed files.

135 PNGs differ, all ≤ 1.4% of pixels at 2% fuzz:

- `scene-source-400`/`-1000` (1.4%/0.5%): the message-source JSON (`TextStyle::mono()`) now
  draws in IBM Plex Mono. The old pin found no monospace face in the headless sandbox and fell
  back to Inter. A fix.
- Everything else (≤ 0.6%): glyph antialiasing and a ~1 px text baseline shift from upstream's
  text rasteriser and pixel-snapping work. Layout, colours, icons and motion poses are unchanged
  (checked at 1:1 and 3×: scene-inbox-favourites-400, scene-info-group-1000,
  scene-inbox-network-700, favourites-motion-strip).
- Motion lints all OK; four traces settle with one more idle frame at the tail, no run got longer
  (longest still 1,150 ms against the 1.2 s budget).

## Effort

Actual port work: one compile fix, one test fix, lock alignment, docs. The cost was in wiring
(eight more crates, four more patched crates) and review, not in API churn.

## Remaining risks

- Not run on a real display/compositor: only headless tests and offscreen snapshots. Upstream
  changed Wayland input (trackpad momentum, rubber-banding), CSD (`sctk-adwaita` is now patched),
  IME and clipboard paths. A manual smoke run (`live` read-only build, scroll, compose, IME,
  tray) is still needed.
- wgpu is pinned at 30.0.1 by the lock alone; a careless `cargo update` would move it to 30.0.2
  and silently drop the naga patch, but `check-rune-pin.sh` now catches that.
- Vendored Rune builds with a few upstream warnings (unused import, `mut`, sctk-adwaita lifetime
  elision); they're upstream's, not edited.
- We take `rune`'s default features, which now include hunspell, dbus, x11, web-video, audio
  decoding and embedded fonts. Binary size and launch time were not measured.
