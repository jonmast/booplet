# Rune port — QA probe round 1

- **Date:** 2026-11-16
- **Branch / commit under test:** `ui/rune` @ `7294e4f77c91d4582045e239595014cd8bd67edf`
  (`ui-rune: re-land the media batch after a concurrent index commit (A)`), detached worktree
  `/home/jon/beeper-lite-wt/qa-r1`
- **Binary:** `beeper-lite-rune` built from that worktree, copied to `/tmp/blqa/bin/rune-r1`
  (mock). Live build attempted; see P1-1.
- **Result:** **0 P0, 3 P1, 3 P2, 2 P3.** No crash, no data loss, no privacy or read-only
  violation found. The mock build is green (`415` tests, 0 failed, 0 ignored; all motion lints
  clean), but the **live build does not compile**, the **light palette hides all typed text**,
  and **92 of 108 committed goldens no longer reproduce**.

This is a defect report only: nothing was edited on `ui/rune` by this pass.

## Fix status

All open findings from this round are fixed on `ui/rune`. P1-1 and P1-3 were already
landed by other work packages; the rest are the QA1 batch (`c789d79`, `081e0c8`,
`315dd65`), with goldens re-rendered afterwards.

| Finding | Severity | Fixed in |
|---|---|---|
| P1-1 `live` feature does not compile | P1 | `a407aa8` *ui-model: live build compiles again* |
| P1-2 light text inputs are white on white | P1 | `c789d79`: every field goes through `view::widgets::text_input(.., sk)`, `tests/theme_inputs.rs` asserts the ink, `scripts/qa/check-text-input.sh` lints bare calls, and five light goldens carry typed text |
| P1-3 92 of 108 goldens stale | P1 | `fd94531` (re-rendered at `c826123`); the full set is re-rendered again in `cad1d59` *qa: goldens re-rendered at 8cae6e1* |
| P2-1 read ticks invisible on own bubbles | P2 | `081e0c8`: white `Read` tick on own bubbles (>=3:1 across the accent gradient in both palettes), with a contrast test |
| P2-2 `faint` text below WCAG AA | P2 | `081e0c8`: `faint` is a solid, measured tier; `theme::tests` asserts primary/secondary/faint >=4.5:1 on bg, rail, sidebar and card in both palettes |
| P2-3 rail "99+" overflows the 48 pt rail | P2 | `315dd65`: the pill is right-pinned to its icon (unique keys per space/network); `tests/inbox.rs` asserts both three-digit pills stay inside the rail |
| P3-1 three stringly element keys | P3 | `315dd65`: `PickerScrimKey`, `PickerRingKey`, `AttachScrimKey` |
| P3-2 `:shortcode` popup stops hugging the caret | P3 | `315dd65`: the popup is sized to the composer and keeps one edge on the caret, flipping sides when needed; `tests/composer_emoji.rs` at 400 |

---

## Method

All runs are headless (`--snap`/`--tree`/`--trace`/`--script`), Rune's own offscreen renderer, no
compositor and no window on the user's desktop. Builds use the shared target dir with `-j 3`; the
worktree was removed afterwards.

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target nix develop -c cargo build -p beeper-lite-rune -j 3
CARGO_TARGET_DIR=/home/jon/beeper-lite/target nix develop -c cargo test \
  -p beeper-lite-ui-model -p beeper-lite-rune -j 3           # 415 passed / 0 failed / 0 ignored
scripts/check-readonly.sh                                     # OK
scripts/qa/check-rune-pin.sh                                  # OK
CARGO_TARGET_DIR=/home/jon/beeper-lite/target nix develop -c cargo check -p beeper-lite-app  # OK
```

Snapshot gate, reproduced into a temp dir so the tree stayed untouched:

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target RUNE_SNAP_IN_SHELL=1 RUNE_SNAP_NO_BUILD=1 \
  RUNE_BIN=/tmp/blqa/bin/rune-r1 RUNE_SNAP_OUT=/tmp/blqa/qa-r1/snap \
  nix develop -c env ... scripts/qa/rune-snap.sh
# -> wrote 118 snapshots; every motion lint OK
```

Live: `pgrep -af '[b]eeper-lite|target/(debug|release)/bl'` showed **no app process** before the
attempt, but the live build failed (P1-1), so probes 7–9 did not run. No live screenshot, name,
body or room id is in this report.

Screenshots and logs referenced below are **local only** under `/tmp/blqa/qa-r1/` (mock data).

---

## Findings

### P1-1. The `live` feature does not compile at HEAD — all live probes blocked

**Repro**

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target nix develop -c cargo check \
  -p beeper-lite-rune --features live
```

**Expected:** the read-only live build compiles (the documented live path; parity-audit probes
7–9, `docs/port/rune-port.md` §2).

**Actual:** `error[E0308]` in `crates/ui-model/src/live.rs:892`:

```text
892 |     ctx.names = member_names.clone();
    |     ---------   ^^^^^^^^^^^^^^^^^^^^ expected `HashMap<String, String>`,
    |                                       found `HashMap<OwnedUserId, String>`
error: could not compile `beeper-lite-ui-model` (lib) due to 1 previous error
```

`MapContext::names` is `HashMap<String, String>` (`crates/ui-model/src/live_map.rs:130`), but the
typing/member-name pass collects `HashMap<OwnedUserId, String>` (`live.rs:876`). Introduced by
`f96f921` *“ui-model: a reaction carries its senders, so who-reacted names people (E)”*; the
mock/default build is unaffected, so every default gate stayed green.

**Impact:** the port's only live mode cannot be built or run; the live read-only safety claim
(`docs/port/rune-port.md` P0 rows), probes 7–9, and the 250 MB live RSS budget cannot be verified
at this commit. This is the top item for the switch gate.

**Evidence:** `/tmp/blqa/qa-r1/live-build.log` (`EXIT=101`), the `cargo check` transcript above.

**Suspected file:** `crates/ui-model/src/live.rs:876-892` (map `member.user_id()` with
`.as_str().to_owned()`), against `live_map.rs:130`.

> Note: the main `ui-rune` worktree has an **uncommitted** change already converting
> `member_names` to `HashMap<String, String>` (and reading it by `id.as_str()`). The committed
> branch is still red; re-run probes 7–9 once that lands.

---

### P1-2. Light palette: every text input draws white text on a white card

**Repro**

```sh
/tmp/blqa/bin/rune-r1 --snap typing-light.png --size 900x700 --scale 2 \
  --theme light --at 0.4 --scene typing
/tmp/blqa/bin/rune-r1 --snap switcher-light.png --size 1000x800 --theme light --at 0.6 \
  --scene switcher
# or: Settings → Appearance → Light, then type in the composer
```

**Expected:** typed text uses `Skin::text` (dark on the light card), as every other text run does.

**Actual:** the textbox text colour is `#ffffffff` in the light palette; the input card is white, so
the draft/query is invisible and only the blue caret is drawn:

- composer (scene `typing`, two-line draft in state): blank white box, caret only —
  `/tmp/blqa/qa-r1/shots/typing-light.png` (compare `/tmp/blqa/qa-r1/shots/typing-dark.png`,
  where the same draft is readable);
- quick switcher: state has `text = "des"`, rendered field shows only the caret —
  `/tmp/blqa/qa-r1/shots/switcher-light.png`;
- element dumps at 1000×800, `--theme light`: `composer #ffffffff`, `switcher-input #ffffffff
  ('des')`, `search-input #ffffffff`, `wizard-field-apple_id #ffffffff`,
  `wizard-field-password #ffffffff`.

All five `text_input(...)` call sites omit `.color(...)`, so Rune's default (white) is used:

| file | line |
|---|---|
| `crates/ui-rune/src/view/composer.rs` | 61 |
| `crates/ui-rune/src/view/switcher.rs` | 98 |
| `crates/ui-rune/src/view/search.rs` | 71 (find bar), 310 (global search) |
| `crates/ui-rune/src/view/wizard.rs` | 578 (every wizard field) |

**Impact:** the shipped Light appearance (`Settings → Appearance → Light`) is unusable for
composing, searching or signing in: the user cannot see what they type. The dark palette is fine,
which is why every golden and test (all dark) stayed green.

**Suspected file:** the five sites above; add `.color(sk.text)` to each `text_input`, plus a
light-palette test that asserts the textbox colour is not `#ffffffff` and a light still of the
composer with a draft.

---

### P1-3. 92 of 108 committed goldens do not reproduce — the strict snapshot gate is red

**Repro**

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target RUNE_SNAP_IN_SHELL=1 RUNE_SNAP_NO_BUILD=1 \
  RUNE_BIN=/tmp/blqa/bin/rune-r1 RUNE_SNAP_OUT=/tmp/blqa/qa-r1/snap \
  nix develop -c env RUNE_SNAP_IN_SHELL=1 RUNE_SNAP_NO_BUILD=1 \
  RUNE_BIN=/tmp/blqa/bin/rune-r1 RUNE_SNAP_OUT=/tmp/blqa/qa-r1/snap \
  scripts/qa/rune-snap.sh
# then byte-compare /tmp/blqa/qa-r1/snap/*.png with docs/qa/rune/*.png
```

**Expected:** `docs/port/rune-port.md` §2 and the script header: “a no-op run produces
byte-identical goldens”; `RUNE_SNAP_STRICT=1 scripts/qa/rune-snap.sh` is green.

**Actual:** **16 identical, 92 different** (108 committed PNGs compared). The 16 that match are
exactly the files regenerated by the `E` pass (`scene-inbox-*`, `scene-compact-*`,
`scene-switcher`, `scene-accounts-networks-1200`, `scene-reactors-1000`). Every other master still
shows the **old single-letter network badges** (`T`, `W`, `S`) where the current code draws
`TG`, `WA`, `SIG` — the change in `8559993`/`8008a15` (“a distinct badge for every network”, E) was
applied but only a subset of goldens was regenerated. Example: `wide-1000-1x.png` and
`scene-settings-appearance-1200.png` differ **only along the rail** (diff images
`/tmp/blqa/qa-r1/shots/diff-wide1000.png`, `/tmp/blqa/qa-r1/shots/diff-settings.png`).

Two further, independent drifts:

1. the `wide-*` masters also print a different timeline clock: fresh `19:01` vs committed `19:10`
   at the documented `BEEPER_NOW=1763251200` (fixture time anchoring moved by ~9 min), so those
   masters predate a fixture change as well as the badges;
2. `scene-shortcuts-{1000,400}.png` are committed at the **wrong size**: fresh `1500×1200` /
   `800×1600` (script `--scale 1.5` / `2`) vs committed `2000×1600` / `600×1200`; the script and
   its masters disagree on scale, so a strict compare cannot pass for those two even after
   regeneration at the current settings.

**Impact:** the CI `snapshots` job cannot pass, and the “responsive matrix” used as P0 evidence is
stale — a reviewer comparing a change against these files would see the wrong baseline. The UI
pixels themselves are fine (the regenerated renders look correct); this is evidence drift.

**Evidence:** regenerated files and per-file last-touched commits in
`/tmp/blqa/qa-r1/snap` / `/tmp/blqa/qa-r1/stale.txt`; counts: `identical=16 different=92`.

**Suspected files:** `docs/qa/rune/*.png` (regenerate and review), and
`scripts/qa/rune-snap.sh:265-266` (shortcuts scene scale) — decide 1.5× or 2× and commit the
matching master.

---

### P2-1. Read ticks are invisible on your own bubbles

**Repro:** open any chat with a delivered/read message of your own (`scene wide` at 1000, dark or
light), look at the meta line of a blue bubble. Crop: `/tmp/blqa/qa-r1/shots/tick-dark3.png`,
`/tmp/blqa/qa-r1/shots/tick-light3.png`.

**Expected:** the read tick is legible on the accent bubble (white or a light tint).

**Actual:** `Tick::Read` is drawn in `sk.accent.alpha(0.95)` — accent blue on an accent-blue
bubble. Measured contrast **1.52:1** dark (`#4392f7` on `#416ed4`) and **~1.0:1** light
(`#2f7fe3` on the blue fill): in the light crop the ticks are effectively invisible. `Sent`/
`Delivered` use `dim` (white 72% for own bubbles) and read fine, so only the final “read” state
disappears — exactly the state a user looks for.

**Suspected file:** `crates/ui-rune/src/timeline_bubble.rs:233-237` (`tick_color`); it needs the
`mine` flag (the call site at line 319 knows it) to pick a white tint on own bubbles.

---

### P2-2. Secondary (`faint`) text is below WCAG AA in both palettes

**Repro:** render `wide` at 1000 in both themes and composite each text colour over its ancestor
fills (`/tmp/blqa/qa-r1/contrast2.py`).

**Expected:** the port asserts AA for the mention pill, so its secondary text should clear 4.5:1
at 10–12.5 pt.

**Actual:** `Skin::faint = text_secondary.alpha(0.62)` (`theme.rs:47`) composites to:

| token | background | ratio |
|---|---|---|
| dark `#a2a5aa` @ .62 | `#121314` (bg) | **3.61:1** |
| dark `#a2a5aa` @ .62 | `#1c1d20` (sidebar) | **3.46:1** |
| light `#606369` @ .62 | `#f0f1f4` (bg) | **2.53:1** |
| light `#606369` @ .62 | `#fafbfc` (sidebar) | **2.63:1** |

Affected runs (from the element tree): inbox timestamps (`inbox_row.rs:110`), the “Favourites”
label, the chat header’s network line (`view/timeline.rs:75`), the day dividers, the search
placeholder, the “edited” label and the small timeline hints. Message timestamps and the
composer placeholder use `dim`/`faint` separately; `dim` (7.53:1 dark / 5.33:1 light) passes, so
only the `faint` tier is at fault.

**Suspected file:** `crates/ui-rune/src/theme.rs:47` — raise the alpha or use `dim` for 11 pt
labels; the light palette is the worse case.

---

### P2-3. Rail unread badge “99+” is clipped by the 48 pt rail

**Repro:** render at 1000 wide (the 1000-chat fixture has a network with >99 unread) and look at
the rail; `/tmp/blqa/qa-r1/shots/rail-over.png`.

**Expected:** the count pill stays inside the 48 pt rail.

**Actual:** the WhatsApp `99+` pill is cut at the rail edge — its right edge is **51.6 pt**
(`unread-count-rail-102` text rect `[35, 222.69, 16.59, 10.63]`; the pill starts at x≈32) against a
rail that ends at 48. The inbox space badge shows the same for “99+” (right edge 49.6). Two-digit
counts fit; three characters do not.

**Suspected file:** `crates/ui-rune/src/inbox_chrome.rs:265` calls
`count_badge(unread, …, -4.0)`, and `count_badge` (`inbox_chrome.rs:309-323`) pins `absolute(23.0)`
inside a 30 pt-wide wrap — a 3-character label needs ~24 pt, so it overflows by ~4 pt. Right-align
the pill (or place it under the dot) when the label is wider.

---

### P3-1. Three stringly element keys in the composer

`view/composer.rs` still passes literals to `.key(...)`:

- line 589 `"picker-scrim"`, line 600 `"attach-scrim"`, line 663 `"picker-ring"`.

`rune-port.md` §3.2 requires every key to be a newtype in `keys.rs` (a typo is a silent no-op).
These three are only used as trace/identity keys today — no `layout_with`/`matched`/scroll lookup
uses them — so the risk is low, but they are the last literals in `src/` and will be copied by the
next view.

**Suspected file:** `crates/ui-rune/src/view/composer.rs` (+ `keys.rs`).

---

### P3-2. `:shortcode` completion stops hugging the caret at ≤500 pt

**Repro:** `--scene shortcode` at 700/500/400; element `emoji-completion`.

**Expected (acceptance):** the popup hugs the caret.

**Actual:** at 700 the popup’s left edge equals the caret x (275.97 vs 275.96). At 500 it is
`x=192` and at 400 `x=92` while the caret stays at `x≈276`: the 300 pt-wide popup is clamped to
stay inside the window, so it opens far to the left of the caret and is wider than the composer
(221 pt at 400). It is in-window at every tested width (a deliberate trade-off), but the visual
anchor is lost on narrow windows.

**Suspected file:** `crates/ui-rune/src/view/composer.rs` (`completion()`, ~line 839) — size the
popup to the composer width at narrow widths instead of clamping a fixed 300 pt.

---

## Probe-by-probe results

| # | Probe | Result | Evidence |
|---|---|---|---|
| 1 | `rune-inbox-1000` (mock) | **pass** | `tests/inbox.rs` (30 tests: order, filters, archive by id, cursor, per-frame reorder) green; 13-width sweep below |
| 2 | `rune-timeline-rich` (mock) | **pass** | `tests/timeline_render.rs` (24) + `tests/timeline_menu.rs` (16) green; `timeline-motion.jsonl` lint OK |
| 3 | `rune-emoji-attached` (mock) | **pass** | measured at 400/500/700/748/900/1000 × 480/800: panel width == composer width (Δ0.0), gap == **8.0 pt**, in-window; `scene emoji` cells; `tests/composer_emoji.rs` (16) green |
| 4 | `rune-breakpoint-sweep` (mock) | **pass** | static 360/400/500/700/740/747/748/749/760/900/1000/1200/1600: sidebar present iff ≥748, composer/track/send inside, 0 issues; live resize script 1000→747→748→400→1600→360 settles at each width with the same invariants (`trees/sw2-*`) |
| 5 | `rune-layer-escape` (mock) | **pass** | script: Ctrl+, → Accounts → Add account → Ctrl+/ (help); five Escapes closed **help → wizard → accounts → settings → nothing**, exactly one per press (`trees/esc-*`) |
| 6 | `rune-settings-store` (mock, in-process) | **pass** | `tests/settings.rs` (18): round-trip, v1/v2 migration, corrupt + newer store, key set has no geometry |
| 7 | `rune-live-inbox` (live) | **blocked** | P1-1 (live feature does not compile) |
| 8 | `rune-live-media` (live) | **blocked** | P1-1 |
| 9 | `rune-live-switch-soak` (live) | **blocked** | P1-1 |
| 10 | `rune-live-send` | **skipped** | user-only by rule |

### Beyond the list

- **Content stress (in-process probe, `tests/qa_probe.rs` in the probe worktree, 5 tests, all
  pass):** 240-character names with RTL + ZWJ + flags; 500-character unbroken word; 400-char URL;
  Arabic/Hebrew paragraphs ×4/×6; ZWJ/flag/skin-tone/VS16 runs; a 2,000-character draft at
  360×480. Result: nothing draws outside the window at 400/748/1200, the header name does not
  overflow (one line), the composer stays bounded (<240 pt) and the timeline gutter keeps >40 pt.
- **Rapid chat switching:** 24 consecutive `AppMsg::Select` + frames; after a 0.5 s settle no
  element from the previous room is mounted (rows exit with presence; nothing leaks). No panic.
- **Empty state:** a chat with no messages at 400×480 draws “No messages yet” inside the window.
- **Light/dark:** dark renders correctly; light fails for text inputs (P1-2) and secondary text
  (P2-2).
- **Motion at rest:** every scripted trace ends `animating:false`, `0 left animating`; lints:
  motion 48 animations/700 ms, inbox 2/733 ms, favourites 68/917 ms, compact 348/933 ms, emoji
  31/917 ms, accounts, settings, shortcuts, info, media, timeline-menu, typing all OK — longest
  **933 ms** (≤1.2 s), **0 off-window**.
- **Mock RSS:** peak tree RSS **130.1 MiB** (1400×800 inbox) and **126.3 MiB** (scripted run),
  under the 150 MB mock budget (debug build, software Vulkan).
- **Logs:** no app warnings or panics in any run (`"warnings": []` in every tree; no
  `panicked`/`warning:` in run stderr or the gate log).
- **“If it compiles, it works” grep:** no `.unwrap()`/`.expect(`/`panic!`/`RefCell`/`borrow_mut`
  in non-test code of `crates/ui-rune/src` or `crates/ui-model/src` (all hits are inside
  `#[cfg(test)]`). Remaining stringly keys: P3-1.
- **Fixed since the live smoke:** `ConversationKey` now has one owner (`view/mod.rs:62`; the inner
  timeline duplicate is gone) and the header no longer claims presence.

---

## Not run / unverified

- **Live probes 7–9, live RSS, live first paint:** blocked by P1-1.
- **Idle CPU in a real window:** still not measurable here — the headless harness renders every
  frame (`--trace` used 98% of one core over a 5 s run), and this wgpu build cannot create a
  Wayland surface (the same limitation as `docs/qa/rune-live-smoke.md`). The harness does report
  `animating:false` and “the window draws none” for the resting tail.
- **60 fps scroll:** the headless software rasteriser ran 21–31 fps under load; not a product
  measurement.
- **macOS**: not runnable on this host (P10 cross-check only).
- **Bidi/RTL shaping quality**: RTL stays in bounds (probe above) but visual correctness was not
  judged beyond bounds.

---

## Suggested fix batches (non-overlapping files)

Ordered by the switch gate; each is small and leaves the shared gates green.

1. **Batch L — make `live` compile again (P1-1).**
   `crates/ui-model/src/live.rs` only (the `member_names` map/keys). Then run
   `cargo check -p beeper-lite-rune --features live` and probes 7–9. A fix is already in flight
   (uncommitted) in the main worktree; land it and re-verify.
2. **Batch T — theme-correct text inputs (P1-2).**
   `crates/ui-rune/src/view/{composer,search,switcher,wizard}.rs` (add `.color(sk.text)`), plus a
   light-palette assertion in `tests/composer.rs` and one light golden with a draft. No shared
   files with batch L.
3. **Batch G — restore the golden gate (P1-3).**
   Regenerate and review `docs/qa/rune/*.png` (92 files; the badge glyphs are the bulk, the
   `wide-*` clock and the two shortcuts sizes the rest), fix the shortcuts scene scale in
   `scripts/qa/rune-snap.sh:265-266`, and get `RUNE_SNAP_STRICT=1` green. Consider asserting each
   golden’s dimensions against its script line.
4. **Batch C — contrast and tick legibility (P2-1, P2-2).**
   `crates/ui-rune/src/timeline_bubble.rs` (`tick_color`), `crates/ui-rune/src/theme.rs`
   (`faint`), `crates/ui-rune/src/inbox_chrome.rs` (`count_badge`). Three files, two of them
   shared (theme) — coordinate with the integrator.
5. **Batch N — nits (P3-1, P3-2).**
   `crates/ui-rune/src/view/composer.rs` + `keys.rs` (literal keys, popup width at ≤500 pt).
