# Probe: rich timeline items (`timeline-rich`)

Date: 2026-11-14
Probe id: `timeline-rich`
Scope: reply quotes, reaction pills, link preview cards, edited markers, redaction
placeholders, notices/join events, delivery ticks (per network).
Matrix: light + dark, 1340×860 and 900×800 (scale 1).
Build: frozen `/tmp/blqa/bin/current` → `beeper-lite-ac4db01-dirty` (16:24), mock backend only.
Session: `timeline-rich-1` (1340×860 → resized 900×800), stopped at the end of the run.
Screenshots: `docs/qa/probes/timeline-rich/`.

**Counts: P0 = 0, P1 = 0, P2 = 3, P3 = 4 (7 total, 4 of them new vs `ui-qa-report.md`).**

---

## P2 — major

### P2-1. Clicking a reply quote does nothing (no jump, no highlight)

Spec §4.2: *"clicking it scrolls to and **highlights** the original"*.

Repro:
1. Open any chat that has a reply (e.g. Hugo Okafor → scroll so a quoted message is visible;
   group chats show them constantly).
2. Click the quote block (sender name + excerpt) inside the bubble.

Expected: timeline scrolls to the quoted message and flashes/highlights it.
Actual: nothing happens — no scroll, no highlight, no hover/press feedback, no pointer-cursor
change. Before/after shots are pixel-identical apart from the cursor
(`timeline-rich/11-replyquote-after-click.png` vs `14-light-1340x860-overview.png`;
quote detail in `05-replyquote-zoom-light.png`).

Notes: the quote is rendered purely as labels — `crates/app/src/ui/chat.rs:542-547` sets the
sender/excerpt and visibility and attaches no gesture controller; `style.css` has no
`.bp-quote:hover`/`:active` rule, so it does not even advertise clickability. This is the
signature Beeper interaction for replies (spec §4.2 "Replies"). Related to known **P1-7**
(messages are render-only) but P1-7 does not cover the quote→original jump, so recording it
separately.

### P2-2. Delivery ticks are illegible, and delivered vs read are visually identical

Repro:
1. Any chat; look at the timestamp row of an own (purple) bubble, or zoom a region shot
   (`timeline-rich/10-tick-zoom-light.png`, `06-dark-reactions-quote-tick.png`).

Expected (spec §4.2): `✓` sent / `✓✓` read, network-specific styles on (WhatsApp blue double
checks, Slack/Discord none), failed → red + Retry.
Actual:
- `✓✓` renders as two nearly-overlapping diagonal strokes; at a glance it reads as `//`, not as
  checkmarks (`.bp-tick { font-size: 10px; letter-spacing: -1.5px; }` in `style.css:380-387`
  pulls the two glyphs into each other).
- **Delivered and read are indistinguishable**: both set the text `✓✓`
  (`chat.rs:979-990`, `SendStatus::Delivered`/`Read`), and the only difference is the colour
  alpha — `.bp-bubble.own .bp-tick` = `white 0.78` vs `.bp-bubble.own .bp-tick.read` =
  `white 1.0` (`style.css:601-607`). On the purple bubble that difference is invisible, so the
  user cannot tell delivered from read. A freshly sent message showed the same `//` at 550 ms
  and at 2.8 s (`timeline-rich/…` send captures).
- Sent (`SendStatus::Sent`, single `✓`) does differ by glyph count — only reachable on SMS
  chats in the mock; not captured visually (see "could not test").
- No network-specific styling at all: `update_ticks()` takes no network argument
  (`chat.rs:979-990`) and no `.bp-tick` rule is network-scoped. This is known **P3-2**;
  the *new* information here is the illegible glyph spacing and the read==delivered tie.
- **Code-level (not reproducible in mock): the failed state would not be red on own bubbles.**
  `.bp-tick.failed { color: @bp_danger; letter-spacing: 0; }` (`style.css:396-399`) has
  specificity 0-2-0, while `.bp-bubble.own .bp-tick { color: alpha(#fff,0.78); }`
  (`style.css:601-604`) has 0-3-0 and wins → `Retry` would render **white with
  `letter-spacing: -1.5px`** (letters squashed together) on an own bubble, instead of the
  spec's red + Retry. Mock never produces `SendStatus::Failed`, so no screenshot.

### P2-3. Reaction pills are inert — clicking a pill does not toggle it

Spec §4.2: *"click a pill to toggle"* (and double-click → quick reaction, `Ctrl+Shift+R`).

Repro:
1. Find a message with a reaction (e.g. Hugo Okafor: `🤩 1` under the photo gallery).
2. Click the pill.

Expected: reaction toggles (count decrements/increments, my reaction gains/loses the highlight).
Actual: no change — count and border identical before/after
(`timeline-rich/07-reaction-mine-light.png` vs `09-reaction-pill-after-click.png`); no hover or
press state either. This confirms known **P1-7** (no reaction interaction) with pointer-click
evidence — the earlier report only exercised keyboard/hover paths. New details beyond P1-7:
- "Your own reaction highlighted" is only a 1 px accent border (`.bp-reaction.mine`,
  `style.css:691-697`) — subtle but present and correct in both themes
  (`07-reaction-mine-light.png`, `06-dark-reactions-quote-tick.png`).

---

## P3 — nits

### P3-1. Reactions beyond 4 are dropped silently (code-level)

`chat.rs:839` renders `md.reactions.iter().take(4)` with no `+N` overflow chip, and the
FlowBox allows 6 per line (`chat.rs:254`) so a 5th pill would wrap to a new row with no
indication that anything is missing. Spec describes a "pill cluster" with multi-reactor
avatars. **Not visually verifiable**: the mock attaches at most one reaction per message
(`backend.rs` reaction block only ever rebuilds `out.last()` once), so >1 pill per bubble never
occurs — hence no wrapping/overflow screenshot either.

### P3-2. Link previews: the raw URL in the message text is not link-styled, and the thumbnail is always a placeholder

Repro: any message with a preview, e.g. Hugo Okafor →
`timeline-rich/01-linkcard-light-1340.png`, `02-linkcard-dark-own.png`,
`03-light-900x800-linkcard.png`, `04-dark-900x800-linkcard.png`.

- The body text `look at this https://seriouseats.com` / `… — https://inkandswitch.com`
  renders as plain body text: no link colour, no underline, no click-to-open.
- The card's "image" is always the same generated gradient + sparkle glyph
  (`chat.rs:802-831` always installs the same `link_thumb` draw func) — there is no
  image-less variant and no real preview image, so "with/without an image" cannot be compared.
- Card layout itself is good: site name (accent, 9 px), bold title (11 px), description
  (10 px) — all single-line ellipsized (`chat.rs:231-238`), and at 900 px the long description
  correctly truncates with `…` (`03`/`04`). No overflow or clipping at either size, light or
  dark, own or incoming bubble. Font sizes (9–11 px) are on the small side but readable.

### P3-3. GTK rejects `display: none` in `style.css` — compact composer foot never hides

`session.sh log timeline-rich-1` (on CSS reload / theme switch):

```
Theme parser error: <data>:1996:3-10: No property named "display"
```

`style.css:1997-1999` (`.bp-composer-area.compact .bp-composer-foot { display: none; }`) — GTK4
CSS has no `display` property, so the declaration is dropped and the compact-mode toolbar stays
visible. Outside my area (composer/compact mode, being edited by another agent) — flagging the
log line only; no screenshot.

### P3-4. Chat header lags the timeline on chat switch (seen once)

After clicking the **Node Ops** row at 900×800, the timeline had already switched to Node Ops
(senders "Oskar Walter", "Jae") while the header still read `Hugo Okafor / Telegram · direct
message` and the inbox still highlighted Hugo Okafor; ~2 s later both caught up
(`tr1-nodeops.png` → `tr1-nodeops2.png`, captured outside the probe dir). If reproducible this
is a wrong-network/wrong-chat header for up to a second. **Single occurrence — needs a
re-check by whoever owns chat switching.**

---

## Works well

- **Reply quotes** render correctly on both own and incoming bubbles: accent bar, bold sender
  (accent purple on incoming, white on own), grey/white excerpt, rounded inset panel — good
  contrast in light *and* dark, and they reflow cleanly at 900 px (`05`, `06`, `03`, `04`).
- **Reaction pills**: count renders (`🤩 1`, `🎉 3`), own reaction gets the accent border,
  pills stay inside the bubble at both widths, legible in both themes.
- **Link preview cards** work on own and incoming bubbles in both themes and both widths;
  long descriptions ellipsize instead of overflowing.
- **Notices/join events**: `Theo Moreau joined the chat` renders as a centred italic grey line
  between messages, distinct from bubbles (`12-group-notice-reply-light-1340.png`); the mock's
  other notice kinds ("changed the subject", "pinned a message") use the same path.
- **Group timeline**: per-sender name colours, reply quotes inside group bubbles, unread
  "New messages" divider, typing indicator all present and consistent.
- **Ticks do update live**: sending a message transitions Sending → Delivered (550 ms) → Read
  (2.8 s) through the `status-changed` signal (`chat.rs:856-867`) — no manual refresh needed.
- **Log hygiene**: no panics, no new criticals — 2065 `Gtk-CRITICAL` lines are all the known
  `AdwBin needs at least 300` family (known P2-2). The only *new* log line is the CSS
  `display` parser error (P3-3 above).

---

## Could not test

- **Edited markers** — the mock never sets `MsgData.edited` (`model.rs:408/456`, `backend.rs`
  has no edit path) and there is no edit UI (no `↑`-to-edit, no context menu), so the
  "… · edited" label (`chat.rs:1439-1440`) is unreachable in this harness. Code path exists and
  looks sane; rendering unverified.
- **Redaction placeholders** — mock never sets `deleted`; "Message deleted" only exists in the
  live Matrix mapper (`live/timeline.rs:575,729`) and there is no delete UI. Untestable here.
- **Failed tick / Retry** — mock has no failure path; the red-colour override is a code-level
  suspicion only (P2-2).
- **Sending (`⋯`) tick** — the state lasts <550 ms and each harness `shot` takes ~1 s, so it
  could not be captured.
- **Multi-reaction overflow/wrapping** and the `take(4)` cut-off — mock produces ≤1 reaction
  per message (P3-1).
- **Link preview without an image**, **YouTube/Tweet special previews** — not modelled by the
  mock (every preview gets the same generated thumbnail).
- **Slack / "Other"-network tick style** ("Seen by …", no ticks) — the mock chat set only
  uses the 6 weighted networks (WhatsApp/iMessage/Telegram/SMS/Signal/Discord), no Slack;
  Discord's `SendStatus::None` → no tick text is code-verified but was not captured in a
  Discord chat.
- **"Seen by N" on hover of your tick** (spec §4.2) — hover on the tick itself was not
  exercised; **link-card click-through** (opening the URL) not exercised.
- **Consecutive-reply vertical-line grouping** (spec §4.2) — known **P3-1**, not re-tested.
