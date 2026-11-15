# Probe: inbox scrolling & keyboard navigation (1000 chats)

- **probe-id**: `inbox-scroll`
- **Date**: 2026-11-14
- **Session**: `inbox-scroll-1` (1280×800 @1x, light, `--chats 1000`, mock only), restarted once
  mid-probe so the report is mostly on the fresh binary.
- **Binaries used**: measurements were started on `/tmp/blqa/bin/current` as it evolved
  (`f6243b6-dirty`, `75a6ad0-dirty`), then **re-run after `scripts/qa/snapshot-bin.sh`** on
  **`beeper-lite-46c3a57-dirty`** (frozen 18:49, build said "up to date"). All findings below were
  re-confirmed on `46c3a57-dirty` unless marked *(old binary)*.
- **Method**: `session.sh click/move/scroll/key/type/shot`, every action verified with a screenshot.
  Pixel comparisons were done programmatically (per-row/per-band mean-abs-diff between two shots)
  rather than by eye; screenshots in `docs/qa/probes/inbox-scroll/`.
- **Harness caveats that affected measurement** (not app bugs):
  - `session.sh scroll` injects *button4/5 press/release*, not a Wayland scroll-axis event, so the
    wheel numbers below are "per harness notch"; a real mouse may deliver a different delta.
  - A screenshot taken immediately after an action can capture the **previous frame** (stale frame,
    observed up to ~1 s). All timings below sleep ≥0.8 s before the confirming shot.
  - `session.sh key` (wtype) occasionally drops a modifier chord; `Ctrl+;` failed twice before it
    registered. Re-try with `-s 150` worked.

---

## Issues

### P1-1. Inbox list keyboard navigation does nothing: ↑ ↓ PageUp PageDown Home End Enter

**Repro**
1. Open the inbox (1000 chats), click any row (focus goes somewhere in the list/composer).
2. Press `Down`, `Down`, `Page_Down`, `End`, `Home`, `Page_Up`, `Up`, `Return` — one shot + pixel
   diff after each key (`band=4, thresh=0.5`).

**Expected** (ux-spec §10): "`↑ ↓`, then `Enter` to open" — arrows move a highlight through the list
without changing read state, `Enter` opens the highlighted chat; `PageUp/PageDown/Home/End` are the
normal list-motion keys.

**Actual**: in ~35 key presses across three runs (old + new binary) the inbox pane never changed.
The only diffs that ever appeared after a key press sat exactly on the *hovered* row (the row under
the stationary cursor), i.e. hover re-render, not selection movement. `Enter` produced no change in
the final clean run. Typing after a click does not land in the composer either
(`12-typing-not-in-composer.png` — composer stays empty), so focus is neither driving the list nor
the composer.

**Why** (suspected code):
- `crates/app/src/ui/inbox.rs:728` — `gtk::NoSelection::new(...)`: with no selection model the
  GtkListView has no cursor, so GTK's built-in arrow/Home/End/Page keys have nothing to move and
  `activate` (Enter) has no position to fire on.
- `crates/app/src/ui/inbox.rs:1055` — `focus_list()` exists but is **never called anywhere**
  (`grep -rn "focus_list()" crates/app/src` → only the definition), so there is no deliberate way to
  put focus on the list; `mod.rs:612` `connect_activate` moves focus to the composer instead.

**Screenshot**: `docs/qa/probes/inbox-scroll/12-typing-not-in-composer.png` (focus test).

---

### P2-1. One wheel notch scrolls the 1000-chat list ≈1 px (harness-injected wheel)

**Repro**: `session.sh scroll inbox-scroll-1 400 500 N` over the list, pointer moved away, 1 s settle,
shot, vertical-shift measured by cross-correlating the list region between shots.

**Measured** (identical on all three binaries):

| notches | list moved |
|---|---|
| 1 | 1 px |
| 5 | 6 px |
| 10 | 8–10 px |
| 20 | 18 px |
| 30 | 29 px |
| 50 | 45 px |
| 100 | 63 px |

≈ **0.6–1 px per notch**; the harness needs `~28 ms/notch` (1000 notches = 28.1 s wall), so a
"scripted full scroll" of the list (≈1000 rows × 63 px ≈ 63 000 px) would need ~60 000 notches —
**~30 min of continuous wheel events**, i.e. the list cannot be scrolled to the bottom with the wheel
at this rate. Rows are ~63 px tall, so one notch moves ~1/60 of a row.

**Expected**: a notch ≈ 1 line/row (tens of px), full list reachable in a few hundred notches.

**Caveat / severity**: the harness can only inject button4/5 presses; if a real mouse delivers a
larger axis delta through `wl_pointer.axis`, real-world speed may be much better — **verify on real
hardware before treating this as P1**. Nothing in the app customises scrolling (no
`EventControllerScroll` outside `viewer.rs:190`), so this is GTK/compositor behaviour, not app code.

**Screenshots**: `01-initial.png`, `02-wheel-1notch.png`, `03-wheel-5notch.png`,
`04-wheel-100notch.png`.

---

### P2-2. Several rows keep the "selected/open" highlight at the same time (selection out of sync)

**Repro**
1. Fresh session (Mila open) → click row A (Felix) → chat pane switches to A.
2. Click row B (Tess) → chat pane switches to B.
3. Move the pointer off the list, screenshot, scan the list column for the `.selected` tint
   (`rgb(212,212,245)` = accent @0.16).

**Expected**: exactly one row (the open chat) carries `.bp-row.selected`.

**Actual**: **three rows** — Felix, Mila, Tess — carried the selected tint + left accent bar
simultaneously (`07-three-rows-selected.png`; bands y=296–357, 488–549, 552–613 in the confirming
shot), while only Tess was open. `.bp-row.unread` is only accent@0.05 (much lighter), and the unread
pills on those rows were already cleared, so the tint is the *selected* style.

**Suspected code**: `crates/app/src/ui/inbox.rs:314-322` — `selected` is computed **at bind time**
(`current_chat` id match) and applied with `set_css_classes`; `set_selected` (`inbox.rs:982`) only
fires `filter.changed(Different)` to force a rebind, which evidently does not rebind every already-
bound row, so rows that were selected while open keep the class forever.

**Screenshot**: `docs/qa/probes/inbox-scroll/07-three-rows-selected.png`.

---

### P2-3. No visible focus indicator anywhere during keyboard traversal

**Repro**: focus the composer, press `Tab` up to 8–18 times, screenshot after each, full-window
pixel diff vs the previous shot.

**Expected**: a focus ring on whatever widget receives focus (GTK4 default, Adwaita).

**Actual**: **zero pixel changes** for every `Tab` in two runs — focus does move (subsequent typing
stops landing in the composer, `12-typing-not-in-composer.png`), but nothing is drawn, so a keyboard
user cannot see where they are. The inbox row's own focus outline is explicitly removed:
`crates/app/src/style.css:345` `.bp-row:focus { outline: none; }`.

Related to existing report **P2-9** (focus visible but not themed / stale ring); this adds: forward
`Tab` ×8 also shows *no* indicator at all, and `.bp-row:focus` is suppressed by CSS.

---

### P2-4. Hover **Pin** action had no effect (3 attempts) — archive/unarchive in the same row work

**Repro**
1. Hover a row in Inbox until the two hover buttons appear; screenshot; confirm the tooltip reads
   `Pin` (`10-hover-pin-tooltip.png`).
2. Compute the button's pixel box from a hover/no-hover diff (≈ x375–397, y≈445–467 for a 360 px
   pane) and click its centre — tried (396,455), (386,456), (386,452).
3. Move the pointer away, wait ≥1.3 s, shot, diff list + chat pane.

**Expected**: the row is pinned and re-sorts to the top of the Inbox (fix batch 1 claims "pin
re-sort"), and/or a pin glyph appears on the row.

**Actual**: no list reflow, no pin glyph, no chat opened, no log message — three times. The sibling
archive button in the *same* actions box works (P2/works-well below), and the handler is wired
(`inbox.rs:385` `pin_btn.connect_clicked → state.toggle_pin`).

**Uncertainty**: it is possible the injected click is landing between the two 28 px buttons; I could
not rule that out, so this is filed as P2 "needs a manual click" rather than a confirmed break.

**Screenshot**: `docs/qa/probes/inbox-scroll/10-hover-pin-tooltip.png`.

---

### P3-1. New startup log noise on `46c3a57-dirty`

`session.sh log` (filtered, this build only):

```
Gtk-WARNING: Theme parser error: <data>:2054:3-10: No property named "display"   (×3)
Gtk-CRITICAL: gtk_widget_add_controller: assertion 'gtk_event_controller_get_widget (controller) == NULL' failed
```

Plus one more `Theme parser error … "display"` when toggling the theme (`Ctrl+Shift+D`). No panics,
no allocation-critical storm from this probe's actions (the old `Allocation width too small` family
still appears but is already P2-2 in `ui-qa-report.md`). Nothing crashed in ~50 min of driving.

---

## Works well

- **Hover archive → unarchive round-trip works** (spot-check requested by the coordinator):
  hovering a row reveals `Archive · Ctrl+E`; clicking it removes the row from Inbox
  (`08-archive-removed-rows.png`); `Ctrl+;` shows it at the top of **Archive**; the button flips to
  a tray icon (`Move to Inbox · Ctrl+E`) and clicking it removes it from Archive and restores it to
  Inbox (`09-unarchive-worked.png`). No crash, no log critical — this is the old P1-1 dead-end,
  fixed.
- **Click-to-open sync**: clicking a row opens that chat in the pane, and the open row gets the
  tint + accent bar + ring (`14-open-row-ring.png`); quick switcher (`Ctrl+K` → type → `Enter`)
  opens chats correctly too.
- **No visual glitches while scrolling** — sampled mid-scroll frames on both binaries
  (`11-fast-scroll-frame.png`, plus deep-scroll samples): no blank/empty rows, no tearing, no
  half-drawn cells, and **every avatar's initials matched its row name** (LL=Liam Larsen,
  DD=Diego Duarte, ES=Eli Silva, SB=Sana Berger, RK=Ravi Kim, NO=Noah Osei, HO=Hugo Osei,
  NB=Nora Berger, YF=Yuki Ferreira, phone-number rows show the handset glyph, group rows show
  member-initial grids). Row heights, timestamps, unread bars and badges stayed aligned during a
  500-notch burst; an overlay scrollbar thumb appears and tracks position.
- **Scrolling stays responsive**: 500 wheel events fired back-to-back without stalls or dropped
  frames beyond the expected cell creation; the list and chat pane never froze.
- Theme (`Ctrl+Space`… rather `Ctrl+Shift+D`), space toggle (`Ctrl+;`, once the chord is delivered)
  and the fixed 360 px inbox pane all behaved as expected.

---

## Could not test

- **Real mouse wheel speed** — harness can only inject button4/5 (see P2-1 caveat).
- **Placing focus on the inbox list deterministically** — `focus_list()` is dead code, `Tab`
  traversal shows no indicator, so I could not prove "list focused" vs "some other widget focused";
  all arrow-key attempts failed regardless of where focus was.
- **Scroll-to-selection for chats opened elsewhere** (quick switcher / `Ctrl+U`): the confirming
  shots were contaminated by the switcher overlay; inconclusive.
- **Pin** — see P2-4 (needs a human click).
- **Extreme-speed tearing** — software rendering + `grim` caps achievable scroll rate at ~100
  events/s (~600 px/s); faster kinetic/flick scrolling (touchpad) can't be injected.
- Live backend, real avatars/media, and `BEEPER_BENCH` timings (another probe owns those).

---

## Counts

**P0 = 0 · P1 = 1 · P2 = 4 · P3 = 1 (6 total)**
