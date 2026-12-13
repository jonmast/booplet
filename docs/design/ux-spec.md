# Booplet — Beeper Desktop UX Reference

This is the Beeper Desktop v4 UX that Booplet reproduces, plus a prioritized "feels like Beeper"
list (§13). Behaviour seen only in mobile or v3 and not confirmed in v4 is marked `(mobile)` or
`(v3)`. Section numbers are stable because code cites them (§2, §3.4, §3.5, §10, §13 items).

> **Booplet diverges in four places.** There is no spacebar rail: filter chips and network chips
> with counts sit in the inbox header. Settings is an in-window layer, not a popout window. Chat
> info is a dock or a sheet depending on width. There is one compact breakpoint (`WIDE_AT` = 700).
> How Booplet implements all of this is in [docs/architecture.md](../architecture.md) ("Responsive
> shell"); product constraints are in [PLAN.md](../../PLAN.md).

The canonical desktop layout is the three-pane layout below. Do not reproduce Beeper's bottom-tab
desktop experiment.

---

## 1. Overall layout

```
┌─────┬──────────────┬──────────────────────────────┬──────────────┐
│     │  Inbox pane  │                              │              │
│ S   │  (list)      │       Chat pane              │  Chat Info   │
│ p   │              │  header / timeline / composer│  (right,     │
│ a   │              │                              │   overlay)   │
│ c   │              │                              │              │
│ e   │              │                              │              │
│ b   │              │                              │              │
│ a   │              │                              │              │
│ r   │              │                              │              │
└─────┴──────────────┴──────────────────────────────┴──────────────┘
```

Four vertical zones, left → right:

1. **Spacebar**: a narrow rail of icons. Beeper "spaces" (Inbox, Archive, Requests, Low Priority,
   Reminders, Send Later), then one icon per connected network account. Collapsible (`Ctrl+S`).
   Booplet has no rail (see §2).
2. **Inbox pane**: title and inbox menu, search and new-chat controls, filter tabs, favourites
   avatar grid, then the virtualized chat list.
3. **Chat pane**: header (avatar, name, network badge, `i` info button, feedback button), timeline,
   typing indicator, composer.
4. **Chat Info**: right panel opened from the header (`i`, the chat title, or *Toggle Chat Info*).
   Its content scrolls.

Layout rules:

- Settings must not make you lose your place in a chat (Beeper: popout window; Booplet: in-window
  layer).
- The inbox column is resizable and can be made narrow. A setting decreases sidebar density.
- When the chat list is hidden, hovering the left edge reveals it.
- Narrow windows: chat info overlays rather than squeezing content. Treat three panes as canonical
  and collapse gracefully rather than inventing a phone layout.

---

## 2. Spacebar (left rail)

Booplet has no rail. Inbox and Archive are filter chips, the per-network buttons are network chips
below them, and search, new chat and settings are icon buttons in the inbox header. The badge rules
below still apply to the chips.

- Spaces with unread badges: **Inbox, Archive, Requests, Low Priority, Reminders, Send Later**.
  Reminders and Send Later are Beeper Plus; ship the first four and stub the rest.
- One icon per connected network account (WhatsApp, Signal, Telegram, …). Clicking filters the
  inbox to that network; clicking again returns to the unified inbox.
- **Badge rules**:
  - Counts are unread *chats*, not messages.
  - Each space shows its own unread-chat count.
  - A network badge never double counts. When the inbox's unread chats come from WhatsApp, the
    WhatsApp icon shows no extra badge. (Booplet shows a network count as a breakdown of the space
    count, so the numbers never add up to more than the inbox total.)
- **Disconnected account**: red ✕ on the network icon, plus a pop-up with details and a
  *Reconnect* action (mobile uses a red banner).
- Network icons are drag-reorderable and the order persists.
- Brand icons are full colour but read as loud; render them slightly muted (≈ 0.75–0.9
  saturation).

---

## 3. Inbox pane

### 3.1 Header

- Top-left: **"Inbox" title with a dropdown chevron**: view switches, actions (e.g. *Merge
  Chats*), and settings entry points.
- Top-right: **Start a New Chat** (opens a contact/chat picker).
- Settings: account avatar at the bottom-left → **Settings > Accounts** (gear/cog in v3; Booplet
  uses a gear in the inbox header). The **+** at the bottom-left opens **Add an Account**.

### 3.2 Filter tab bar

A row of pill filters under the header:

- **Sections**: Inbox · Archive · Requests · Low Priority (+ Reminders, Send Later for Plus).
  `Ctrl+;` toggles Inbox ⇄ Archive.
- **Attribute filters**: **Unread**, **Drafts** (shown only when drafts exist), **Unanswered**,
  **Groups**, **DMs**.
- The Unread filter also applies to the favourites grid.
- Per-network filtering: the network icon/chip, or the network dropdown in search.

### 3.3 Pinned / Favourites grid

A **grid of circular avatars** above the list.

- Cells ~60 px wide (`minmax(60px, 1fr)`, 2–7 columns by pane width). Avatar 30 px (compact) to
  ~40–44 px (default).
- Unread favourites get a badge/ring; tiles also show muted and pinned state.
- Drag to reorder.
- Settings > Inbox: **"Use regular style for pinned chats"** puts pins inline in the list instead
  of the grid; **"Showing Favorite Chats First"** orders favourites by priority, not recency.
- **Pin vs Favourite**:
  - *Favourite*: avatar bubble at the top of the inbox; syncs across all Beeper apps.
  - *Pin*: protects from Auto-Archive; pinned chats sort chronologically among themselves.
  - In Booplet, favourites and pins are one state (the `m.favourite` tag), shown in the avatar
    grid; see architecture.md ("Responsive shell").

### 3.4 Inbox list item anatomy

```
┌────────────────────────────────────────────────────────────┐
│ ⬤ avatar (40px)  Name (bold if unread)        14:32  (3)  │
│    ⌗ net badge      preview / draft … [✔✔]                 │
└────────────────────────────────────────────────────────────┘
```

- **Avatar**: 40 px circle. Groups: 2×2 grid of member avatars or a composite. Fallback: initials
  on a coloured circle.
- **Network badge**: 16 px brand icon at the avatar's bottom-right, on a ring in the row's
  background colour so it reads as a badge, not a sticker. It is the main "which app is this"
  signal. A non-badge platform icon is used elsewhere (e.g. inline in merged-chat timelines).
- **Name**: one line, ellipsized, bold when unread. `@` marks mentions in the preview.
- **Preview**: last message ("You: …" for your own), plus:
  - draft → "Draft:" prefix (drafts sync across devices);
  - your own last message → **read-status checks**: `✔` = you read, `✔✔` = everyone read. Black
    on light theme, white on dark;
  - deleted/redacted messages are never the preview.
- **Timestamp**: right-aligned on the top line. Relative: "14:32", "Yesterday", "Mon", then a
  date. Follows the system 12h/24h setting.
- **Unread badge**: a count pill (`3`) or a small dot for one unread; mentions show `@`. Muted
  chats show no count, only a **grey dot** for mentions or replies to you.
- **Indicators**: pin, favourite heart, muted bell, draft, reminder clock, send-later clock; small
  icons next to the name or timestamp.
- **Hover actions** (Inbox view only, not Archive/Low Priority): **Archive** and **Pin/Unpin**.
  The "chat action button (on hover)" setting picks the primary one. Middle-click archives a row.
- **Selection**: highlighted background and accent bar. Unread rows have a distinct background.
- **Multi-select**: right-click → *Begin Selecting*, or `Ctrl`-click rows. The toolbar offers
  Archive, Mute, Mark All as Read/Unread, Pin, Copy, Move to Low Priority, Label, Remind Me,
  Report a Problem.
- **Context menu**: Archive/Unarchive, Pin/Unpin, Mute/Unmute, Mark Read/Unread, Low Priority,
  Copy, Label, Remind Me, Report a Problem, Begin Selecting.
- **Empty states**: empty Inbox → an encouraging "inbox zero" state with a shortcut to Archive;
  empty Archive → plain text.
- **Order**: pinned chats first (chronologically among themselves), then by the newest **real
  message** (`m.room.message` / `m.sticker`, bridged or decrypted, in or out). State events,
  membership changes, bridge notices, receipts, **reactions** and **edits** do not move a row (a
  reaction can still unarchive per §3.5). A chat with no message sorts last and shows no
  timestamp.

### 3.5 Inbox semantics (must match Beeper exactly)

A chat is in the **Inbox** when it:
- has unread messages, **or**
- is read but not moved to Archive/Low Priority, **or**
- has a **draft**.

- **Archive** is non-destructive. Any new activity (send, receive, reaction, mark-unread) returns
  the chat to the Inbox. Archiving clears the draft and does not archive in the native app.
  Auto-archive rules live in Settings > Inbox (e.g. "Archive chats older than …", "never").
- **Low Priority** moves the chat to the Low Priority space **and mutes** it: no notification
  except @mentions and replies to you. WhatsApp-muted chats and X/Twitter message requests become
  low priority on connect.
- **Requests**: Matrix invites and message requests.
- **Pins** survive Auto-Archive; **favourites** are always at the top.
- Settings > General → **"After archive"** and **"After mark as read/unread"**: *open next chat*
  or *do nothing*. Inbox-zero workflows depend on this.

---

## 4. Chat pane

### 4.1 Header

- Left: back affordance (narrow layouts), **avatar + network badge**, chat name (one line,
  ellipsized), and an **`i` info button**. Clicking the title also opens Chat Info.
- Contextual affordances: a **"Merge chats"** prompt for chats detected as the same person across
  networks, and a **Feedback** button.
- Right: search in chat (`Ctrl+F`) and other actions.

### 4.2 Timeline

- **Bubbles**: own messages right-aligned in an accent-tinted bubble; others left-aligned on a
  neutral surface. Groups: sender name in a per-sender colour on the first message of a run;
  optional lab for a distinct bubble colour per participant.
- **Grouping**: consecutive messages from one sender within a short window are grouped: no
  repeated name or avatar, tighter spacing, timestamp only on the last. Consecutive **replies**
  are joined by **vertical lines** instead of repeating the quote (a signature Beeper detail).
- **Dividers**: day dividers, and an **unread divider** above the first unread message (in merged
  chats, above the earliest unread across the merged rooms).
- **Read position**: own messages show a check status. In groups, hovering the check shows
  **"Seen by N"**.
- **Send status ticks**, network-specific style on by default (Settings > Preferences > Timeline >
  *Use network-specific read receipt style*):
  - Beeper default: `✓` sent, `✓✓` read; black on light theme, white on dark.
  - Per network: see the table in §11.
  - Other states: sending (spinner/placeholder), queued, failed (red + **Retry**).
- **Reactions**: pills attached to the bottom of the bubble (adjacent avatars for several
  reactors), your own highlighted; click a pill to toggle. Double-click a message for the quick
  reaction (emoji set in Settings > General), or `Ctrl+Shift+R` on a selected message. Reactions
  the network doesn't support are hidden; reaction and reply buttons are hidden in read-only chats.
- **Replies**: hover action or `Ctrl+Shift+↑/↓`. A quote block above the bubble shows the sender
  and an excerpt; clicking it scrolls to and **highlights** the original. Edited replies keep the
  link.
- **Edits**: a subtle "edited" label that does not rely on blur. Editing reuses the composer with
  an "editing" tab above it. `↑` in an empty composer edits your latest send, on networks that
  support edits (§11).
- **Deletes**: network delete (both sides, where supported) and **"Remove from Beeper"** (local
  hide; right-click → Delete…).
- **Link previews** (`com.beeper.linkpreviews`): a card under the message with title, site,
  description and image. YouTube is an embedded player; tweets get a special preview; previews
  survive edits.
- **Media**: inline image/video thumbnails. **Back-to-back media becomes a gallery** that opens
  the full-screen viewer. PDFs preview in-app. The viewer has download (with confirmation) and
  Reply.
- **Voice notes**: mic → recording UI with waveform and stop/trash; up to 10 minutes. Scrub the
  waveform; a floating **audio player keeps playing across chat switches**. Auto-transcription on
  arrival (right-click → re-transcribe in the correct language). "Autoplay next voice note"
  setting.
- **Stickers/GIFs**: sticker picker (iMessage/WhatsApp/Telegram/Signal/Beeper packs) and GIF
  picker. GIFs autoplay unless Settings → Appearance → Conversation View → *Autoplay GIFs* is off
  (then a play overlay). *Animate avatars and emoji* works the same way.
- **Typing indicator**: animated dots and name under the last message (or in the header), per
  chat. Global toggle in Settings > Appearance. Support varies by network (§11).
- **Mentions**: `@you` is highlighted. Hovering a mention opens a **hover card** with the profile.
- **Per-message profile**: clicking an avatar or name opens the sender's profile card (includes
  Discord server profiles and WhatsApp/Telegram profile info).
- **Incognito mode**: the chat shows **"Unread until you reply."** with a **Mark as read** button
  at the bottom. Contacts see only *Delivered* until you reply or mark read.
- **Message context menu**: Reply, React, Copy (rich text), Forward Message (multi-network
  picker, `Ctrl+Enter` sends), Bookmark, Edit/Delete (if supported), Mark as Unread (from this
  point), Report a Problem, Speak (macOS).
- **System/notice messages**: "X joined", grouped "message disappeared", disappearing-message
  timers, poll widgets (Facebook polls).

### 4.3 Composer

```
┌──────────────────────────────────────────────────────────┐
│ [reply/quote bar]  [attachment previews]                 │
│ ┌──────────────────────────────────────────────────────┐ │
│ │ Write a message…                     (network badge)│ │
│ └──────────────────────────────────────────────────────┘ │
│ (🎙) (😊) (🖼) (…)                        (↑ send)      │
└──────────────────────────────────────────────────────────┘
```

- Multiline, auto-growing. **Enter sends, Shift+Enter is a newline**; both remappable (*Send
  Message*, *Insert New Line*, *Send Message & Archive*).
- **Rich text renders as you type**. `:name:` emoji autocomplete. The last skin tone chosen
  becomes the default everywhere.
- Left: **voice message (🎙)**, **sticker/emoji/GIF picker**, **attach**, overflow menu. Right:
  send button (active when there is content) and the network badge/avatar of the sending account.
  In merged chats you pick the reply network via that avatar.
- **Attachment previews** above the input when attaching or drag-dropping; a warning when the
  chat doesn't support the media type.
- The **quick actions** row is customizable (Settings > Appearance > Composer).
- **Reply/edit mode**: a quote/preview bar above the input with an X to cancel; editing shows a
  compact "editing" tab.
- **Drafts**: per chat, synced across devices, shown in the inbox preview, cleared on archive.
- **Undo Send** and **Send Later** (Plus): stub behind a flag, but keep the clock affordance.
- Unsupported actions are **greyed out** per room from `com.beeper.room_features` (e.g. no
  reactions on SMS, no stickers where unsupported), not hidden inconsistently.

---

## 5. Chat Info (right panel)

Opened from the header. Sections, top → bottom:

1. **Header**: avatar, name, network/account line, **Edit** (→ *Chat Theme*, *Edit for Me* with
   custom name and photo), close.
2. **Actions**: Search in chat, Notification sound (per chat, incl. *Silent*), Mute, Pin,
   Archive/Leave, Merge Chats, Report a Problem.
3. **Contact info**: phone/email/username, truncated behind *Show more*.
4. **Members** (groups) and a **Notes** section (groups).
5. **Media**: grid of images/videos/files/links; "Show more" only when there is more.
6. **Bookmarks**: messages bookmarked via right-click, directly below Media (private, synced).
7. **Links**, and for Matrix rooms a **Leave Chat** button.

*Toggle Chat Info* has its own shortcut. Booplet shows the panel as a dock when wide and a sheet
when narrow.

---

## 6. Settings & Accounts

Beeper opens Settings in a popout window (own title, Esc closes); Booplet uses an in-window layer.
Left nav sections:

- **General**: profile/username, sign-in methods, Incognito Mode, after-archive/after-read
  behaviour, time suggestions, "Keep minimized on launch", tray/quick-close behaviour, WhatsApp
  Communities as separate spaces, sticker packs, Delete account.
- **Appearance**: colour palette (hex picker), themes, **Chat Appearance** (bubble colours, solid
  or image backgrounds; default and per chat), Chat List (double-click action, "Use regular style
  for pinned chats", sidebar width/density), Conversation View (Autoplay GIFs, Animate avatars and
  emoji), Composer (quick actions), Show message previews, font size, custom CSS
  (open/reload/reset), typing indicators, Discord/Slack formatting toggle.
- **Notifications**: see §8.
- **Accounts**: see §6.1.
- **Devices**: device list, **Logout** per device (this is how you sign out), remove device,
  Recovery Key (profile dropdown → Show Recovery Key).
- **Stickers**, **Keyboard Shortcuts** (editable: click the box, press keys, ✓ to save),
  **Labs**, **About/Help**, **Report a Problem**.

### 6.1 Accounts screen

- Two groups: **On-Device Accounts** and **Cloud Accounts**.
- Each row: network icon, account name/handle, **status** (`connected`, `connecting`,
  `backfilling`, `connection_required`, `reconnect_required`, `attention_required`,
  `disconnected`, `disabled`), status text, and controls:
  - notifications on/off, sound, show message preview;
  - **Reconnect / Reauthenticate** for broken accounts;
  - trash → delete the account and its data.
- **Add account**: `+` (bottom-left of the window, Settings → Accounts → `+`, or "Add an account"
  at the list bottom) → **Add an Account** listing networks under On-Device vs Cloud →
  **Connect** → per-network login:
  - **QR code** (WhatsApp, WeChat, some on-device): scan with the phone.
  - **6-digit email or phone code**.
  - **Cookies / browser login window** (e.g. Slack email login opens a web login; Beeper waits for
    the window to close).
  - Then a brief connecting spinner, then straight into the inbox.
- **Disconnected**: red ✕ on the network icon and a pop-up explaining the problem with
  *Reconnect*. With no reconnect option, offer *Report a Problem* and a trash icon to delete and
  re-add.

---

## 7. Onboarding / login flow

1. **Sign-in**: *Continue with Google* / *Continue with Apple* (macOS) / *Continue with Email*.
   Email: enter email → **6-digit code** → (new account) pick a username (lowercase letters,
   numbers, hyphens).
2. **Verify a returning account**: the same code, then **emoji verification** with another Beeper
   session **or** the **Recovery Key** (unlocks cross-signing and key backup; see PLAN.md).
3. The Recovery Key is shown later via Settings → profile dropdown → **Show Recovery Key**, with
   copy and "save to a password manager" guidance. Beeper does not store it.
4. **Connect your chat networks**: networks with **Connect** buttons and the same login prompts.
   Beeper makes this mandatory; Booplet keeps the screen but allows "skip for now", since the
   account already has bridges.
5. Skip the "download mobile apps" step.
6. If the account has at most one connected network, prompt once to connect more.
7. Land in the **inbox**.

---

## 8. Notifications behavior

A notification needs all three layers to allow it: OS → app settings → per account/per chat.

- **Settings → Notifications**: message and group notifications on/off, sound, **delay** (a long
  delay makes notifications feel broken), *show while app is in focus*, reaction and typing
  alerts, DMs vs Groups toggles. Per-chat sounds live in Chat Info (*Silent* still shows the
  notification).
- **Per account**: Settings → Accounts → account → notifications, sound, message previews.
- **Muted chats**: no notification and no count; @mentions and replies to you show a **grey dot**.
  A mention in a muted chat *does* notify.
- **Low Priority**: fully muted except @mentions and replies to you.
- **Badges**:
  - Inbox badge = unread **chats** in the Inbox.
  - Network badge = unread chats for that network not already counted (§2).
  - **Dock/taskbar badge = unread chats in the Inbox only.**
- Opening the app from a notification marks only the opened chat read, not the chat that was open
  before.
- **Linux**: no GNOME-only services. Use `org.freedesktop.Notifications` and a
  StatusNotifierItem tray icon with the unread count; closing to tray is configurable.

---

## 9. Theming

- **Light/dark** follows the system and must switch live. Scrollbars, popouts and text-selection
  toolbars match the active scheme.
- **Accent/palette**: Settings → Appearance → **Color Palette** accepts a **hex code**.
- **Chat themes**: default look (bubble colours, solid or image background) in Settings →
  Appearance → Chat Appearance; per-chat override via Chat Info → Edit → Chat Theme.
- **Built-in themes** plus **Custom CSS** (open/reload/reset).
- **Font size**, and a separate sidebar-density setting.
- **Motion**: *Autoplay GIFs* and *Animate avatars and emoji* (default on).
- **"Show message previews"** hides the list's second line.
- Must be theme-aware: check colour (black on light, white on dark), scrollbars, popout
  backgrounds, label icons in the inbox chrome (no white-on-white), unread row backgrounds.

---

## 10. Keyboard shortcuts

`Ctrl` is `⌘` on macOS. Shortcuts are remappable (Settings → Keyboard Shortcuts); `Ctrl+/` shows
the cheat sheet.

| Action | Shortcut |
| --- | --- |
| Open Search (search + recent chats) | `Ctrl+K` (`Ctrl+F` searches in chat) |
| Command bar (actions, join Matrix room, dev items) | `Ctrl+J` |
| Archive current chat **and mark read** | `Ctrl+E` |
| Archive **all** read chats (broom 🧹) | `Ctrl+Shift+E` |
| Toggle Inbox ⇄ Archive | `Ctrl+;` |
| Jump to most recent unread chat | `Ctrl+U` |
| Mark current chat unread | `Ctrl+Shift+U` |
| Next/previous chat, marking read | `Ctrl+Alt+↓` / `Ctrl+Alt+↑` |
| Navigate list without changing read state | `↑` `↓`, then `Enter` to open |
| Return to home/inbox screen | `Esc` |
| Cycle through 20 most recent chats | `Ctrl+Tab` |
| Collapse/expand Spacebar | `Ctrl+S` |
| Reply to recent messages | `Ctrl+Shift+↑` / `Ctrl+Shift+↓` (from composer) |
| Edit your most recent send | `↑` (empty composer) |
| Forward message (in picker) | `Ctrl+Enter` |
| Quick reaction on selected message | `Ctrl+Shift+R` |
| Open first link in selected message | `Ctrl+Shift+H` |
| Open emoji picker (message selected) | `→` |
| Show shortcut cheat sheet | `Ctrl+/` |
| Toggle Chat Info | remappable; Beeper's default unverified (~`Ctrl+Shift+I`) |
| Switch panes (inbox ↔ chat) | `Ctrl+Alt+S` (community-reported) |
| Send message / new line / send+archive | `Enter` / `Shift+Enter` / remappable |
| Open settings | `Ctrl+,` (typical; remappable) |

Double-click a chat → open or archive (configurable). Double-click a message → quick reaction
(configurable).

---

## 11. Per-network behavior differences (what must vary)

| Area | Behavior |
| --- | --- |
| Read receipt **style** | WhatsApp/GMessages: blue double check; Telegram: double check; Signal: opaque double check; FB/IG: "Seen"/avatar; Google Chat & LinkedIn: avatar; X: "Seen"/"Seen By"; Matrix: "Seen by name"; Slack/Discord: none. Toggle: *Use network-specific read receipt style*. |
| Read receipt **support** | Slack, Discord: none. Google Messages: DMs only. iMessage: unreliable/absent. |
| Typing indicators | Not on Google Messages; supported on Signal groups, WhatsApp, Telegram, etc. Global toggle in Appearance. |
| Reactions | Hidden where unsupported (e.g. SMS/MMS without RCS). |
| Edits | Beeper/Matrix, Discord, Google Chat, Slack, Telegram, WhatsApp only. |
| Stickers | iMessage, WhatsApp, Telegram, Signal, Beeper (native packs), Messenger (size normalized). |
| Rich text/formatting | Discord/Slack code-block formatting has an Appearance toggle; Slack keeps blank lines; Discord shows server profiles in mentions. |
| Group naming | Rename supported on Google Messages, not others; Slack custom group DM names shown. |
| History backfill | WhatsApp: up to 1 year; GMessages: 25 chats × 50 messages; varies per network. |
| Connectivity | WhatsApp needs the phone reachable every 12–14 days; GMessages needs the phone online (messages queue when offline); on-device and cloud accounts fail differently. |
| Feature gating | `com.beeper.room_features` → grey out unsupported composer/message actions per room. |
| Incognito | The network decides what the *other side* sees. |
| Unread/mute sync | Mute, low priority and archive are Beeper-side (native apps unaffected), except networks with their own archive (Telegram/WhatsApp/GMessages). |

---

## 13. Prioritized "feels like Beeper" list

### P0 — without these it doesn't feel like Beeper
1. **One unified inbox** with a **network badge on every avatar** and per-network filtering; no
   Matrix jargon anywhere.
2. **Inbox semantics exactly as Beeper** (§3.5; precedence rules in PLAN.md).
3. **Hover archive button** on rows + `Ctrl+E`, `Ctrl+Shift+E`, `Ctrl+;`, `Ctrl+U`.
4. **Row anatomy** (§3.4): bold unread name, preview with theme-correct read checks, relative
   timestamp, unread pill, draft prefix, muted grey dot for mentions.
5. **Favourites avatar grid** above the list, drag-reorderable, respecting the unread filter.
6. **Send status ticks with network-specific styling** (default on); failed → red + Retry.
7. **Reply grouping with vertical lines**; day dividers; unread divider.
8. **Reactions** as bubble-attached pills, hidden when unsupported; quick reaction on
   double-click / `Ctrl+Shift+R`.
9. **Composer fidelity**: Enter / Shift+Enter, reply/edit bar, drafts in the list, voice note with
   waveform, `:` emoji autocomplete, attachment previews.
10. **Message context menu**: Reply/React/Copy/Forward/Bookmark/Mark unread/Report.
11. **Dark/light correctness everywhere** (checks, scrollbars, popouts, badges).
12. **Typing indicator**, and per-chat/per-account notification settings that behave (muted →
    grey dot only; mention → notify).

### P1 — strongly shapes perceived fidelity
13. **Spaces and accounts navigation** (Inbox/Archive/Requests/Low Priority + accounts) with
    unread badges, no double counting, red ✕ disconnect state + reconnect pop-up. (Booplet: chips,
    not a rail.)
14. **Chat Info panel** (§5): Media grid, Bookmarks below Media, contact info, members, notes,
    per-chat notification sound (incl. Silent).
15. **`Ctrl+K` search** (recent chats + filters by network/type/time/media) and **`Ctrl+J`
    command bar** (max 700 px wide, 60vw).
16. **Link previews** incl. YouTube inline player; **media galleries** for back-to-back sends.
17. **Voice notes**: recording UI, waveform scrub, persistent floating player, transcription.
18. **Inbox filter tabs**: Unread / Drafts (only when present) / Unanswered / Groups / DMs.
19. **Multi-select bulk actions** ("Begin Selecting" / Ctrl-click).
20. **Per-message profiles, mention hover cards**, group "Seen by N" on hovering your tick.
21. **Settings that keep your place**, with editable Keyboard Shortcuts and a `Ctrl+/` cheat sheet.
22. **Accounts screen** (§6.1): on-device vs cloud, status states, Reconnect, add-account flows
    (QR/code/web login).

### P2 — polish that rounds it out
23. Incognito mode ("Unread until you reply." + Mark as read).
24. Forward to several networks (`Ctrl+Enter`).
25. Chat themes (default + per chat) and hex colour palette.
26. Auto-archive rules + "After archive → open next chat / do nothing".
27. Merged chats (one timeline, combined badge, network indicators between messages).
28. Reminders / Send Later / Undo Send behind a Plus flag (affordances visible, actions stubbed).
29. Sticker and GIF pickers with motion-disable settings.
30. Tray icon + dock/taskbar unread badge (Inbox-only count).

---

## 14. Source list

**Official Beeper**
- https://www.beeper.com/changelog/desktop
- https://blog.beeper.com/2023/07/27/hot-beeper-summer/ (inbox, spacebar, receipts)
- https://blog.beeper.com/2023/08/17/power-moves-beepers-keyboard-shortcuts/
- https://blog.beeper.com/2023/09/29/update-and-enhance/ (network-specific receipts, styling)
- https://blog.beeper.com/2023/10/06/the-stickers-and-more-have-landed/
- Help center (https://help.beeper.com/):
  - https://help.beeper.com/inbox-tips-and-tricks-all-apps-guide
  - https://help.beeper.com/pin-vs-favorite-chats
  - https://help.beeper.com/en_US/desktop/how-does-the-badge-count-works
  - https://help.beeper.com/en_US/desktop/desktop-notifications
  - https://help.beeper.com/en_US/desktop/how-do-i-add-a-chat-network
  - https://help.beeper.com/en_US/desktop/beeper-desktop-how-to-navigate-beeper-with-keyboard-shortcuts
  - https://help.beeper.com/en_US/desktop/useful-desktop-search-filters
  - https://help.beeper.com/en_US/desktop/chat-themes-on-beeper-desktop
  - https://help.beeper.com/en_US/desktop/how-can-i-arrange-my-chat-networks-v4
  - https://help.beeper.com/en_US/desktop/how-to-stop-gifs-and-animated-avatars-or-emoji-on-beeper-desktop
  - https://help.beeper.com/chat-network-disconnection
  - https://help.beeper.com/en_US/quick-references/desktop-getting-started-guide
  - https://help.beeper.com/bookmarks
  - https://help.beeper.com/incognito-mode-getting-started-guide
  - https://help.beeper.com/en_US/beeper-plus/merge-chats-getting-started-guide
  - https://help.beeper.com/en_US/troubleshooting/why-arent-my-notifications-showing-up
  - https://help.beeper.com/quick-references/beeper-chat-support-matrix (feature matrix,
    authoritative)
  - https://help.beeper.com/en_US/chat-networks/google-messages-getting-started-guide
  - https://help.beeper.com/chat-networks/whatsapp
- https://beeper.notion.site/a96db72c53db4a9883e1775bcb61bb80 (network feature matrix)
- https://developers.beeper.com/desktop-api-reference/resources/accounts/methods/list/index.md
  (account status enum)

**Third-party / community**
- https://www.xda-developers.com/beeper-hands-on/ (desktop screenshots, low-priority on connect)
- https://gizmodo.com/use-beeper-texts-imessage-google-chat-instagram-dm-1850690228 (layout)
- https://gist.github.com/0xdevalias/3d2f5a861335cc1277b21a29d1285cfe (v4 DOM/CSS evidence:
  `.brand-combined-icon.is-badge`, `.pinned-threads`, command bar 60vw/700px)
- https://github.com/beeper/themes and issue #6 (density, hover buttons, favourites, icon colour)
- https://shortcutskeys.com/applications/beeper/shortcuts/ (shortcut table)
- https://www.reddit.com/r/beeper/comments/1h8b14h/ (pane switching, `Ctrl+Alt+S`)
- https://www.reddit.com/r/beeper/comments/1mq1fq5/ (pin/favourite)
- https://www.reddit.com/r/beeper/comments/1uwiw7f/ (bottom-tab experiment)
