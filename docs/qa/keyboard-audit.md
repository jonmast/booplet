# Keyboard audit (booplet-x0u)

What every surface offers without a pointer, what was missing, and what is still
open. The pass was driven by the epic's acceptance: *a scripted keyboard-only run
can triage the inbox, open chats, find, reply, react and open media without any
pointer events.* That run is
[`crates/ui-rune/tests/keyboard.rs`](../../crates/ui-rune/tests/keyboard.rs)
(`keyboard_only_acceptance_run`); it presses keys on Rune's real runtime and
never calls a click or press.

Chords are Rune `Keybind` literals in
[`shortcuts::ROWS`](../../crates/ui-rune/src/shortcuts/table.rs): `mod` is ⌘ on macOS
and Ctrl elsewhere. The sheet reads the same table, so a new row is documented
the moment it is bound. `ROWS` holds the defaults; Settings → **Shortcuts**
(booplet-x0u.6) remaps a row into the `Keymap` overlay that dispatch, the sheet
and the search row's keycap all read.

## Method

1. Walk each surface with Tab/Shift+Tab and record the focused element from the
   frame's own element list (`Runtime::elements`): the name, the role and
   whether the focus ring shows.
2. Press the table's chords with the pointer type absent and assert the state or
   the shell request in `tests/keys_shortcuts.rs`.
3. For hover-only affordances (a message's action bar, an inbox row's action
   pill), ask what a keyboard reader does instead, then give that path its own
   test.

## Focus and tab order

| Surface | Before | Now |
|---|---|---|
| Focus ring | AppKit's default (3 pt, system accent) on a control that said `focusable`; most controls did not | `view(view)` sets `Cx::focus_ring(2.0, 2.0, accent)` from the palette every frame; every control that can take focus draws it on keyboard focus, text fields keep their caret, rows their fill |
| Tab order | Only fields, lists and the few explicit `focusable` controls; Tab did not visit buttons on Linux | `Cx::web_focus` + `App::tab_visits_controls(true)`: pressable controls with a real role (button, checkbox, switch, tab, link…) are Tab stops in document order. Hover-only controls rest at zero group opacity, which Rune treats as unreachable |
| Inbox rows | Each row a Tab stop (1,000 chats) | One stop for the list (`tab_index(-1)` on rows); ↑/↓ walk the rows, Enter opens |
| Icon-only buttons | No role, so no Tab stop and no name | `Tip::button()` gives role `button` (the label/tooltip stays the one `Tip` source): header search/new chat/settings, the search row, filter and network chips, the composer's send/emoji/attach/cancel/remove, attach rows, emoji cells/tabs/tones, message action bars, menu items, lightbox controls |
| Whole surfaces | Settings, accounts, wizard, switcher, help, lightbox, source sheet were `.modal` but their buttons were not reachable | The role sites above resolve through `web_focus`; modals already trap and restore focus (Rune's modal machine), and `settings_and_the_switcher_trap_and_restore_focus` asserts Tab stays inside and Escape returns to the composer |

## Inbox

| Path | Key |
|---|---|
| Move the cursor / jump to ends | ↑ / ↓, Home / End |
| Open the cursored chat | Enter |
| Chat actions from the keyboard | **Menu** or **Shift+F10** on a focused row or the list; arrows rove the menu, Enter presses, Escape closes one layer and focus returns to the row (the cursor row if the action removed it) |
| Jump to unread | **Ctrl+U** (`mod+u`) — the newest unread in the view |
| Mark the open chat unread | **Ctrl+Shift+U** |
| Archive every read chat (the broom) | **Ctrl+Shift+E** — pinned chats stay; one toast; through the one inbox gate |
| Archive the open chat / toggle the Archive | **Ctrl+E** / **Ctrl+;** (unchanged) |
| Focus the list from anywhere | **Ctrl+0** (unchanged; now also seeds the cursor on the open chat) |
| Favourites | Tab stops in layout order; ←/→ walk the strip, Enter opens (unchanged) |

The row menu is [`view/row_menu.rs`](../../crates/ui-rune/src/view/row_menu.rs):
Open, Archive/Move to Inbox, Pin/Unpin, Mute/Unmute, Mark unread. It is the
keyboard path for the hover action pill. A right-click opens the same menu
through the row's `on_secondary_press`, so pointer and keyboard cannot drift.

## Timeline and messages

| Path | Key |
|---|---|
| Page / top / bottom | PageUp, PageDown, Home, End (unchanged) |
| Select a message | **Ctrl+Shift+↑ / ↓** — the pinned action bar is the selection and the scroll follows it; the composer keeps focus so typing continues |
| Message menu | **Ctrl+Shift+M**, or **Menu** / **Shift+F10** on the selected bubble; it opens focused on its first item (the first quick reaction), arrows rove, Return presses |
| Reply | **Ctrl+Shift+R** — the selected message, else the newest; focuses the composer, Enter sends the quote |
| React | Open the menu (Ctrl+Shift+M) and Return on a quick reaction; **React…** opens the focused picker |
| Forward | **Ctrl+Shift+M**, arrow to **Forward**, Return; the picker's own arrows and Return choose the chat (booplet-njt) |
| Forward to several chats | In the picker, **Space** on a focused row checks it (the row's check box is the pointer twin); **Ctrl+Enter** or the **Send to N** button sends every checked chat (booplet-njt.1) |
| Copy the text | **Ctrl+Shift+C** |
| Open media / save a file | **Ctrl+Shift+O** — a picture/video/sticker opens the lightbox; a voice note plays/pauses; a file attachment saves through the same handler as its card (booplet-x0u.2) |
| Seek a voice note | Tab to its waveform (a slider): ←/→ step one bar, Page Up/Page Down ten, Home/End the ends; a seek starts the note there (booplet-x0u.3) |
| Save a file or voice note's original | **Ctrl+Shift+S** — the selected message's attachment, through the same handler as the card (booplet-x0u.3) |
| Cancel a save in flight | Press **Ctrl+Shift+S** (or the card, or the menu's **Cancel save**) again while the original streams: the card shows "Saving… 42%", the toast follows it, and the partial file is removed (booplet-nhu) |
| Save a file attachment from the menu | **Ctrl+Shift+M**, arrow to **Save file**, Return (the item appears only on a file message) |
| Save a voice note from the menu | **Ctrl+Shift+M**, arrow to **Save voice message**, Return (the item appears only on a voice note) |
| Open the first link | **Ctrl+Shift+H** |
| Leave a live search window / page newer | **Escape** returns to the live tail with the composer writable; **Ctrl+Shift+N** (or the banner's **Newer** button) pages toward the newest messages without leaving the window; the affordance retires at the room's newest event (booplet-38b). The floating pill says **Newest here** and, pressed at the window's bottom, pages forward too (booplet-us9) |
| Jump to a reply's original | Tab to the reply quote (a button) and press |
| Message menu items | Tab/focus group; a disabled item's name carries the reason (`Tip::tip_blocked`) |

Message bubbles, pictures, reaction pills and file/voice controls are **not**
individual Tab stops: a timeline with 200 messages would otherwise have 600.
Their keyboard path is the selected message plus its bar/menu/chords. The one
exception is a voice note's waveform: it is a slider (`El::on_step` /
`on_step_limit`), so Tab reaches it and the arrows seek the note.

## Composer, pickers and layers

| Path | Key |
|---|---|
| Send / newline / undo / select all / copy | Enter, Shift+Enter, Ctrl+Z, Ctrl+A, Ctrl+C (the field's own; unchanged) |
| Emoji picker | Tab to the emoji button, Space; typing filters, arrows move, Enter inserts, Tab also inserts, Escape closes |
| `:shortcode:` / `@` pickers | arrows, Enter/Tab, Escape (unchanged) |
| Attachments | Tab to the attach button, Space opens the menu; its first kind takes focus, arrows rove, Return stages it, Escape closes the menu and returns to the composer (booplet-x0u.4) |
| Send button | A Tab stop and a button (`composer-send`) |
| Escape | One layer per press, topmost first (`shortcuts::layers`); the message menu and the reaction picker are two layers, so one press each |
| Dialogs / settings / wizard / switcher / lightbox | Rune modals trap focus and restore it to the opener on close; Escape dismisses one layer (`El::modal` and the layer stack) |

## Names and tooltips

`Tip::tip` sets the accessible name **and** the tooltip from one string;
`tip_with` and `tip_blocked` keep a longer help text or the disabled reason.
`every_tab_stop_has_a_name` walks the shell and the settings surface and fails on
a focusable button/checkbox/switch/textbox with neither a label nor visible text.
Rune itself also warns (debug builds) about an unnamed focusable control.

## Remaining gaps (child issues)

| Issue | Gap |
|---|---|
| booplet-x0u.5 | **macOS** has not had a real-session pass (⌘ spellings, ring contrast, VoiceOver) |

Forward is no longer a gap: booplet-njt landed the menu item and the picker, and
`forward_is_reachable_from_the_message_menu` walks to it with the arrows and
opens it with Return. A live `/context` search window is no longer a gap either:
booplet-38b made it a layer (Escape returns to the live tail, one layer per
press) and gave it a forward page (Ctrl+Shift+N / the banner's Newer button).
Reaction-pill and reply-quote direct Tab stops were deliberately left to the
selected-message menu and Tab-visible inline buttons, not made groups.

## Remapping (booplet-x0u.6)

Settings → **Shortcuts** lists every row of the table, grouped, with its current
chord(s). Reach it with Ctrl+, then Tab to the **Shortcuts** nav item and Space.
Each row is a Tab stop with a name; **Change** (Space/Return) puts the row into
"Press a new chord…" mode and the next chord becomes the binding. A chord needs
Ctrl/⌘ or Alt (F-keys are fine); a chord another action that can be active at
the same time already owns is refused and the message names that action. The
field's own chords are listed as fixed. **Reset** restores one row; **Reset
all** appears while anything is remapped. Escape closes Settings (Rune's modal
dismissal) and the row's **Cancel** leaves capture without closing the page.

| Path | Key |
|---|---|
| Open the page | Ctrl+, then Tab to **Shortcuts**, Space |
| Capture a chord | Tab to the row's **Change**, Space, then the chord |
| Refuse a taken chord | the row keeps capturing and the line names the action that owns it |
| Reset one / all | Tab to **Reset**, Space / the **Reset all** button |
| Leave capture | Tab to **Cancel**, Space (or Escape, which closes Settings) |

## Tests

| File | What it proves |
|---|---|
| `tests/keyboard.rs` | Tab/Shift+Tab order and the focus ring; Space/Return on a focused button; the chat menu (Menu, arrows, Return, Escape, focus return); the attachments menu (first item focused, arrows, Return stages a file, Escape returns to the composer); Ctrl+U / Ctrl+Shift+E / Ctrl+Shift+U; message selection, menu reaction, forward, reply+send, copy, open media, save a selected file or voice note, Escape layering; a name on every Tab stop; settings/switcher focus trap and restore; the pointer-free acceptance run |
| `tests/timeline_menu.rs` | The message menu's items per message kind, including **Save file** on a file and **Save voice message** on a voice note (arrows reach them, Return runs the shared save handler), and the pointer/keyboard menu paths agreeing |
| `tests/forward.rs` | The picker filters, a single forward lands one copy, a gated target refuses with its reason, and the checked set sends one copy per target (Space, the check box, **Send to N**, Ctrl+Enter); a hidden checked target still sends; a partial failure names the failed targets (booplet-njt.1) |
| `tests/media.rs` | The voice waveform's slider semantics: arrows step one bar, Home/End clamp to 0 and the duration, and a seek starts the note at that point (booplet-x0u.3) |
| `crates/ui-model/tests/media_save.rs` | A 12 MiB encrypted original streams through the mock homeserver, decrypts (SHA-256 verified) and leaves only the finished part file; a 500 and a corrupted ciphertext both leave nothing behind (booplet-nhu) |
| `tests/keys_shortcuts.rs` | Every chord parses and dispatches on Linux **and** macOS; every action applies; every chord presses through the runtime; no chord is bound twice where both rows can apply; the field's own chords stay in the field |
| `tests/search.rs` | A live `/context` window is read-only with a banner; Escape closes the find bar, then a menu, then the window, one per press; Back to latest restores a writable composer; Ctrl+Shift+N pages toward the tail and retires the affordance at the room's newest event; the floating pill says **Newest here** and pages forward when pressed at the window's bottom (booplet-us9) |
| `tests/layout.rs` | The compact chat keeps the message-menu chord (the page is not a modal) |
| `tests/settings.rs` | A remap round-trips through the store with its typed row id; a taken chord is refused and names the action; one row and every row reset; an unknown stored id and an old store keep the defaults; the Shortcuts page remaps, refuses and resets from the surface (booplet-x0u.6) |
| `tests/keyboard.rs` | The Shortcuts page is reached (Tab + Space), Change is pressed, a chord is captured, and the new chord fires while the old one does not — no pointer (booplet-x0u.6) |
| `src/shortcuts.rs` | Every row has one distinct id; a captured chord reads back; only one modifier chord is bindable; a conflict names the row; a remap changes dispatch and the sheet; remaps onto defaults and stored junk are handled |

## Manual check (user)

1. With the pointer untouched, Tab from the composer through the emoji and send
   buttons, chat info, the header's three buttons, the chips and favourites; the
   ring is visible on every stop and follows the layout.
2. Ctrl+0, then ↑/↓ and Enter: the list walks and opens without a pointer.
   Menu (or Shift+F10) on a row opens its menu; Return archives it; focus stays
   in the list.
3. Ctrl+U opens the newest unread; Ctrl+Shift+U marks the open chat unread;
   Ctrl+Shift+E archives the read chats (the toast counts them).
4. Ctrl+Shift+↑/↓ selects messages and the bar marks them; Ctrl+Shift+M opens
   the menu, Return reacts; Escape closes the menu; Ctrl+Shift+O opens the
   picture; Ctrl+Shift+R replies; Enter sends.
5. Ctrl+, opens Settings; Tab stays inside; Escape returns to the draft.
6. Ctrl+Shift+T flips light/dark.
7. Tab to the attach button and press Space: the menu's first kind takes focus;
   ↓ roves, Return stages the file, and reopening then Escape returns the
   keyboard to the composer.
8. Tab to a voice note's waveform: ←/→ seek one bar, Home/End the ends, and
   Ctrl+Shift+S (or the menu's **Save voice message**) downloads the original.
9. Save a large file attachment on the live account (a PDF or a clip of tens of
   MB): the card reads "Saving… N%" while the toast follows it, memory stays flat
   in `docs/qa/rune-live-rss.md`'s measurement, and the file appears in Downloads
   under a numbered name if one is already there. Press Ctrl+Shift+S again
   mid-download: it stops and no `.part` file is left.
