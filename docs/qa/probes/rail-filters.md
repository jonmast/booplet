# QA probe: rail + filters (`rail-filters`) — **PARTIAL**

Status: **PARTIAL** (stopped early by coordinator; sessions released, none left running).
Area: Spacebar rail (spaces + network icons), filter chips, keyboard shortcuts, tooltips,
unread badges vs real counts, empty states, `Ctrl+S` collapse.

Binaries tested (note — `scripts/qa/snapshot-bin.sh` was refreshed twice during the run):

| session | binary | notes |
|---|---|---|
| `rail-filters-1`, `rail-filters-2` | `beeper-lite-ac4db01-dirty` | pre-fix-batch-1 |
| `rail-filters-3` | `beeper-lite-f6243b6-dirty` | badge-count click test |
| `rail-filters-4` | `beeper-lite-46c3a57-dirty` (current at 18:49) | post fix-batch-1 badge check |

All runs: `1280x800@2x`, light theme, `BEEPER_MOCK=1`, `--chats 40` (1,2) / `12` (3) / `250` (4).
Screenshots: `docs/qa/probes/rail-filters/`.

## Severity counts

**P0 = 0 · P1 = 1 (known ID, new repros) · P2 = 4 · P3 = 3**

---

## Issues

### P1 — Empty states still never render (known **P1-3**, new repro paths)

Repros found in this probe (all end in a completely blank list pane, no copy, no illustration):

1. `Ctrl+5` (Telegram) with the **Unread** chip active → header "Telegram",0 rows, blank.
2. `Ctrl+6` (Discord) + **Unread** → blank; Discord + **All** shows 1 row, Discord + **Groups** → blank.
3. Rail-click a network whose space∩network is empty (e.g. Archive + iMessage) → blank.
4. **Inbox + Unread** after the last unread chat is read → blank (favourites tile still shown).

Expected (ux-spec §3.4 / P0): "You're all caught up" / per-space empty copy.
Actual: nothing. Same root as P1-3 (`crates/app/src/ui/inbox.rs:731-739`, stack never switches
to `"empty"`), but the trigger list is now much wider than "initially empty model".
New info for P1-3: it also fires for **filter combinations**, not just first load.
Screens: `09-discord-chips.png`, `08-ctrl-4-5-6.png`.

### P2 — Inbox unread badge did not match the Unread-filter row count (pre-fix binary)

Repro (`ac4db01`, `--chats 40`): Inbox header pill **17**, rail badge **17**, but the **Unread**
chip listed **27** chats (25 clicks left4 rows, +8 clicks emptied the list; 6 of the33 clicks were
no-ops because the same chat was already open, so 27 distinct chats were marked read from that
filter). Archive had0 unread rows and Low priority's badge stayed `2` throughout, so the extra ~10
chats were not borrowed from another space.
Expected: `Counts::inbox` (`state.rs:660-686`) and `FilterKind::Unread => c.unread > 0`
(`state.rs:83`) use identical predicates, so badge == filtered row count.
**Not re-verified on `46c3a57` (fix batch 1 landed mid-probe) — retest required.**
Screens: `06-unread-filter.png`, `13-unread-count.png`.

### P2 — Rail network badges double-counted against the Inbox badge (pre-fix)

Repro (`ac4db01`): Inbox badge **17**, network badges iMessage5 + SMS2 + WhatsApp7 + Signal3 = **17**.
ux-spec §2: a network icon shows a badge *only* for unread chats **not already counted** in the
Inbox badge (no double counting). Actual: every unread chat was counted twice.
**Fixed in `46c3a57`:** see "verified working" — badges now partition the space count.
Location (pre-fix): `crates/app/src/ui/spacebar.rs:219-233` (`counts.network[idx]` fed straight to
the badge while `counts.inbox` is the space badge).

### P2 — Filter chip row is only rendered in the Inbox space

Repro: activate any chip (e.g. **DMs**), then click **Archive** or **Low priority** in the rail.
Expected (ux-spec §3.2): the attribute filter row (Unread/Drafts/Unanswered/Groups/DMs) stays under
the header so the user can see/change the active filter.
Actual: the whole chip row disappears (title + banner + rows only); verified by raw-pixel scan —
no chip text and no lavender pill between the title (y129-159) and the banner (y224), in both
`04-archive.png` and `05-lowpriority.png`. The active filter is invisible and uneditable there.
(On this build the filter also does not appear to be applied — Archive still listed its group chat
"Thanksgiving Plans" while DMs was the last active chip — so state resets on space switch, which
makes the hidden row benign but the missing affordance a spec deviation.)
Screens: `10-clear-arch.png`, `arch-lp` region check in notes.

### P2 — `Ctrl+S` (rail collapse/expand) emits a burst of Gtk-CRITICAL allocation errors

Repro: `Ctrl+S`, wait, `Ctrl+S` again; `session.sh log rail-filters-1 | grep CRITICAL`.
Actual: ~60 `Allocation width too small. Tried to allocate 141–174x756, but AdwBin/GtkBox needs at
least 300` + matching `Gtk-WARNING Trying to measure …`, plus19× `GtkScrolledWindow … needs at
least 276/217`, timestamped exactly on the collapse animation (17:24:40) and again on later
interactions. Known family = **P2-2** (sidebar min width), but the *trigger* is new: the rail
slide makes the left pane transiently narrower than its min. No crash/panic in any session.
Location: `crates/app/src/ui/mod.rs` `rail_revealer` (SlideRight,160 ms) vs `inbox.rs:437` min width.

### P2 — Missing filter chips: Drafts, Unanswered

Spec §3.2 lists **Unread, Drafts (when drafts exist), Unanswered, Groups, DMs**. The bar renders
only `All · Unread · DMs · Groups` even when draft rows are present
("Draft: I think we're overthinking it", "Draft: will be there in5"). New information (P2-5 lists
missing *shortcuts*, not missing filter tabs).
Location: `crates/app/src/ui/inbox.rs` (chip row construction).

### P3 — Tooltip gaps on the rail

Hovered1 s each (`move` + `sleep 1.2` + `shot`):

| control | tooltip |
|---|---|
| hamburger | `Toggle spacebar · Ctrl+S` ✅ |
| Inbox | `Inbox · Ctrl+;` ✅ |
| Archive | `Archive · Ctrl+;` ✅ |
| Low priority | `Low priority` (no shortcut hint, unlike Inbox/Archive) ⚠️ |
| iMessage / Signal / Discord | `<net> / <net> · <account> / N unread \| all caught up` ✅ |
| **Telegram** | **none** (re-tested twice, 1.6 s, cursor confirmed on icon) ❌ |
| **+ (New chat)** | **none** ❌ |
| **account avatar (J)** | **none** ❌ |
| settings | `Accounts & settings · Ctrl+,` ✅ |

Screens: `tt-flag-plus-settings.png`, `14-net-tooltips.png`.

### P3 — Unread filter does not appear to apply to the favourites grid

Spec §3.2 explicitly: "Unread filter also applies to the pinned/favourites grid".
Observed (`ac4db01`): with **Unread** active and *zero* unread chats left (pill gone, rail badge
gone), the "Hugo" favourite tile was still rendered. Needs a clean retest on the fixed binary.
Screen: end state of `13-unread-count.png`.

### P3 — Wheel scrolling of the list could not be exercised

`session.sh scroll` (sway `seat cursor press button4/5`) moved the inbox list by ~8-40 physical px
for10-800 notches and never scrolled the timeline; repeated attempts at five different pointer
positions produced no movement. Either the harness does not deliver wlroots pointer-axis events or
scrolling is broken — **could not distinguish, not filed as an app bug**. Consequence: total unread
rows could only be counted by clicking rows (mark-as-read) instead of scrolling.

---

## Verified working (current binary `46c3a57-dirty` unless noted)

- **Rail badges now sum to the active space's count** (coordinator's ask) — **Inbox space, `--chats 250`:**
  space badge **79** = iMessage **26** + SMS **7** + WhatsApp **24** + Signal **8** + Telegram **12** + Discord **2** = **79** ✅
  (each digit read from a tight per-badge crop: `badges/*.png`, `17-badges-inbox.png`).
- **No `99+` cap** on the space badge: `79` printed in full (count never exceeded99 in any run, so the
  >99 case itself is untested).
- **Archive space**: space badge **6**; network badges present in the rail (reads partially
  inconclusive — one crop returned `6` for both net1 and net5 — **Low priority and Archive sums not
  fully verified, PARTIAL**).
- Spaces switch cleanly (Inbox → Archive → Low priority), favourites row only in Inbox, per-space
  counts correct (Low priority badge **2** == exactly2 unread rows, counted).
- Network filter: rail click applies (`iMessage` + `×` clear + count pill), second click clears and
  returns to the previous space; `×` in the header clears too; chips survive network changes.
- **`Ctrl+1…Ctrl+6`** select networks in rail order (iMessage, SMS, WhatsApp, Signal, Telegram,
  Discord) — not spaces; header shows `<icon> <name> ⌄ × <count>`; Unread chip stays active.
- Chips × network filter combine correctly (Discord: All=1 row, DMs=1 row, Groups=0 rows);
  chip state persists across network-filter changes.
- **`Ctrl+S`** collapses the rail to width0 (inbox pane re-flows to x0) and re-expands; the
  hamburger stays available. Screen: `12-ctrl-s.png`.
- Header count pill and rail badge both drop to nothing at0 unread (no `0` shown).
- Log: no panics/aborts in any session (only the P2-2-family warnings above).

## Could not test

- Total unread row count vs badge for a full inbox (scrolling unavailable → used mark-read
  click counting instead; see P2 #1).
- Badge partition sums for **Archive** and **Low priority** spaces (reads ambiguous) and the
  `>99` badge case.
- Drag-reorder of network icons (ux-spec §2), disconnected-account pop-up (banner/`Reconnect`
  present, pop-up not opened).
- `Ctrl+;` toggle, `Drafts`/`Unanswered` chips (not implemented).

## Harness caveat (for other probes)

Several `read` calls returned *wrong image regions* or ghosted/duplicated content mid-session
(byte-identical files rendered differently). Every layout claim above was cross-checked with raw
`ffmpeg -pix_fmt rgb24` pixel scans; the "duplicated inbox header" seen in early screenshots was
**proved to be a rendering artifact** (`01-initial.png` and `02-doubleheader.png` crops are
md5-identical, pixels show a single header) and is **not** an app bug.
