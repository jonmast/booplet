# Headless display QA — pointer, layout, stress (second tester)

Tester: independent QA agent #2 (virtual display niche). Date: 2026-11-14.
Scope: pointer/hover interaction, width/scale layout, scrolling, rich-media and
wizard click-through, plus RSS/stress sampling. **Mock data only** (`BEEPER_MOCK=1`,
private D-Bus, no Secret Service on the bus). Report-only: no source edits.

## Snapshot tested

| Item | Value |
|---|---|
| Binary | `/home/jon/beeper-lite/target/debug/beeper-lite`, copied to `/tmp/opencode/qa/bin/beeper-lite-snap1` |
| sha256 (first 16) | `624cc227ab0dc310` |
| Built | 2026-11-14 16:36 local (during the compact-mode work) |
| git HEAD at snapshot | `75b2e59` + uncommitted `compact.rs`/`mod.rs`/`quick.rs`/`style.css` changes |
| Mock set | `BEEPER_MOCK=1`, 1000 chats, light theme unless noted |

Other agents were rebuilding `target/debug/beeper-lite` while this ran, so the
snapshot is pinned; some findings may already be addressed by newer builds.
`scripts/qa` and other agents' compositors were deliberately left untouched.

## Harness

- Headless **sway 1.12** (`WLR_BACKENDS=headless`, `WLR_LIBINPUT_NO_DEVICES=1`,
  one HEADLESS output), own `XDG_RUNTIME_DIR`, socket, and private dbus-daemon.
- Pointer: a tiny persistent `zwlr_virtual_pointer_v1` client (`pointerd`), then
  `swaymsg seat - cursor set/press/release` for motion/click and `wlrctl pointer
  scroll` for wheel. Keyboard: `wtype` (virtual keyboard).
- Output 2600x1500 @ scale 1, app floating at a known size (resized per test) so
  secondary windows keep their natural size. Screenshots: `grim`.
- App started per test with `BEEPER_PREVIEW=…` where useful
  (`info`, `accounts`, `wizard-*`, `viewer`, `voice`).

### Harness caveats (do not mistake for product bugs)

- **First keystroke after focusing a text widget is often dropped** (virtual
  keyboard keymap race). This explains the one-character loss in several tests.
- **Modifier delivery is flaky** (`Ctrl+A` select-all intermittently had no
  effect); `Ctrl+Shift+D` and `Ctrl+,` did work, so this is the harness, not
  proof the app ignores those accelerators.
- **Tooltips never auto-hide** under the virtual pointer (no pointer-leave when
  the cursor is warped away). Screenshots sometimes contain a stale tooltip.
- No compositor decorations; client-drawn title bars are the only decoration.
- Window placement for secondary windows is compositor-driven; viewer/settings
  windows are centered on the output, not on their parent, which is normal
  Wayland behaviour.

---

## Summary

| Severity | Count | Notes |
|---|---|---|
| **P0** | **1** | Chat Info "Archive chat" aborts the app |
| **P1** | **5** | compact Chats panel, inbox max width, badge double-counting, pin/mute not propagating, stale compact↔desktop geometry |
| **P2** | **10** | HiDPI/logical-size clipping, duplicate unread pill, GTK critical spam, toast placement, wizard back, wizard placeholder/error UX, complete-screen back, viewer placement/zoom, accounts grouping, shortcut uncertainty |
| **P3** | **5** | cookies-step labelling/contrast, expiry contrast, voice label contrast, icon/label nitpicks, cosmetic |

Verified working (with pointer): row hover reveal + middle-click archive, rail
tooltips, per-network rail filtering (tooltips show account + unread), quick
switcher `Ctrl+K`, theme toggle `Ctrl+Shift+D`, Chat Info open/close + mute/pin
switches, image viewer open/Esc, voice-note play + waveform drag scrub,
Accounts → Reconnect → WhatsApp QR/pairing, iMessage form → 2FA → success,
mock account added (count 10 → 11), cookies step renders and the paste-header
parser fills fields (when the text survives the harness).

---

## P0

### P0-1 — Chat Info → "Archive chat" panics (RefCell double borrow) and aborts

**Repro**
1. `BEEPER_MOCK=1 BEEPER_PREVIEW=info ./target/debug/beeper-lite` (1340x860).
2. Click the **Archive chat** switch in the right-hand Chat Info panel.
3. App terminates; no window remains.

**Expected** chat archived, panel/inbox updated, no crash.
**Actual** panic, then a non-unwinding panic and `abort()`:

```
thread 'main' (770402) panicked at crates/app/src/state.rs:792:32:
RefCell already borrowed
...
13: <gtk4::auto::switch::Switch>::connect_state_set::state_set_trampoline::<
      <beeper_lite::ui::info::ChatInfoPanel>::wire_toggles::{closure#2}>
...
thread caused non-unwinding panic. aborting.
```

Reproduced 2/2 for Archive (once alone, once after Mute+Pin). Mute and Pin
survived in isolation (the earlier combined run died on the Archive step).

**Suspected location** `crates/app/src/ui/info.rs` `ChatInfoPanel::wire_toggles`
(archive switch handler) → `crates/app/src/state.rs:792`
`current_chat_snapshot()` (`self.current_chat.borrow()` while a `Ref`/`borrow_mut`
is already held by the refresh path it triggers). The source comment at
`current_chat_snapshot` says this exact class of abort was fixed for the archive
path, but the guard is still live somewhere in the archive toggle path.

**Screenshot/log** `docs/qa/headless/12-chat-info-panel.png`,
`/tmp/opencode/qa/a/preview-info.log` (not committed; excerpt above).

---

## P1

### P1-1 — Compact "Chats" (recent list) does not fill the window

**Repro** resize to 600x900 (compact mode), click the header hamburger/back.
**Expected** single-pane recent-chat list filled to the window.
**Actual** a ~345x640 panel at the top-left; the rest of the 600x900 window is
unpainted (desktop shows through), header gone. Clicks outside the panel do
nothing. Same panel is also seen after other compact transitions.

**Suspected** `crates/app/src/ui/compact.rs` `RecentPane` + `sync_content`
(`chat_stack` visible child `recent` does not expand / natural-size allocation).
Screenshot `06-compact-chats-panel-misplaced.png`.

### P1-2 — Inbox pane has no maximum width; split is proportional

Measured: **682 px at 1340**, **438 px at 900**, **1283 px at 2560** (50 % of the
window). UX spec §12.2 asks for default 360, min 260, **max 480**, user-draggable.
No splitter handle is exposed, so the width cannot be corrected by the user.
At 2560 the list becomes mostly empty space and rows stretch across half the
screen. Screenshots `02-layout-2560.png`, `01-baseline-1340-light.png`.

### P1-3 — Rail badge counts double-count the Inbox badge

Inbox = **289**; network rail icons simultaneously show **75 / 35 / 85 / 64 / 60
/ 40** (≈320). Beeper's rule (spec §2, P1 #13) is that a network badge only shows
unread chats *not already counted* in Inbox, so network badges should be absent
(or near zero) here. This was already listed as a known gap in STATUS, but it is
still a visible P1 fidelity miss. Tooltips confirm each rail icon reports its own
full unread count ("iMessage · Apple ID / 75 unread").

### P1-4 — Pin/mute do not propagate to the inbox row/sort

Two observations:
- Hover-pin on **Hugo Novak**: toast "Pinned" appears, but the row keeps its old
  position and never shows the pin glyph (also no re-sort).
- Chat Info → **Pin to top** on Hugo Okafor: switch turns on and toast "Pinned",
  but the inbox does not move the chat to the top or show a pin marker.

Either the `ChatSummary::modify` notify does not invalidate the sort/filter
models, or the row bind is not rerun. Suspected `state.rs::toggle_pin` /
`inbox.rs` bind + sort model (GtkSortListModel does not re-evaluate on property
change alone; it needs a `items_changed`/resort). Effect: pinning appears to do
nothing until an unrelated rebind.

### P1-5 — Intermittent stale content geometry after compact↔desktop resize

After visiting compact mode (≤640) and resizing back to 1340x860, the app
sometimes keeps painting a **~690x620** layout in the top-left of the (correctly
1340x860) window; the remainder is transparent (wallpaper visible) and pointer
clicks outside the painted area are ignored. Seen 2 of ~4 transitions; a later
resize or an unrelated interaction sometimes restores it. A second resize
usually fixes it.

Suspected interaction between the Adw breakpoint/handlers and
`compact.rs` calling `window.set_default_size(...)` on a live window
(lines ~1130-1140), plus a lazy surface commit. Marked P1 because it makes the
app unusable until another resize; may be partly a headless resize race — needs
one confirmation on a real compositor.
Screenshot `24-stale-690x620-content.png`.

---

## P2

1. **No breakpoint between compact (640) and desktop.** At 893x573 logical
   (1340x860 @ scale 1.5) the three-pane layout squeezes the chat pane to
   ~260 px (< the 300 px min used by Chat Info), bubbles clip and the composer
   falls below the window. At 670x430 logical (scale 2) the chat pane is cut on
   the right and the composer is off-window. Suggest a mid breakpoint
   (~900) or collapsing the inbox to an icon rail.
   Screenshots `07-layout-893x573-scale1.5.png`, `08-layout-670x430-scale2.png`.
2. **Duplicate unread indicator in compact mode at 600 px:** header right shows
   `99+` *and* the thin strip shows `99+`. `compact.rs::update_unread` only shows
   the header pill when `bp_narrow` (<420), so the 600 px case is inconsistent.
   Screenshot `05-compact-header-badges.png`.
3. **Gtk-CRITICAL spam on every resize**: `Allocation width too small. Tried to
   allocate 281x816, but AdwBin needs at least 300x816` (Chat Info sidebar
   `info.rs` `set_width_request(300)`), sometimes `168` or `0` px, plus a
   `GtkBox needs 124`. 31 criticals in a startup+few-resize session. This is log
   noise that hides real problems and signals layout thrash.
4. **Toast placement**: `Archived Felix Kowalski`, `Pinned`, `Muted` render at
   the bottom-right of the *pane* (x≈590-745 in the inbox) and overlap rows /
   messages rather than being anchored bottom-centre of the window.
   `11-middle-click-archive.png`, `13-chat-info-mute-on.png`.
5. **Wizard back chevron is dead on `display_and_wait`/QR**: it shows a hover
   background but clicking does not return to the method chooser (stays on QR,
   expiry keeps counting).
6. **Wizard code-step placeholder looks like a value**: "123456" is rendered as
   placeholder text in the same dark colour; clicking Continue errors
   "field Verification code is required" until the user types. Error wording is
   raw (`provisioning protocol error: field Apple ID is required`) and the error
   is not cleared when the field is filled (only on the next Continue).
   `18-wizard-validation.png`.
7. **Complete screen still shows the back chevron** ("iMessage connected"), so
   the user can walk back into a finished flow. `20-wizard-complete.png`.
8. **Image viewer is a separate 1060x760 window centered on the output**, not
   over/inside the parent (no transient parent). On 1340x860 it fits, but a
   smaller screen will clip it. Wheel zoom and the + button did not produce a
   visible scale change in our runs (unconfirmed; coordinates were verified for
   the second attempt). `21-image-viewer.png`.
9. **Accounts screen**: no On-device vs Cloud grouping (spec §6.1); the
   delete/sign-out control is a tiny unlabelled glyph at the far right of each
   row (hard to discover, easy to mis-click). Otherwise states/chips/Reconnect
   look correct. `14-accounts.png`, `15-accounts-after-add.png`.
10. **Shortcut behaviour uncertain**: in one session `Ctrl+I` did not open Chat
    Info while `Ctrl+,` and `Ctrl+Shift+D` did; in another, `Ctrl+K` stopped
    working after the composer had focus. Likely harness modifier loss, but
    worth a 5-minute check on the real display because the shortcut controller is
    window-level capture.

---

## P3

1. Cookies step: two cookie inputs labelled with raw Slack cookie names `d` and
   `d-s`, a third "paste header" field directly beneath with no separation; the
   expiry hint is very low contrast. `19-wizard-cookies.png`.
2. Wizard hint/expiry text (`Point your phone's camera…`, `This login expires in
   mm:ss`) is very dim on the light background — low contrast.
3. Voice note elapsed/total (`0:03 / 0:12`) is light grey on the purple bubble —
   low contrast; after dragging the scrubber to the end the player still shows a
   pause glyph (state unconfirmed). `22-voice-notes.png`, `23-voice-scrub.png`.
4. "Pin" hover action uses a bookmark glyph, and the pin indicator is a tiny
   12 px bookmark; hard to distinguish from a favourite at a glance.
5. Cosmetics: QR "Cancel" landed next to a mock auto-advance to a 2FA step
   (timing/mock artefact, but the transition looked like Cancel did the wrong
   thing); the question-mark spinner and expiry can be mistaken for a disabled
   state.

---

## Performance / RSS

The requested 3-instance × 5-minute random-click stress was **not completed**
(this run was interrupted by a provider error and the shared harness took over).
What was measured on a single mock instance (1000 chats, chat open, debug build,
software rendering):

| Stage | RSS |
|---|---|
| baseline after 30 scroll/switch cycles start | 153,120 kB ≈ **149.5 MiB** |
| after 30 wheel-scroll + chat-switch cycles (~12 s) | 153,124 kB |
| `VmHWM` | 153,124 kB |

No growth over 30 cycles (+4 kB). This is above PLAN's 150 MB stretch target by a
hair but well under the 250 MB hard cap; STATUS reports 140-146 MB for the same
mock, so the delta is likely harness/GL overhead. No panic or crash occurred in
the scrolling run; the process stayed alive.

**Crash/error counts seen:** 1 app abort (P0-1); 31 Gtk-CRITICAL lines in a
single preview session (all the 300 px allocation class); 0 panics in scroll
runs. `Gdk-WARNING: Duplicate call to gdk_frame_timings_presented()` appeared
once on theme toggle (likely headless presentation-clock artefact).

## Not verified / follow-ups

- 3-instance parallel 5-minute stress, per-30 s RSS series, cross-instance leaks.
- Reaction pill click (the first QA agent reports `no-op`; our clicks kept
  landing after a layout shift, so not independently confirmed).
- Reply-quote jump/highlight, link-preview click target, message context menu,
  drag-resize of panes (no splitter exposed to drag).
- Viewer zoom via wheel/buttons (no visible change in our captures).
- Live backend: everything here is `MockBackend`.
- Whether P1-5 reproduces on Hyprland (suspect headless resize race).
