# Probe: timeline-text

Probe id: `timeline-text` · Date: 2026-11-14
Area: message grouping, in-bubble timestamps + hover tooltips, day/unread dividers,
long text / long URLs, emoji-only, RTL/mixed scripts, link detection, selection/copy,
scroll-to-bottom on open and on new messages, back-pagination.

All runs were headless mock (`BEEPER_MOCK=1`), window 1340×860:

| session | size | scale | theme | binary (frozen) |
|---|---|---|---|---|
| `timeline-text-1` | 1340×860 | 1 | light → toggled dark (`Ctrl+Shift+D`) | `beeper-lite-ac4db01-dirty` |
| `timeline-text-2` | 1340×860 | 1.5 | light | `beeper-lite-f6243b6-dirty` |
| `timeline-text-3` | 1340×860 | 1.5 | dark (started `--theme dark`; see note below) | `beeper-lite-75a6ad0-dirty` (current `bin/current`) |

Sessions were stopped afterwards; no processes left behind. Screenshots in
`docs/qa/probes/timeline-text/`.

**Severity counts: P0 = 0, P1 = 0, P2 = 4, P3 = 3 (7 new issues).**

Note on themes: `--theme dark` produced a dark UI at startup (`13-dark-1.5-timeline.png`,
mean luminance 33) but the same session rendered light ~5 min later with no input — the
initial `BEEPER_THEME` value appears to be overwritten once settings load. Dark was therefore
also exercised by toggling live in session 1.

---

## P2 — major/minor but user-visible

### P2-1. A just-sent message lands below the fold; you must scroll to see it

Repro (light 1×, `timeline-text-1`, also seen at 1.5× in `timeline-text-2`):
1. Open a chat, scroll so the timeline is already near the bottom (or just open it).
2. Type a message in the composer, `Enter`.
3. Screenshot immediately.

Expected: the newest bubble is fully visible above the typing row (ux-spec §4.2/§5:
"on insert near bottom, `scroll_to` the last row").
Actual: only the top edge of the new bubble is inside the viewport; the rest sits under the
list bottom edge and the typing row. It stays that way when scrolling down a little
(`06-light-newest-clipped-before-scroll.png`) and only appears after scrolling further
(`07-light-newest-revealed-after-scroll.png`, `05-light-emoji-only-below-fold.png`).
Reproduced on 3 consecutive sends (long URL, emoji-only, short text) and on both scales.

Cause: `scroll_to(n-1, ListScrollFlags::NONE, None)` only guarantees *partial* visibility,
and it runs on an idle callback (`chat.rs:1714-1722`, same pattern at `chat.rs:1576` and
`chat.rs:1739`), i.e. before/without a bottom-alignment hint. A `RectHint::End` hint (or
scrolling after allocation) is needed.

### P2-2. URLs in message text are not detected as links and do nothing on click

Repro: open a chat with a link message (mock appends `https://inkandswitch.com`, or send
one), click the URL text in the bubble.

Expected: link styling (colour/underline) and click → open (Beeper opens the URL / shows a
hover affordance); at minimum a pointer cursor.
Actual: plain body-coloured text, no underline, cursor does not change, click produces no
action and no log entry — verified twice (`15-light-link-click-noop.png`,
`tt1-14` click + `Ctrl+A` still only selects). The rich link *preview card* renders well but
also has no click/gesture wired (labels built at `crates/app/src/ui/chat.rs:232-246`,
only `media` has a `GestureClick`, `chat.rs:183-213`).

### P2-3. Grouping ignores the time window — runs up to ~40 min are merged

ux-spec §4.2: "consecutive messages from the same sender **within a short window** are
grouped". `build_timeline` only compares sender / day / `is_me`
(`crates/app/src/ui/chat.rs:1831-1838`); there is no gap threshold.

Repro: hover the first bubble of a run and read the tooltip, then look at the run's
in-bubble timestamp.
Actual in `01-light-tooltip-fulltime.png`: "the meetup is on the 21st…" shows
`Sat 14 Nov · 07:05` on hover while the run's last message is stamped `07:44` — 39 minutes
in one group, so the earlier message shows **no time at all** unless you hover it.
Mock gaps are 90–2600 s (`backend.rs:1050`), so this is the normal case, not an edge case.

### P2-4. `Gtk-CRITICAL` on every chat open: controller added twice

`session.sh log` after opening a chat (reproduced on the current frozen binary
`75a6ad0-dirty`, session `timeline-text-3`):

```
Gtk-WARNING **: Theme parser error: <data>:2019:3-10: No property named "display"
Gtk-CRITICAL **: gtk_widget_add_controller: assertion 'gtk_event_controller_get_widget (controller) == NULL' failed
```

The CRITICAL means a row/widget that already owns a controller gets another one attached
(during list-row reuse on chat switch) — the second attach is silently dropped, which can
leave recycled rows without their gesture (hover/click). Location: the timeline/list row
factory paths that call `add_controller` — `ui/chat.rs:213/766/780`, `ui/inbox.rs:179/195`.
Not listed in `docs/qa/ui-qa-report.md`.

---

## P3 — nits

### P3-1. CSS rule ignored: `display` is not a valid GTK property (compact composer foot)

Same log line as above: `<data>:2019` → `crates/app/src/style.css:1996-1999`
(`.bp-composer-area.compact .bp-composer-foot { display: none; }`). GTK CSS has no `display`
property, so the whole rule is dropped and the compact composer foot is never hidden.

### P3-2. Clicking a message body steals focus from the composer

Repro: click any message text (needed to select/copy), then type.
Expected: typing still reaches the composer (Beeper keeps composer focus until you commit to
the text).
Actual: nothing appears in the composer (`04`/`tt1-21-focus.png`: composer empty after
`type focusTest`); the user must click the field again. The selectable label takes focus and
shows a caret (`tt1-18a.png`).

### P3-3. Some per-sender name colours are low contrast

Group sender names use the avatar palette (`util.rs:80-92`). "Tess" gets `#b8872b`, which
reads as near-black/olive on the light bubble and is dim on dark
(`02-light-group-open-bottom.png`, `09-dark1x-group.png`). Not a functional break, but the
"per-sender colour" signal is weak for those indices.

---

## Works well

- **Grouping by sender**: one avatar + one sender name per run, 2 px intra-group spacing,
  `cont`/`tail` bubble shaping, avatar faded on continuation rows — matches spec (§4.2,
  §12.3). Verified in a 25-person group at 1× and 1.5×, light and dark.
- **In-bubble timestamp only on the last message of a run**, format `HH:MM` (24 h), ticks
  next to it on own messages; never repeated inside a run.
- **Hover tooltip with full timestamp** — `Sat 14 Nov · 07:05` style, works on every message
  row, in light and dark, at 1× and 1.5× (`01`, `10`, `12`); ~500 ms delay as documented.
- **Day dividers** (`Today`, `Yesterday`, `Thu`, …) between days, reset the group, centred
  pill (`03`, `09`); **unread "New messages" divider** in accent styling sits above the first
  unread message and also breaks grouping — correct in every chat tested with unread.
- **Scroll-to-bottom when a chat opens** works at both scales and in both themes; with few
  unread messages the divider stays in view (`02`, `11`).
- **Very long unbroken strings**: a 130-char URL wraps with `WrapMode::WordChar`
  (`chat.rs:139-143`), stays inside the bubble, no overflow past the 16 px pane margin
  (right edge measured at x=1323 of 1340), timestamp/ticks still fit (`04`).
- **Emoji-only messages** render as a normal small bubble with the timestamp and ticks
  (`05`); emoji inside text and reaction pills render correctly in both themes.
- **RTL / mixed scripts**: the mock has none (noted), so I sent one —
  `مرحبا … this is mixed … مرحبا …` composes and renders right-to-left with the LTR run
  embedded correctly, in the composer and in the bubble (`08`).
- **Selection and copy work**: click a bubble body → caret, `Ctrl+A` selects, `Ctrl+C`
  copies — verified against the real clipboard with `wl-paste`
  (`look at this https://inkandswitch.com`). The highlight is a subtle tint
  (light: `#f1eff6` → `#dedce3`; dark: `#23212c` → `#393741`) — visible, just understated.
  *This refines `ui-qa-report.md` P1-7, which says there is no message selection: selection
  via click + keyboard does exist; only the context menu / hover actions are missing.*
- **Sending scrolls to bottom** for the first send from deep in history, and the mock
  auto-reply/typing indicator keep working; no GTK criticals during scrolling or sends
  beyond the two listed above.

---

## Could not test

- **Back-pagination**: the hook exists (`ui/chat.rs:1301-1317`, `feed.paginate(30)` when
  `vadjustment.value() ≤ 48`), but the mock path never sets `pane.live`
  (`chat.rs:1558-1563` returns `None` for the mock backend), so `feed` is always `None` and
  the whole branch is dead in this harness. All 3 days of history are pre-loaded instead;
  scrolling to the top simply ends at the oldest generated message with no loading
  indicator. Needs the live backend (explicitly out of scope for this probe).
- **Incoming message arriving while scrolled up** (does it yank the view?): the mock only
  auto-replies after *you* send, and that send itself scrolls to the bottom, so the two
  effects could not be separated.
- **Drag-to-select across bubbles** — the harness injects clicks only (no drag), so
  selection was exercised with click + keyboard.
- **Clicking the link-preview card** — no card was on screen at the moment of the click
  test; only the URL text click was performed (card has no gesture in code, see P2-2).
- **`Seen by N` hover on read receipts** (spec §4.2) — not wired in this build; out of this
  probe's core list anyway.

## Overlap with `docs/qa/ui-qa-report.md`

- **P1-7** (no message actions) — new information: selection/copy *does* work (above).
- **P1-4** (sending does not update the inbox) — new information: on `f6243b6` sending
  *did* update the row preview to `You: <text>`, move the chat to the top and clear the
  unread pill (`11`/`tt2-09`), so that part looks fixed; the "message vanishes on reopen"
  half was not retested here.
- **P2-2** (allocation warnings) — still present in every session; not repeated above.
- Nothing else in the report covered my area; P2-4 (`add_controller` CRITICAL) and the CSS
  `display` warning are **not** in the report.
