# beeper-lite — real-display UI QA report

Date: 2026-11-14
Tester: independent QA subagent (no source changes made)
Build: `nix develop -c cargo build -p beeper-lite-app` → `target/debug/beeper-lite`
(mtime 14:12, 179 MB debug). All testing with `BEEPER_MOCK=1`; the live account
was never contacted and no login flow was exercised.
Note: other agents continued editing `crates/app` during this session (compact
mode, Ctrl+Tab, classic-sync). The binary under test was frozen at
`/tmp/blqa-realdisplay/beeper-lite` (the 14:12 build), so a few findings below may
already be addressed in the current working tree; they are accurate for the
tested build.
Display: Hyprland 0.57.1 / Wayland, 2256×1504 @ scale 1.5667, 24h clock.
Window: 1340×860 floating unless stated. Screenshots via `grim`, input via
`wtype`. Hyprland 0.57 exposes cursor movement but no click dispatcher, so
**pointer clicks, drags, wheel and waveform scrubbing could not be injected**;
hover states were exercised with `hl.dsp.cursor.move`, everything else by
keyboard. All changed Hyprland state (floating/half-tile) was restored and the
QA app processes were closed.

Severity counts: **P0 = 2, P1 = 7, P2 = 10, P3 = 7 (26 total)**.

Evidence directory: `docs/qa/screens/`, `docs/qa/rss-3min.log`,
`docs/qa/bench-scroll.log`, `docs/qa/crash-archive-switch.log`,
`docs/qa/crash-archive-switch-toggle.log`.

---

## P0 — blockers

### P0-1. Chat Info → “Archive chat” switch aborts the app (`RefCell already borrowed`)

Repro:
1. Open any chat (mock), press `Ctrl+I` (Chat Info opens).
2. `Tab` until the focus ring is on **Archive chat** (`docs/qa/screens/28-chat-info-archive-switch-focus.png`).
3. Press `Space`.

Expected: chat is archived (panel switch on, chat leaves Inbox).
Actual: process aborts ~1 frame later with
`thread 'main' panicked at crates/app/src/state.rs:775:32: RefCell already borrowed`
→ `panic in a function that cannot unwind` → `aborting`. Window disappears, no
error UI. Reproduced 100 % (twice, from a clean launch).
Screenshot/evidence: `docs/qa/crash-archive-switch-toggle.log` (backtrace through
`info.rs:280` → `gtk_switch_set_active` → `ChatInfoPanel::wire_toggles` closure →
`state.rs:775`).
Cause: the `state_set` handler in `crates/app/src/ui/info.rs:196-210` keeps a
`panel.state.current_chat.borrow()` alive while calling
`panel.state.archive(&chat)`, which does `current_chat.borrow_mut()` at
`state.rs:775`. `ChatInfoPanel::refresh` (`info.rs:280`) also calls
`set_active`, so it fires outside a user toggle as well. Fix: clone the chat
outside the borrow (drop the `RefCell` guard first) and/or block the switch
signal while syncing state.

### P0-2. Opening an archived chat via `Ctrl+K` while Chat Info is open also aborts

Repro:
1. Open a chat, `Ctrl+I` (Chat Info open).
2. `Ctrl+K`, type the name of an **archived** chat (quick switcher searches the
   whole store, including archived rooms), press `Enter`.

Expected: the archived chat opens.
Actual: same `RefCell already borrowed` abort. Hit during the rapid-switching
stress run; evidence `docs/qa/crash-archive-switch.log` (backtrace through
`quick.rs:264` → `state.rs:703` → `chat.rs:1486` → `info.rs:280` → `state.rs:775`).
Same root as P0-1: `info.refresh` programmatically sets the archive switch and
the handler re-enters `archive()`. Note that even with the `RefCell` fixed, this
path would call `archive()` on an already-archived chat and close the chat pane.

---

## P1 — major

### P1-1. Archive is one-way: there is no way to unarchive

Repro: `Ctrl+;` (Archive), hover an archived row (`docs/qa/screens/07-light-archive.png`),
click/tooltip **Archive** on the hover actions.
Expected (Beeper): Unarchive; archived chats return to the Inbox on any activity.
Actual: the hover button always calls `state.archive()` (tooltip “Archive”, icon
looks like a bin), i.e. re-archives. `state.unarchive()` exists
(`state.rs:781`) but is dead code — never called anywhere. Archive view even
shows the Inbox-only hover actions (spec says hover actions are Inbox-only).
There is no context menu or multi-select as an alternative. This makes Archive a
data-loss-feeling dead end.
Location: `crates/app/src/ui/inbox.rs:358`, `state.rs:761-787`.

### P1-2. Attention banner inflates the inbox pane to ~634 px; chat pane is cramped

Repro: default 1340×860 window, light or dark (`docs/qa/screens/03-light-window-only.png`,
`05-light-mila-chat.png`).
Expected (ux-spec §12.2): inbox pane 360 px default (min 260, max 480), user-draggable.
Actual: inbox measures ≈634 px at 1340 width; at 900 width it drops to ≈393 px
and the banner re-wraps; at the 853 px window minimum it is ≈353 px. The alert
subtitle label (`wrap=true`, no `max-width-chars`) contributes its full natural
width, so the pane grows whenever there is slack. There is no drag handle and
no persisted pane width. Consequence: the chat pane only gets ~630 px at the
default window size and ~430 px at 853, with large airy bubbles.
Location: `crates/app/src/ui/inbox.rs` (`set_width_request(348)`, alert label
around lines 537-552), `style.css` `.bp-alert`.

### P1-3. Empty Inbox and empty Archive are blank — the empty state never appears

Repro: `BEEPER_MOCK=1 BEEPER_MOCK_CHATS=0` → `docs/qa/screens/22-light-empty-inbox.png`;
`Ctrl+;` → `docs/qa/screens/23-light-empty-archive.png`.
Expected (ux-spec P0 / §3.4): “Inbox zero” state with copy and a shortcut to
Archive; plain empty text in Archive.
Actual: the inbox column is entirely blank in both spaces. The “You're all
caught up” widget exists (`inbox.rs:614-626`) but the stack is only switched to
`"empty"` from `model.connect_items_changed` (`inbox.rs:731-739`); with an
initially empty model no change signal fires, so it stays on the (empty) list.
Also affects a network filter that yields zero rooms on first load.
Location: `crates/app/src/ui/inbox.rs:731-739`.

### P1-4. Sending does not update the inbox preview, timestamp, unread or order

Repro: open a DM (`Tess Larsen`), type `hello QA`, `Enter`.
Expected: row preview becomes “You: hello QA”, timestamp now, chat moves to the
top of the sort order, unread cleared.
Actual: the bubble appears in the timeline and ticks update, but the inbox row
still shows the old preview (“I'll bring dessert”), the old “Sun” timestamp, the
old unread count (15) and the old position
(`docs/qa/screens/27-send-not-in-inbox-preview.png`). The message also vanishes
from the timeline when the chat is closed and reopened, because
`MockBackend::send` never stores the message (`backend.rs:1114-1120`); the UI
only appends to its local timeline store (`chat.rs:1566-1569`). A user would
think the send failed.
Location: `crates/app/src/ui/chat.rs:1555-1600`, `crates/app/src/backend.rs:1114`.

### P1-5. Minimum window width is ~853 px; no compact/single-pane mode at 600 px

Repro: resize the window to 600×800.
Expected (ux-spec §12.1/PLAN): below ~720 px the list collapses to a single pane
with a back button.
Actual: Hyprland clamps the window to **853×800** (child minimums); the request
for 600 is ignored. At 853 the favourites strip is clipped with no scroll
affordance and the chat is squeezed (`docs/qa/screens/21-light-853px-min.png`,
`20-light-900px.png`). STATUS already lists the missing auto-collapse as a gap;
a compact mode is being added by other agents but is **not in the tested binary**
(mtime 14:12). The hard minimum makes the app unusable on small displays /
side-by-side.
Location: `crates/app/src/ui/mod.rs` (`main` GtkBox with rail + inbox(348) +
OverlaySplitView), `inbox.rs:437`.

### P1-6. `Ctrl+K` search ranking puts member matches above exact title matches

Repro: `Ctrl+K`, type `tess`.
Expected: “Tess Larsen” (exact/prefix direct chat) first; member matches after.
Actual: the first result is **Trail Running** (a 25-person Signal group with a
member named Tess); pressing Enter opened the group and a test message was sent
there by mistake. With `mila`, member-matched groups (“Soccer Parents”, “Design
Critique”) are interleaved between title matches.
Screenshots: `docs/qa/screens/24-quick-switcher-light.png`, `25-...query.png`.
Location: `crates/app/src/ui/quick.rs` — the custom filter does a substring
match over name + member names and the sorter only sorts by recency; there is no
score (title prefix > title substring > member match).

### P1-7. No message actions: right-click menu, hover reply/react, keyboard reactions

Repro: select or hover any timeline message.
Expected (ux-spec P0 #6/#8/#10): right-click Reply/React/Copy/Forward/Bookmark/
Mark unread/Report; double-click quick reaction; `Ctrl+Shift+R`.
Actual: messages are render-only. No context menu, no hover action row, no
reaction toggling, no copy/forward/bookmark, no message selection or keyboard
navigation. This is the largest remaining interaction gap versus Beeper and is
partly acknowledged in STATUS (“reactions rendered only”).
Location: `crates/app/src/ui/chat.rs` (timeline factory has no gesture
controllers on bubbles).

---

## P2 — minor/major polish

### P2-1. Chat Info is a squeezing split, and its controls are semantically wrong

- `AdwOverlaySplitView` shrinks the chat content (to ~315 logical px at 1340,
  right at the chat pane's 300 px minimum) instead of overlaying it as the spec
  describes (`docs/qa/screens/08-light-chat-info.png`).
- “Archive chat” is an action exposed as a toggle switch (and crashes, P0-1);
  “Pin to top”/“Mute” switches are acceptable but inconsistent with Beeper’s
  button rows.
- The header line repeats the network: `NETWORK / WhatsApp / WhatsApp · +1 415
  555 0142`.
- A 1:1 chat shows `PARTICIPANTS / Tess Larsen / “+ 1 other members”` (singular
  grammar, and it implies a second person in a DM).
Location: `crates/app/src/ui/info.rs` (`refresh`, subtitle formatting).

### P2-2. 440 Gtk-CRITICAL/warnings per session: sidebar min width 300 vs 286

Every `Ctrl+I` open (and rail collapse/resize/startup) spams
`Gtk-WARNING Trying to measure AdwBin ... needs at least 300` and
`Gtk-CRITICAL Allocation width too small. Tried to allocate 168x816` (also 183,
261, 278, 291 during the sidebar animation). Counted 440 critical + 440 warning
lines in one ~15-minute session (104 in a shorter one). The info panel root has
`set_width_request(300)` (`info.rs:38`) while the split is configured with
`set_min_sidebar_width(286.0)` (`mod.rs:500`), and the sidebar animates up from
0, so GTK measures below its minimum on every frame. Besides log spam this can
clip panel content.
Location: `crates/app/src/ui/mod.rs:500`, `ui/info.rs:38`.

### P2-3. Accounts/Settings issues

- The Settings popout has **no close button or window controls**; only `Esc`
  closes it (Hyprland owns no decorations). A pointer-only user cannot close it.
- Username subtitle prefixes `@` to emails → `@jon@icloud.com`
  (`docs/qa/screens/09-light-accounts.png`); `model.rs:653-660` should only add
  `@` for handles.
- The SMS account avatar renders the initials `(5` instead of a handset/`41`
  (clear in the dark capture; the light capture is too small to read).
- Dark-theme “Connected” and “Reconnect required” chips are dark text on a dark
  tinted pill with poor contrast (`docs/qa/screens/18-dark-accounts.png`).
- The screen is Accounts-only; there is no Settings navigation (General,
  Appearance, Notifications, Devices, Shortcuts) as the spec/STATUS require.

### P2-4. Muted chats show count pills; rail badges are capped at 99+

Repro: iMessage filter (`docs/qa/screens/06-light-network-filter-imessage.png`),
muted “Miles Olsen” shows a grey `2` pill; the Inbox rail badge shows `99+`
while the header count is 289.
Expected (ux-spec §3.4/§8): muted chats show a grey dot only for mentions/replies;
space badges show the unread-chat count (no arbitrary cap).
Location: `crates/app/src/ui/spacebar.rs:279-290`, inbox row badge logic.

### P2-5. Missing shortcuts/affordances advertised by the spec

`Ctrl+Tab` (cycle recent chats), `Ctrl+Shift+E` (archive all read), `Ctrl+F`
(search in chat), `Ctrl+J` command bar, message `Ctrl+Shift+↑/↓/R`, `Ctrl+Alt+↓/↑`;
`Ctrl+N` and `Ctrl+/` are toast stubs (“lands with the real backend”, shortcut
hint only). There is no cheat sheet. Empty-state hints only list three shortcuts.
Location: `crates/app/src/ui/mod.rs` key handler.

### P2-6. Quick-switcher clear control looks like a keycap badge outside the field

`Ctrl+K`, type anything: a solid dark-grey rounded chip with a white × (with a
left notch) sits at the card’s top-right, overlapping the rounded corner instead
of being a subtle inline clear icon (`docs/qa/screens/25-quick-switcher-query.png`).
It reads as a stray “backspace” key. Related: the focus ring on the first result
is system blue, not the app accent.

### P2-7. Viewer is a separate “Media” window; accent ring is system blue

Expected (spec §4.2/§12.1): in-app full-screen overlay with download/reply.
Actual: a separate 1060×760 “Media” window with its own title bar
(`docs/qa/screens/11-light-viewer.png`, `19-dark-viewer.png`). Fit/−/+ and the
filmstrip work, Esc closes, but the selected thumbnail ring is system blue
(#3584e4) rather than the purple accent. Arrow-key navigation was not verified
(no click needed, but the window’s key focus behaviour was not exercised after
the provider interruption).
Location: `crates/app/src/ui/viewer.rs`.

### P2-8. Add-network wizard form/UX defects

`docs/qa/screens/14-light-wizard-qr.png` (actually the 2FA step — see P3-6),
`15-light-wizard-imessage.png`, `16-light-wizard-cookies.png`,
`17-light-wizard-complete.png`:
- Primary “Continue” is enabled with all required fields empty (validation only
  after activation); looks ready when it isn’t.
- `Enter` in the sole text field does nothing (must Tab to Continue).
- The cookie URL is rendered fully **text-selected** (blue highlight) on open,
  which reads as a broken hyperlink.
- The “paste a Cookie header” `GtkTextView` is a square, borderless white box
  unlike the rounded entries; the “Paste a Cookie header…” label is cramped
  against the entry above it (no spacing).
- The success screen leaks the internal string `mock-remote`.
- “Done” is a small centered button while other steps use full-width primaries.
Location: `crates/app/src/ui/wizard.rs` (`render_cookies`, `render_complete`).

### P2-9. Accessibility: focus is visible but not themed; icon buttons lack names

- Focus rings use the system blue, clashing with the purple accent (composer
  toolbar, chips, switches, quick-switcher results, viewer filmstrip).
- The selected inbox row keeps a blue outline after focus moves to the composer
  (`docs/qa/screens/10-light-composer-long.png` and focus probes), i.e. a stale
  focus indicator.
- `paint::icon_button` only sets a tooltip (`paint.rs:600-607`); there is no
  `accessible-label`, so screen readers announce generic “button” for search,
  new-chat, info, menu, rail icons, etc.
- Keyboard-only users must Tab ~15–25 times to reach the inbox list; there is no
  shortcut to focus it, and `↑/↓` do nothing unless a row already has focus.
- `Shift+Tab` from the favourites strip produced frames with no visible change,
  suggesting some reverse-traversal targets have no focus indicator.

### P2-10. Inbox scroll is ~48 fps and retains +34 MiB

`BEEPER_BENCH=1` (debug, 1000-chat mock): 866 visible chats, 182 half-page steps
in **3797 ms** (≈20.9 ms/step ≈ 48 fps, below the 60 fps target), RSS
116,076 → 151,004 KB (**+34.1 MiB**) after one full-list scroll, peak 151,004 KB.
Data: `docs/qa/bench-scroll.log`. No stalls or dropped-input observed during
manual rapid scrolling; the list stayed responsive.

---

## P3 — nits

### P3-1. Reply grouping vertical lines are not implemented
Consecutive replies repeat a full quote block on each bubble instead of Beeper’s
signature vertical line grouping (spec §4.2, P0 #7). Visible in
`docs/qa/screens/05-light-mila-chat.png`.

### P3-2. Read-receipt styling is not network-specific
WhatsApp/iMessage/Signal/Telegram all render the same white double checks;
WhatsApp should be blue, and Slack/Discord should have no ticks. Invisible
separator between sent/delivered/read (only double checks shown) makes state
ambiguous. `crates/app/src/ui/chat.rs` tick rendering.

### P3-3. Rail space badge cap loses information
Inbox shows `99+` while the same space’s header count shows `289`; Beeper shows
the count on the space badge. Minor if intentional, but inconsistent within the
same screen.

### P3-4. Favourites is a single clipped horizontal strip, not a 2-row grid
Spec §3.3/§12.2: 2–7 columns, up to 2 rows, drag-reorder. At 853 px the strip is
cut mid-avatar with no chevrons/scrollbar (`docs/qa/screens/21-light-853px-min.png`);
drag-reorder is absent.

### P3-5. Header subtitle lacks account identity for DMs
`iMessage · direct message` / `WhatsApp · direct message` repeats the badge and
never says which account will send (Beeper shows the account/handle). Group
subtitles (`Signal · 25 people`) are fine.

### P3-6. Wizard QR preview hook lands on the 2FA step
`BEEPER_PREVIEW=wizard-whatsapp-qr` opens “Connect WhatsApp → Two-step
verification code” (`docs/qa/screens/14-light-wizard-qr.png`), not a QR. Either
`start_flow` polls the mock display_and_wait step immediately or the preview
mapping is stale; the real QR screen remains visually unverified. (The committed
`docs/screenshots/phase4-wizard-qr-*.png` may be stale.)

### P3-7. “no results” and other empty copy
The quick-switcher “No chats match that.” is good; the chat pane empty state is
“Everything, in one place” (marketing copy) instead of Beeper’s “Select a chat”
context, and it is also shown in Archive/Low Priority. Low impact.

---

## What works well

- **Overall visual language is convincingly Beeper-like**: 72 px spacebar,
  rounded active space pill, 40 px avatars with 15 px network badges, bold unread
  names, tinted unread/selected rows, 3 px accent bar, relative timestamps,
  purple unread pill, draft prefix, pin/mute glyphs, and a coherent purple accent.
- **Light + dark are both well tuned** and switch live with `Ctrl+Shift+D`; no
  restart, no flash, badges/ticks/tints follow (screens 03/04, 18/19). Text
  contrast in the main panes is good; the accent gradient mark is crisp at scale
  1.5667 (HiDPI rendering is sharp).
- **Inbox semantics look right**: pins sort first, archive/low-priority spaces,
  per-network filtering via rail and `Ctrl+1…6`, space-following counts, and
  hover archive/pin affordances with tooltips (`29-inbox-hover-actions.png`).
- **Chat view covers the P0 basics**: grouping with one avatar/timestamp per run,
  per-day dividers, **unread “New messages” divider**, replies with quotes,
  reaction pills, edits, notices, media cards, 2-up galleries, voice notes with
  waveform + progress + `0:05 / 0:12`, typing indicator, and a working mock
  auto-reply.
- **Composer**: Enter sends, Shift+Enter inserts a newline, auto-grow/wrapping
  works to 3+ lines, send button enables on content, network badge shows the
  sending account, attach/emoji affordances present (screens 10, 27).
- **Quick switcher** opens instantly, searches all chats/members, supports
  Up/Down-less flow but Enter opens the top result, Esc closes and returns focus,
  and the no-results state is clear (`26-quick-switcher-no-results.png`).
- **Accounts + wizard** are a credible Beeper reproduction in both themes:
  grouped bridge logins, full state chips, Reconnect CTA, and clean 2FA/Apple-ID/
  cookies/complete screens. Esc closes the popout and wizard.
- **Robustness**: heavy 4-minute stress (repeated chat switching, filter spam,
  panel toggles, theme toggles, rail collapse, sends) did **not** leak or stall;
  RSS plateaued. The only crash is the Chat Info archive path (P0).

---

## Performance / resource data

### RSS over a 3–4 minute heavy-use session (`docs/qa/rss-3min.log`)

| Time | RSS (KB) | Peak (KB) |
|---|---|---|
| 15:49:13 (fresh, chat open) | 147,184 | 147,184 |
| 15:49:43 | 150,212 | 150,212 |
| 15:50:13 | 153,316 | 153,316 |
| 15:50:43 | 156,228 | 156,228 |
| 15:51:13 → 15:53:13 (idle between bursts) | **156,228** | 156,228 |

+9 MB from fresh to plateau, then flat for 2.5 min → **no runaway leak**. This is
above the STATUS figure (140–146 MB) and above the PLAN 150 MB stretch target
(≈152.6 MiB), but far under the 250 MB hard target. A prior stress session that
kept Chat Info open while switching chats reached 195,964 KB (≈191 MiB) before
the P0 abort; panel media/avatars are the growth driver (`docs/qa/rss-crash-session.log`).

### Inbox scroll (`docs/qa/bench-scroll.log`)

```
BENCH start chats=866 rss_kb=116076
BENCH scroll complete: steps=182 elapsed_ms=3797 rss_start_kb=116076 rss_kb=151004 peak_kb=151004
```

- 866 visible chats, 182 half-page steps, 3.80 s ⇒ **~48 fps** average (debug
  build), slightly below the 60 fps target.
- RSS +34.1 MiB retained after one full-list scroll; no visual jank beyond
  expected cell creation.

### Startup log

Every launch (and every info-panel/collapse resize) emits 0-width/299px
allocation warnings; ~440 CRITICAL + 440 WARNING lines over a 15-minute session,
all of the `Allocation width too small … needs at least 300x816` family. One
`Gdk-WARNING: gdk_frame_timings_presented() called on discarded frame` was seen
after opening Chat Info.

---

## Not exercised / limitations

- **Pointer clicks and drags** (Hyprland 0.57 dispatch has no click; cursor
  motion works). Therefore middle-click archive, hover-button activation,
  right-click menus, row drag-reorder, viewer drag-pan/zoom buttons, filmstrip
  clicks, waveform scrubbing and pointer-driven wizard steps are untested.
  Keyboard equivalents were used where they exist.
- **Live backend/login/onboarding** intentionally not used (mock only; another
  agent is actively fixing login). Back-pagination, E2EE/UTD, real avatars/media
  and live sync are unverified.
- **QR wizard screen**: preview hook opens the 2FA step instead (P3-6), so no
  screenshot of the actual QR/pairing visual in this run.
- **Link previews**: mock generates them stochastically (~5.5 % of messages);
  none were near the bottom of the sampled chats, so the rich link card was not
  visually verified in this session (code path exists in `chat.rs:800`).
- **Audio output** of voice notes: progress and pause/play glyphs advanced
  (0:05/0:12) but sound itself was not asserted.
- **Ctrl+Tab / Ctrl+Shift+E / Ctrl+F / Ctrl+J** do nothing (see P2-5), so chat
  cycling and bulk archive were not testable.
- Screens 01/02 were captured while the window was tiled at 701 px before the
  QA resize; they document the first-impression tiled state, not a defect.
