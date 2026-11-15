# Composer probe (`composer`)

Scope: message composer only — Enter/Shift+Enter, auto-grow & max height, long
text, emoji input, reply bar, focus after chat switch, placeholder, attach/emoji
buttons, send-button state.

* Harness: `scripts/qa/session.sh`, sessions `composer-1` (snapshot `ac4db01`,
  16:41–17:39) and `composer-2`/`composer-3` (snapshot `f6243b6`, current
  `/tmp/blqa/bin/current`, 17:5x–18:2x), 1280×800@2x, light, 20 mock chats.
* Screenshots: `docs/qa/probes/composer/`. Several checks were done by decoding
  grim PPM/PNG output pixel-by-pixel (the QA read-back of PNGs was unreliable
  after a provider interruption, so every claim below is backed by a pixel
  measurement, not just an eyeball).
* Note: `session.sh shot` geometry must be **one quoted argument** in the form
  `x,y WxH` (`shot <name> <file> "655,690 625x110"`); an unquoted/space-split
  geometry silently degrades to a full-screen shot.

---

## Issues

### P1-1. Composer input renders **blank**: typed text and placeholder are invisible

* **Build:** `f6243b6` (current frozen binary). **Not** reproducible on the
  earlier snapshot `ac4db01`, where text painted normally → regression between
  those two snapshots.
* **Repro:** open any chat, click the input, type `hello` (or press
  `Ctrl+A`, `BackSpace` on a non-empty box).
* **Expected:** the text (`hello`) is drawn in the input box; after clearing,
  the `Write a message…` placeholder is drawn again.
* **Actual:** the input box interior is pure white — no glyphs, no caret, no
  placeholder — while the state is otherwise correct:
  * typing enables the send button (purple `#7c5ce4`), i.e. the buffer really
    holds the text and `Enter` will send it;
  * after `Ctrl+A`+`BackSpace` the send button disables again, but the
    placeholder does **not** come back;
  * the box height still tracks `line_count` correctly (46 / 62 / 82 px for
    1 / 2 / 3 lines), so the layout updates while the drawing does not;
  * once enough text is typed for the box to grow to ≈250 px the text suddenly
    appears (box top y=504, 12 rows of glyphs).
* **Pixel evidence** (input-row interior x 703–1195, y 712–754, sampled):

  | state | non-white px in input row | send button |
  |---|---|---|
  | typed `WWWWWWWWWW` (`30-input-blank-send-enabled.png`) | **0** | enabled |
  | cleared (`31-empty-no-placeholder.png`) | **0** | disabled |
  | 14-sentence paragraph (`32-long-text-painted.png`) | 1647 | enabled |

  Confirmed twice with two independent decoders (grim PPM and my own PNG
  decoder) captured back-to-back, so it is not a stale-frame artefact.
* **Impact:** the user cannot see anything they type (or the placeholder) in the
  most common states; invisible text is silently sent with `Enter`.
* **Location:** `crates/app/src/ui/composer.rs` — the `GtkOverlay`
  (`text_overlay`, lines 103–106) holding `text` + `placeholder`, and the
  `buffer.connect_changed` handler that calls `tv.set_height_request(h)`
  (lines 162–178); CSS `.bp-input` / `.bp-placeholder`
  (`crates/app/src/style.css:861-881`).

### P2-1. Reply bar can never be opened (and Esc can't cancel it)

* **Repro (any of):** hover a timeline message; right-click it; focus the
  composer and press `Ctrl+Shift+R`; press `Ctrl+Shift+↑`.
* **Expected (ux-spec §4.3, §5):** a quoted reply/preview bar above the input
  with an × to cancel; `Esc` cancels it.
* **Actual:** nothing happens — no reply bar is ever shown, so the bar's own
  cancel control and the `Esc`-to-cancel path are unreachable. In the composer,
  `Esc` does nothing at all (the window-level handler only closes the quick
  switcher / info sidebar / compact list, `ui/mod.rs:770`).
* **Screens:** `33-hover-no-message-actions.png`,
  `34-ctrlshiftr-no-reply-bar.png` (identical to the pre-`Ctrl+Shift+R` shot).
* **Location:** `crates/app/src/ui/composer.rs:302` `show_reply()` has **no
  callers anywhere in the crate**; `clear_reply()` is only called from
  `chat.rs:1661`. Related: existing `P1-7` (no message actions) and `P2-5`
  (missing `Ctrl+Shift+R`); the new information here is that the composer's
  reply bar itself is dead code and `Esc` is not wired to it.

### P2-2. Attach and emoji buttons do nothing

* **Repro:** click the paperclip (logical ≈ 740,770) or the smiley
  (≈ 767,770) in the composer footer.
* **Expected (ux-spec §4.3 / PLAN):** file chooser; emoji & sticker picker.
* **Actual:** no dialog, popover, toast or state change. Pixel-diff before/after
  each click shows only the button's own focus ring (~94 px) plus the unrelated
  timeline scrollbar/cursor; nothing else on screen changes.
  Verified on both snapshots (`15-attach-button.png`,
  `14-emoji-button.png`, plus PPM diffs on `f6243b6`).
* **Location:** `crates/app/src/ui/composer.rs:62-72` — the buttons are built,
  styled and appended but have no `connect_clicked`.

### P2-3. Draft typed in one chat is lost when you switch chats

* **Repro:** in Hugo Okafor type `draft` (send button turns purple) → click
  `Miles Olsen` → click back to `Hugo Okafor`.
* **Expected:** per-chat draft restored (the inbox already renders `Draft: …`
  rows, so drafts are a product concept).
* **Actual:** composer is empty and the send button is disabled after returning
  (`d1/d2/d3` PPM series: enabled → disabled → disabled). Same on both
  snapshots (`17-back-to-chat1.png`).
* **Location:** chat open/close path in `crates/app/src/ui/chat.rs`
  (`composer.clear()` on switch, no per-chat buffer).

### P3-1. Composer hint label is dead code

`"Enter to send · Shift+Enter for a new line"` is created with
`set_visible(false)` (`composer.rs:98-101`) and never shown anywhere — users
never get the affordance hint the spec's quick-actions row implies.
(`composer.rs:98`)

### P3-2. Long-content max height is ~305 px, not the spec's ~40 % of the pane

On `f6243b6` the input box stops growing at **305 px** (measured: box top
y=451 with 1763 chars, unchanged after adding 1374 more) ≈ 43 % of the 704 px
chat pane (spec §12: “max ~40 %”, ≈282 px). The `146 px` cap written in
`composer.rs:175-176` (`clamp(…, 132) + 14`) is not what is enforced — growth is
content-driven until the layout limit. Text beyond the box scrolls inside the
`GtkTextView` (caret follows typed text).

Historical: on the previous snapshot `ac4db01` there was **no cap at all** —
the same 1763-char paste produced a 486 px box and a ~4640-char paste a 601 px
box, squeezing the timeline to a ~60 px sliver
(`11-verylong.png`, `12-extreme.png`, PPM column scans). If that build is still
in circulation anywhere, this was a P2; on the current binary it is a P3.

---

## Works well

* **`Enter` sends**: buffer cleared, send button returns to disabled, bubble
  appears in the timeline, focus stays in the composer (verified on both
  snapshots; `05-after-enter.png`, PPM `e1→e2`).
* **`Shift+Enter` inserts a newline** and does not send — box grows by one line
  per break (46 → 62 → 82 px measured for 1 → 2 → 3 lines);
  `09-shiftenter-verify.png`.
* **Auto-grow per line count and word wrapping** of a long unbroken paragraph
  both work; a 1763-char single line wraps to ~12–27 rows and everything is
  readable once the box grows (`32-long-text-painted.png`).
* **Send button gating**: disabled when empty *and* when the box contains only
  whitespace (placeholder stays up); enabled on real content — `trim()` in
  `submit()` also means `Enter` on whitespace sends nothing
  (`20-empty.png`, `21-whitespace.png`, `22-typed.png`).
* **Placeholder** `Write a message…`, footer tip `Mock backend — nothing leaves
  this window`, and the per-chat sending-account badge (Telegram blue →
  iMessage green) all update correctly on chat switch.
* **Focus**: the composer has focus at startup and is re-focused after
  switching chats — typing right after a chat switch lands in the input (send
  button enables) on both snapshots.
* **Emoji input**: typed emoji render in full colour in the input and in sent
  bubbles (`13-emoji.png`).
* **No new GTK criticals** from any composer interaction — the log only shows
  the already-filed `P2-2` `AdwBin` width warnings.

---

## Could not test

* **Starting/cancelling a reply** — no entry point exists (P2-1), so the reply
  bar's layout, its × button and `Esc`-to-cancel are untestable.
* **Real paste** — the harness has no clipboard tool (`wl-copy` unavailable);
  long text was fed through `wtype type`, which is not the same code path as
  `Ctrl+V` (GtkTextView paste).
* **Attachment picker / emoji picker behaviour** — buttons are inert (P2-2).
* **`↑` on an empty composer (edit last message)** and the quick-actions row —
  not exercised in the time box.
* **Reliable text entry via harness**: `wtype` intermittently drops the first
  character(s) of a `type` call (e.g. `hello` → `ello`, `line 03` → `03`), so
  exact string content was verified only where noted; every finding above was
  cross-checked with pixel measurements rather than trusting the typed text.
