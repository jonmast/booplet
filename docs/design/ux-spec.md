# beeper-lite — Beeper Desktop UX Reproduction Spec

Goal: document the Beeper desktop app's UX in enough detail to reproduce it in the Booplet UI,
plus a prioritized "make it feel like Beeper" list.

> **Historical note:** the widget/size spec in §12 describes the GTK4/libadwaita client that was
> removed in favour of Rune (booplet-e6y, 2026-11-21). Sections 1–11 are the toolkit-neutral UX
> reference Rune is built against.

Scope: UI/UX research only (no code). Target reference client: **Beeper Desktop v4** (the 2025 rewrite,
current in 2026), which is the app beeper-lite is cloning. Where a behavior comes from the older v3 UI
or from mobile and is *not* confirmed in v4, it is marked `(v3)` or `(mobile)`.

> Caveat: Beeper briefly shipped an iOS-style bottom-tab desktop UI in July 2026 and reverted it after
> backlash (https://www.reddit.com/r/beeper/comments/1uwiw7f/). The canonical desktop layout is the
> three-pane layout described below — do not reproduce the bottom-tab experiment.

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

1. **Spacebar** (Beeper's term): a narrow vertical rail of icons — Beeper "spaces"
   (Inbox, Archive, Requests, Low Priority, Reminders, Send Later) followed by one icon per
   connected **chat network account**. Collapsible (hamburger/"stack of papers" icon at top, or
   `Ctrl+S`). Network icons are drag-reorderable.
2. **Inbox pane**: title + inbox dropdown, search/new-chat controls, filter tab bar, pinned/favourites
   avatar grid, then the virtualized chat list.
3. **Chat pane**: chat header (avatar, name, network badge, `i` info button, feedback button),
   message timeline, typing indicator, composer.
4. **Chat Info**: right-side panel opened from the header (`i`, chat title, or the *Toggle Chat Info*
   shortcut). Overlay/collapsible; content scrolls.

Behaviors that shape the layout:

- Settings opens in a **popout window** (so you don't lose your place in a chat) — v4 keeps this.
- The inbox column is user-resizable (drag handle); it "can be made more narrow"; a setting exists
  to decrease sidebar density.
- When the chat list is hidden, **hovering the left edge reveals it** `(v4.0.49)`.
- Narrow windows: the chat info panel overlays rather than squeezing content; a single-pane mode was
  requested for years and only landed later — treat 3-pane as canonical, and collapse gracefully
  (see §11) rather than inventing a phone layout.

Sources: https://blog.beeper.com/2023/07/27/hot-beeper-summer/ ·
https://help.beeper.com/en_US/desktop/how-does-the-badge-count-works ·
https://gizmodo.com/use-beeper-texts-imessage-google-chat-instagram-dm-1850690228 ·
https://www.beeper.com/changelog/desktop (multiple entries) ·
https://www.reddit.com/r/beeper/comments/1h8b14h/

---

## 2. Spacebar (left rail)

- Top: hamburger / "stack of papers" icon → collapse/expand (`Ctrl+S`).
- Then **spaces** with unread badge counts: **Inbox, Archive, Requests, Low Priority, Reminders,
  Send Later** (Reminders/Send Later are Beeper Plus features; beeper-lite should ship the first four
  and can stub the rest).
- Then **one icon per connected network account** (WhatsApp, Signal, Telegram, …). Clicking filters the
  inbox to that network; clicking again (or clicking the Beeper icon) returns to the unified inbox.
- **Badge rules** (important, from the official help article):
  - Each space shows its own unread-chat count.
  - A network icon shows an unread badge *only* when unread chats exist for that network that are
    **not** already counted in the Inbox badge — i.e. avoid double counting; when inbox unread comes
    from WhatsApp, the WhatsApp icon shows **no** badge.
- **Disconnected account** = red ✕ overlaid on the network icon + a pop-up/banners with details and a
  *Reconnect* action (mobile uses a red banner; desktop uses a pop-up).
- Network icons are drag-reorderable (order persists).
- Icons are full-color brand marks; community requests repeatedly asked to desaturate them
  (they read as "in your face"), so slightly muted (≈ 0.75–0.9 saturation) is closer to what people
  actually run.

Sources: https://help.beeper.com/en_US/desktop/how-does-the-badge-count-works ·
https://help.beeper.com/chat-network-disconnection ·
https://help.beeper.com/en_US/desktop/how-can-i-arrange-my-chat-networks-v4 ·
https://blog.beeper.com/2023/07/27/hot-beeper-summer/ ·
https://github.com/beeper/themes/issues/6 (DES-10915)

---

## 3. Inbox pane

### 3.1 Header

- Top-left: **"Inbox" title with a dropdown chevron** — the inbox menu. Entries include view switches
  and actions (e.g. *Merge Chats* lives here), plus settings entry points.
- Top-right: **Start a New Chat** button (opens a contact/chat picker).
- Settings entry: gear/cog (v3) or via the account avatar at bottom-left → **Settings > Accounts**.
  The **+** icon at the bottom-left of the window opens **Add an Account** directly.

### 3.2 Filter tab bar

A row of pill/tab filters under the header (`left-pane-header > tab-bar` in the DOM):

- **Section switches**: Inbox · Archive · Requests · Low Priority (+ Reminders, Send Later for Plus).
  `Ctrl+;` toggles Inbox ⇄ Archive.
- **Attribute filters**: **Unread**, **Drafts** (tab only appears when drafts exist), **Unanswered**,
  **Groups**, **DMs**. (Changelog v4.2.367/v4.3.x: "New ways to filter your chat list, including
  Drafts, Unanswered, and Groups"; "Added a DMs option in the chat list filters".)
- Unread filter also applies to the pinned/favourites grid (this was a community-requested fix, so
  implement it deliberately).
- Per-network filtering = clicking a network icon in the spacebar (or the network dropdown in search).

### 3.3 Pinned / Favourites grid

Above the list: a **grid of circular avatars** for Favorites (and, in some settings, Pinned chats).

- Grid cells ~60 px wide (CSS `minmax(60px, 1fr)`, 2–7 columns depending on pane width); avatar
  30 px (compact) up to ~40–44 px (default).
- Unread favourites get a badge/ring; `isUnread` / `isMuted` / `isPinned` classes exist per tile.
- Drag to reorder favourites.
- Setting: **"Use regular style for pinned chats"** — puts pins inline in the normal list instead of
  the avatar grid; **"Showing Favorite Chats First"** orders favourites by priority rather than
  recency (Settings > Inbox).
- **Pin vs Favorite** (official distinction):
  - *Favourite* = avatar bubble at the top of the inbox, syncs across all Beeper apps.
  - *Pin* = protects from Auto-Archive; pinned chats sort chronologically among themselves.
  - For beeper-lite: implement both states (`m.favourite` for favourites, and pin semantics as in
    PLAN.md) but present them as Beeper does — one avatar grid for favourites, inline pin marker
    for pins.

### 3.4 Inbox list item anatomy

```
┌────────────────────────────────────────────────────────────┐
│ ⬤ avatar (40px)  Name (bold if unread)        14:32  (3)  │
│    ⌗ net badge      preview / draft … [✔✔]                 │
└────────────────────────────────────────────────────────────┘
```

- **Avatar** 40 px circle. Group chats: 2×2 grid of member avatars (or composite). Initials fallback
  on colored circle.
- **Network badge**: small (16 px) brand icon at the avatar's bottom-right corner, sitting on a ring
  in the row's background color so it reads as a badge, not a sticker. In merged/DM rows this is the
  primary "which app is this" signal. (DOM: `.ThreadListItem-module__platformIcon >
  .brand-combined-icon.is-badge` — the *badge* variant sits on the avatar; there is also a
  non-badge platform icon used elsewhere, e.g. inline in the timeline of merged chats.)
- **Name**: single line, ellipsized. Bold when unread. `@` symbol marks mentions in the preview.
- **Preview**: second line — last message ("You: …" prefix for your own), plus state glyphs:
  - draft → "Draft:" prefix (drafts sync across devices)
  - your last message → **read-status checks** in the preview: `✔` = you read / `✔✔` = everyone read.
    Colors: black checks on light theme, white on dark (they used to be blue).
  - deleted/redacted messages are hidden from the inbox preview.
- **Timestamp**: right-aligned, top of row; relative today ("14:32", "Yesterday", "Mon", then date).
  Time format follows the system 12h/24h setting.
- **Unread badge**: right side — either a count pill (e.g. `3`) or a small dot for 1 unread;
  mentions show `@`. Muted chats: no count noise, a **grey dot** for mentions/replies-to-you only.
- **Indicators**: pin glyph, favourite heart, muted bell (silent bell icon), draft marker, reminder
  clock, send-later clock — small icons next to name or timestamp.
- **Hover reveals action buttons** on the right: **Archive** (primary; also **Pin/Unpin**; the
  configurable "chat action button (on hover)" setting controls the primary one). Middle-click on a
  row archives it. Hover actions are only shown in the Inbox view (not in Archive/Low Priority).
- **Selection state**: highlighted background + accent bar; `isUnread` rows have a subtly different
  background (Beeper uses a distinct unread row treatment, community CSS targets `.isUnread`).
- **Multi-select**: right-click → *Begin Selecting*, or `Ctrl/Cmd`-click rows → toolbar with bulk
  actions: Archive, Mute, Mark All as Read/Unread, Pin, Copy, Move to Low Priority, Label,
  Remind Me, Report a Problem.
- **Context menu** (right-click row): Archive/Unarchive, Pin/Unpin, Mute/Unmute, Mark Read/Unread,
  Low Priority, Copy, Label, Remind Me, Report a Problem, Begin Selecting.
- **Empty states**: Inbox empty → encouraging "inbox zero" state with a shortcut to Archive;
  Archive empty → plain empty text.
- **Order**: pinned chats first (chronologically among themselves), then by the timestamp of the
  newest **real message** — `m.room.message` / `m.sticker`, including bridged and decrypted ones, in
  or out. State events, membership changes, bridge status notices, receipts, **reactions** and
  **edits** do not move a row (a reaction can still unarchive per §3.5, but it does not reorder).
  A chat with no message yet sorts last and shows no timestamp.

### 3.5 Inbox semantics (must match Beeper exactly)

A chat appears in the **Inbox** when it:
- has unread messages, **or**
- is read but not moved to Archive/Low Priority, **or**
- has a **draft** (typed but unsent; drafts sync across devices).

- **Archive**: non-destructive; chat returns to Inbox on any new activity (send, receive, reaction,
  mark-unread). Drafts are cleared when a chat is archived. Archiving does **not** archive in the
  native app. Auto-archive rules (Settings > Inbox, e.g. "Archive chats older than …", "never").
- **Low Priority**: moves to the Low Priority space **and mutes** it (no visual/audible notification
  except @mentions and replies to your messages). Recommended for spam; WhatsApp-muted chats and
  X/Twitter message requests are auto-marked low priority on connect.
- **Requests**: Matrix invites / message requests grouped here.
- **Pins** survive Auto-Archive; **Favourites** always visible at top.
- Settings > General → **"After archive"** and **"After mark as read/unread"** behavior:
  *open next chat* / *do nothing* (inbox-zero workflows depend on this).

Sources: https://help.beeper.com/inbox-tips-and-tricks-all-apps-guide ·
https://help.beeper.com/pin-vs-favorite-chats ·
https://blog.beeper.com/2023/07/27/hot-beeper-summer/ ·
https://blog.beeper.com/2023/09/29/update-and-enhance/ ·
https://www.beeper.com/changelog/desktop ·
https://gist.github.com/0xdevalias/3d2f5a861335cc1277b21a29d1285cfe (DOM/class evidence) ·
https://www.xda-developers.com/beeper-hands-on/ (auto low-priority on connect)

---

## 4. Chat pane

### 4.1 Header

- Left: back/collapse affordance (narrow layouts), **avatar + network badge**, chat name
  (single line, ellipsized), and an **`i` info button** (opens Chat Info). Clicking the title also
  opens Chat Info.
- The chat title area shows contextual affordances:
  - **"Merge chats"** prompt bar for chats Beeper detects as the same person across networks.
  - **Feedback** button (v4.0.640).
- Right: search-in-chat (`Ctrl+F`), and other header actions.

### 4.2 Timeline

- **Bubbles**: own messages right-aligned (accent/tinted bubble), theirs left-aligned (neutral
  surface bubble). Group chats: sender name + per-sender color inside the bubble for the first
  message of a group; optional lab "distinct bubble color for each participant".
- **Grouping**: consecutive messages from the same sender within a short window are grouped —
  no repeated sender name/avatar, tighter vertical spacing, only the last message carries the
  timestamp. Consecutive **replies** are grouped with **vertical lines** instead of repeating the
  reply quote (v4.0.623) — this is a signature Beeper detail.
- **Day dividers** between days; **unread divider** line above the first unread message (in merged
  chats it sits above the earliest unread across the merged rooms).
- **Read position**: your own messages show a check status; in group chats, hovering the checkmark
  shows a **"Seen by N"** count.
- **Send status ticks** — network-specific style ON by default
  (Settings > Preferences > Timeline > *Use network-specific read receipt style*):
  - Beeper default: `✓` sent / `✓✓` read (black in light theme, white in dark — formerly blue).
  - WhatsApp/Google Messages: blue double checks; Telegram: double checks; Signal: opaque double
    checks; Facebook/Instagram: "Seen" or avatar; Google Chat / LinkedIn: your avatar;
    X: "Seen"/"Seen By"; Matrix: "Seen by [name]"; **Slack & Discord: no read receipts at all**.
  - States also include: sending (spinner/placeholder), failed (red + **Retry**), queued.
- **Reactions**: pill cluster attached to the bottom of the bubble (overlapping/adjacent avatars for
  multi-reactors), your own reaction highlighted; click a pill to toggle. Double-click a message →
  quick reaction (configurable emoji, Settings > General). `Ctrl+Shift+R` on a selected message.
  **Reactions not supported by the network are hidden**, and reaction/reply buttons are hidden in
  read-only chats.
- **Replies**: hover action or `Ctrl+Shift+↑/↓` — renders a quote block above the bubble with
  sender name + excerpt; clicking it scrolls to and **highlights** the original. Edited replies keep
  the link.
- **Edits**: edited marker (subtle "edited" label, distinct without relying on blur); editing your
  message reuses the composer with an "editing" tab above it. Press `↑` in an empty composer to edit
  your most recent send (only for networks that support edits: Beeper/Matrix, Discord, Google Chat,
  Slack, Telegram, WhatsApp).
- **Deletes**: two kinds — network delete (both sides, only where supported) and **"Remove from
  Beeper"** (local-only hide, right-click → Delete…).
- **Link previews** (`com.beeper.linkpreviews`): rich card under the message — title, site name,
  description, image; **YouTube renders as an embedded player**; Tweet links get a special preview;
  previews survive message edits.
- **Media**: image/video thumbnails inline; **back-to-back media becomes a gallery** (grid/collage
  opening the full-screen viewer); PDFs preview in-app; full-screen viewer with download
  (confirmation for downloads) and (recent) Reply.
- **Voice notes**: mic button → recording UI with waveform, stop/trash controls; up to 10 minutes;
  scrub the waveform; play/pause with a floating **audio player that keeps playing when you switch
  chats**; auto-transcription on arrival (right-click → re-transcribe in correct language);
  "autoplay next voice note" setting.
- **Stickers/GIFs**: sticker picker (packs from iMessage/WhatsApp/Telegram/Signal/Beeper);
  GIF picker; autoplay GIFs unless Settings → Appearance → Conversation View → *Autoplay GIFs* is off
  (then a play button overlay). *Animate avatars and emoji* toggle likewise.
- **Typing indicator**: animated dots + name under the last message (or in the header), per-chat;
  global on/off in Settings > Appearance; support varies by network (e.g. Google Messages: not
  supported; Signal groups: supported).
- **Mentions**: `@you` highlighted specially in message text; hovering a mention opens a **hover
  card** with the person's profile.
- **Per-message profile**: clicking an avatar/name opens the sender's profile card (per-message
  profile data, including Discord server profiles and WhatsApp/Telegram profile info).
- **Incognito mode**: thread shows **"Unread until you reply."** with a **Mark as read** button at
  the bottom of the chat; your contacts only ever see *Delivered* until you reply/mark read.
- **Right-click message menu**: Reply, React, Copy (rich text), Forward Message (multi-network
  recipient picker, `Ctrl+Enter` to send), Bookmark, Edit/Delete (if supported), Mark as Unread
  (from this point), Report a Problem, Speak (macOS).
- **System/notice messages**: "X joined", "message disappeared" grouping, disappearing-message timer
  indicators, poll widgets (Facebook polls supported).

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

- Multiline auto-growing `GtkTextView`; **Enter sends, Shift+Enter newline** (both customizable in
  Keyboard Shortcuts: *Send Message*, *Insert New Line*, *Send Message & Archive*).
- **Rich text as you write** (markdown-ish formatting renders live); emoji autocomplete via
  `:name:`; skin tone picker (last choice becomes the default everywhere).
- Left cluster: **voice message (🎙)**, **sticker/emoji/GIF picker**, **attach (paperclip/plus)**,
  overflow menu. **Right**: send button (appears/activates when there is content), plus network
  badge/avatar showing which account will send (in merged chats you pick the reply network via the
  avatar in the composer).
- **Attachment previews** appear above the input when attaching or drag-dropping; warning when the
  chat doesn't support the media type.
- **Quick actions** row is customizable (Settings > Appearance > Composer).
- **Reply/edit mode**: composer transforms into a quoted/preview bar above the input with an X to
  cancel; editing shows a compact "editing" tab above the composer.
- **Drafts**: persisted per chat, synced across devices, shown in the inbox preview, cleared on
  archive; a *Drafts* filter tab appears only when drafts exist.
- **Undo Send** (Plus) and **Send Later** scheduling (Plus) — stub behind a flag; not required for
  parity but the affordances (clock icon) are part of the look.
- Unsupported actions are **greyed out** based on `com.beeper.room_features` (e.g. no reactions on
  SMS; no stickers where unsupported) rather than hidden inconsistently — Beeper's model is
  "grey out per network".

Sources: https://blog.beeper.com/2023/09/29/update-and-enhance/ ·
https://blog.beeper.com/2023/07/27/hot-beeper-summer/ ·
https://help.beeper.com/incognito-mode-getting-started-guide ·
https://www.beeper.com/changelog/desktop (v4.0.x–v4.3.x entries) ·
https://help.beeper.com/quick-references/beeper-chat-support-matrix

---

## 5. Chat Info (right panel)

Opened from header. Sections, top → bottom:

1. **Header**: avatar + name, network/account line, **Edit** button (top-right → *Chat Theme*,
   *Edit for Me* / custom name & photo), close.
2. **Actions row**: Search (in chat), Notifications sound (per-chat sound incl. *Silent*),
   Mute, Pin, Archive/Leave, Merge Chats, Report a Problem.
3. **Contact info** (v4: "User contact info added to Chat Info panel") — phone/email/username,
   with *Show more* truncation.
4. **Members** (groups) + **Notes** section (groups, v4.2.330).
5. **Media** — grid of images/videos/files/links; "Show more" only when there's more.
6. **Bookmarks** — right-clicked messages collected here, directly below Media (private, synced).
7. **Links** (links shown in chat), and for Matrix rooms a **Leave Chat** button.

Panel is a right overlay; `Toggle Chat Info` has its own keyboard shortcut.

Sources: https://help.beeper.com/bookmarks ·
https://help.beeper.com/en_US/beeper-plus/merge-chats-getting-started-guide ·
https://www.beeper.com/changelog/desktop

---

## 6. Settings & Accounts

Settings opens in a **popout window** (own title, ESC closes). Left nav sections:

- **General**: profile/username, sign-in methods, Incognito Mode, after-archive/after-read
  behaviors, time suggestions, "Keep minimized on launch", tray/quick-close behavior,
  Show WhatsApp Communities as separate spaces, sticker packs, Delete account.
- **Appearance**: color palette (hex color picker), themes, **Chat Appearance** (chat themes:
  bubble colors, solid/image backgrounds — default + per-chat), Chat List (double-click action,
  "Use regular style for pinned chats", sidebar width/density), Conversation View (Autoplay GIFs,
  Animate avatars and emoji), Composer (quick actions), Show message previews, font size, custom CSS
  (open/reload/reset), typing indicators, Discord/Slack formatting toggle.
- **Notifications**: messages/groups on-off, sound, **delay**, show-while-in-focus, reaction alerts,
  typing alerts, DMs vs Groups toggles, per-chat sounds (via Chat Info).
- **Accounts**: list of connected accounts (see §6.1).
- **Devices**: list devices, **Logout** per device (this is how you sign out), Recovery Key display
  (profile dropdown → Show Recovery Key), remove device.
- **Stickers**, **Keyboard Shortcuts** (editable: click the box, press keys, ✓ to save),
  **Labs**, **About/Help**, **Report a Problem**.

### 6.1 Accounts screen

- Grouped into two categories: **On-Device Accounts** and **Cloud Accounts**.
- Each row: network icon, account name/handle, **status** (`connected`, `connecting`, `backfilling`,
  `connection_required`, `reconnect_required`, `attention_required`, `disconnected`, `disabled` —
  from the Desktop API), status text, and per-account controls:
  - toggle notifications on/off + sound + show message preview
  - **Reconnect / Reauthenticate** for broken accounts
  - trash icon → delete account ("Sign out and delete all data" equivalent)
- **Add account flow**: `+` (bottom-left of window, or Settings → Accounts → `+` top-right, or
  "Add an account" at list bottom) → **Add an Account window** listing networks under On-Device vs
  Cloud → **Connect** → per-network login:
  - **QR code** (WhatsApp, WeChat, some on-device): show QR, scan with phone.
  - **6-digit/email or phone code**.
  - **Cookies / display_and_wait / browser login window** (Slack email login opens a web login;
    Beeper waits for the window to close).
  - After connect: brief "connecting/loading" spinner, then straight into the inbox.
- **Disconnected state UX**: red ✕ on the spacebar icon + pop-up explaining what's wrong and a
  *Reconnect* button; if no reconnect option is possible, offer *Report a Problem* and (desktop)
  a trash icon to delete and re-add.

Sources: https://help.beeper.com/en_US/desktop/how-do-i-add-a-chat-network ·
https://help.beeper.com/chat-network-disconnection ·
https://help.beeper.com/en_US/desktop/desktop-notifications ·
https://developers.beeper.com/desktop-api-reference/resources/accounts/methods/list/index.md ·
https://help.beeper.com/desktop-getting-started-guide

---

## 7. Onboarding / login flow

1. **Sign-in screen**: *Continue with Google* / *Continue with Apple* (macOS) / *Continue with Email*.
   Email path: enter email → **6-digit code** from email → (new account) pick username
   (lowercase letters, numbers, hyphens only).
2. **Returning account verification**: same 6-digit code, then verify via **emoji verification**
   with an existing Beeper session on another device **or** enter the **Recovery Key/code**
   (SSSS → cross-signing + key backup unlock; matches PLAN.md).
3. Recovery Key is surfaced later via Settings → profile → dropdown → **Show Recovery Key** (with
   copy + "save to password manager" guidance; Beeper does not store it).
4. **Connect your chat networks** screen: grid/list of networks with **Connect** buttons and the
   same per-network login prompts. *Cannot be skipped* in Beeper; beeper-lite should allow "skip for
   now" since our account already has bridges (deviation is safe and kinder, but keep the screen).
5. Optional "download mobile apps" step — omit.
6. One-time prompt to connect more accounts if you logged in with ≤1 connected account.
7. Land in the **inbox**.

Sources: https://help.beeper.com/en_US/quick-references/desktop-getting-started-guide ·
https://www.beeper.com/changelog/desktop

---

## 8. Notifications behavior

Three layers must all allow a notification: OS → Beeper Settings → per-account/per-chat.

- **Settings → Notifications**: enable/disable message + group notifications, notification sound,
  **notification delay** (a long delay makes notifications feel broken), *show while app is in
  focus* toggle, reaction/typing alerts, DMs vs Groups toggles, per-chat sounds (Chat Info →
  Notification sound, incl. *Silent* which still shows the notification).
- **Per-account**: Settings → Accounts → account → notifications/sound/message previews.
- **Muted chats**: no notification; only **@mentions** (and replies to you) produce a **grey dot**
  in the list. If you're mentioned in a muted chat you *do* get a notification (v4.0.604).
- **Low Priority**: fully muted except @mentions/threaded replies to you.
- **Badge counts**:
  - Inbox space badge = unread **chats** in the inbox.
  - Network icon badge = unread chats for that network *not already counted* (no double counting).
  - **Dock/taskbar badge = unread chats in the Inbox only.**
- **Foregrounding**: if you open the app by clicking a notification, the previously-open chat is
  *not* marked read (only the opened one is).
- **Linux (our target)**: no GNOME-only services — use `org.freedesktop.Notifications` (zbus) and a
  StatusNotifierItem tray icon (Beeper's Linux builds added a tray icon; closing to tray is
  configurable). Unread count in the tray is expected.

Sources: https://help.beeper.com/en_US/desktop/desktop-notifications ·
https://help.beeper.com/en_US/desktop/how-does-the-badge-count-works ·
https://help.beeper.com/en_US/troubleshooting/why-arent-my-notifications-showing-up ·
https://www.beeper.com/changelog/desktop

---

## 9. Theming

- **Light / dark**: follows the system preference (Beeper's Linux builds had a crash specifically
  when the system switched light↔dark — we must handle `AdwStyleManager` color-scheme changes
  live). Scrollbars, popouts, and text selection toolbars must all match the active scheme.
- **Accent / palette**: Settings → Appearance → **Color Palette** accepts a **hex code** directly.
- **Chat themes**: default chat look (bubble colors, solid or image background) in
  Settings → Appearance → Chat Appearance; per-chat override via Chat Info → Edit → Chat Theme.
- **Built-in themes** (Settings > Appearance), plus **Custom CSS** (open/reload/reset) — we do not
  need custom CSS, but our CSS class naming should be stable so power users can theme via GTK CSS.
- **Font size** setting (Settings → Appearance → font size), plus a separate "decrease sidebar
  density" preference.
- **Motion controls**: *Autoplay GIFs* and *Animate avatars and emoji* toggles (default on).
- **"Show message previews"** toggle for minimalists (hide second line in the list).
- Colors that must be theme-aware (frequently got it wrong in Beeper): checkmark color (black in
  light / white in dark), scrollbar colors, popout window backgrounds, label icons in the spacebar
  (white-on-white bug), unread row backgrounds.

Sources: https://help.beeper.com/en_US/desktop/chat-themes-on-beeper-desktop ·
https://help.beeper.com/en_US/desktop/how-to-stop-gifs-and-animated-avatars-or-emoji-on-beeper-desktop ·
https://github.com/beeper/themes · https://www.beeper.com/changelog/desktop

---

## 10. Keyboard shortcuts

`⌘` = Ctrl on Linux; Beeper's own cheat sheet is `Ctrl+/` (also Settings → Keyboard Shortcuts, and
shortcuts are user-remappable).

| Action | Shortcut |
| --- | --- |
| Open Search (search + recent chats) | `Ctrl+K` (also `Ctrl+F` in-chat search) |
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
| Toggle Chat Info | (remappable; default ~`Ctrl+Shift+I`-ish — verify in app) |
| Switch panes (inbox ↔ chat) | `Ctrl+Alt+S` (community-reported) |
| Send message / new line / send+archive | `Enter` / `Shift+Enter` / remappable |
| Open settings | `Ctrl+,` (typical; remappable) |

Double-click behaviors (Settings): double-click a chat → open/archive (configurable); double-click a
message → quick reaction (configurable).

Sources: https://blog.beeper.com/2023/08/17/power-moves-beepers-keyboard-shortcuts/ ·
https://shortcutskeys.com/applications/beeper/shortcuts/ ·
https://help.beeper.com/en_US/desktop/beeper-desktop-how-to-navigate-beeper-with-keyboard-shortcuts ·
https://www.beeper.com/changelog/desktop ·
https://www.reddit.com/r/beeper/comments/1h8b14h/ (Ctrl+Alt+S)

---

## 11. Per-network behavior differences (what must vary)

| Area | Behavior |
| --- | --- |
| Read receipt **style** | WhatsApp/GMessages: blue double check; Telegram: double check; Signal: opaque double check; FB/IG: "Seen"/avatar; Google Chat & LinkedIn: avatar; X: "Seen"; Matrix: "Seen by name"; Slack/Discord: none. Toggle: *Use network-specific read receipt style*. |
| Read receipt **support** | Slack, Discord: none. Google Messages: DMs only (not groups). iMessage: unreliable/absent. |
| Typing indicators | Not supported on Google Messages; supported on Signal groups, WhatsApp, Telegram, etc. Global toggle in Appearance. |
| Reactions | Hidden where unsupported (e.g. SMS/MMS without RCS). WhatsApp reactions depend on RCS for GMessages. |
| Edits | Beeper/Matrix, Discord, Google Chat, Slack, Telegram, WhatsApp only. |
| Stickers | iMessage, WhatsApp, Telegram, Signal, Beeper (native packs), Messenger (size normalized). |
| Rich text/formatting | Discord/Slack code-block formatting has an Appearance toggle; Slack keeps blank lines; Discord shows server profiles in mentions. |
| Group naming | Rename supported on Google Messages (new), not others; Slack custom group DM names shown. |
| History backfill | WhatsApp: up to 1 year; GMessages: 25 chats × 50 messages; varies per network. |
| Connectivity | WhatsApp requires the phone to be reachable every 12–14 days; GMessages requires the phone online (messages queue when offline); on-device vs cloud accounts differ in failure modes. |
| Feature gating | `com.beeper.room_features` → grey out unsupported composer/message actions per room. |
| Incognito | Network determines what the *other side* sees (table in §4.2). |
| Unread/mute sync | Mutes, low priority, archive are Beeper-side (don't affect native apps) except where the network has its own archive (Telegram/WhatsApp/GMessages). |

Feature matrix (authoritative): https://help.beeper.com/quick-references/beeper-chat-support-matrix ·
https://beeper.notion.site/a96db72c53db4a9883e1775bcb61bb80 ·
https://help.beeper.com/incognito-mode-getting-started-guide ·
https://help.beeper.com/en_US/chat-networks/google-messages-getting-started-guide ·
https://help.beeper.com/chat-networks/whatsapp

---

## 12. GTK4 / libadwaita design spec

### 12.1 Widget tree

```text
AdwApplicationWindow ("Beeper-lite")
└─ GtkBox (H)
   ├─ GtkRevealer  SPACEBAR RAIL  (transition: slide right, 150ms)
   │  └─ GtkListBox  (spaces + network accounts, GtkSignalListItemFactory)
   │       row: [icon 24px][label (when expanded)][unread pill]
   │       network row adds: badge overlay (red ✕) + drag source/dest
   │
   └─ AdwNavigationSplitView  PRIMARY_SPLIT
      ├─ sidebar: AdwToolbarView
      │  ├─ top bar: AdwHeaderBar (title button = inbox dropdown menu,
      │  │         [New Chat] [Search] )
      │  ├─ filter tab bar (GtkToggleButton in a GtkBox / AdwToggleGroup)
      │  ├─ favourites: GtkFlowBox in GtkScrolledWindow (height ~ 1-2 rows,
      │  │       ~96px; hidden when empty or when "regular style for pins")
      │  └─ GtkScrolledWindow
      │     └─ GtkListView (inbox) + GtkFilterListModel + GtkSortListModel
      │        factory → InboxRow (custom GtkBox subclass, see 12.3)
      │
      └─ content: AdwToolbarView  CHAT PAGE
         ├─ top bar: chat header (avatar+badge, name, [i], [search], [feedback])
         ├─ GtkScrolledWindow
         │  └─ GtkListView (timeline)  — reversed model, scroll-to-bottom
         │     factory → TimelineItem (bubble / divider / notice / gallery)
         ├─ typing indicator GtkRevealer
         ├─ reply/edit bar GtkRevealer
         └─ composer (GtkBox: [attach][voice][sticker][emoji] | GtkTextView |
              [send]  + network badge overlay)
      │
      └─ (nested) AdwOverlaySplitView  INFO_SPLIT   [toggle: Chat Info]
         └─ overlay: Chat Info (AdwToolbarView + GtkScrolledWindow)
```

- **`AdwNavigationSplitView`** for inbox↔chat: gives free collapsing behavior at narrow widths and
  matches GNOME conventions; set `collapsed` below ~720 px so the chat replaces the list (with back
  button) — Beeper's own answer to narrow windows.
- **`AdwOverlaySplitView`** for Chat Info: overlay by default (Beeper overlays it), can be snapped
  in at wide widths (`enable-show-gesture`/`enable-hide-gesture` on).
- Settings = separate `AdwApplicationWindow` (popout parity) with `AdwNavigationView` inside.
- Search (`Ctrl+K`) and Command bar (`Ctrl+J`) = `AdwDialog`/`AdwWindow` centered overlays;
  command bar width ≈ 60vw, **max-width 700px** (Beeper's own CSS), list of results with categories.

### 12.2 Sizes & spacing (recommended; Beeper's exact numbers aren't public)

| Element | Size |
| --- | --- |
| Spacebar rail, expanded | 72 px wide (icons 24–28 px, rows 48 px) |
| Spacebar rail, collapsed | 0 (hidden) — toggle `Ctrl+S` |
| Inbox pane width | default 360 px, min 260, max 480; user-draggable (GtkPaned) |
| Inbox row height | 60 px (avatar 40 px, 8 px vertical padding, 12 px horizontal) |
| Row avatar | 40 px circle; group = 2×2 composite |
| Network badge | 16 px icon, bottom-right of avatar, 2 px ring in row bg, offset (−4, −4) |
| Unread pill | min 18 px tall, 6 px horizontal padding, accent bg, white text, 9 px bold |
| Favourites grid cell | 60 px min width, avatar 32–40 px, 6 px gaps, max 2 rows then scroll |
| Chat header | 56 px tall (avatar 32 px) |
| Timeline max bubble width | 640 px (≈ 70% of pane), centered column |
| Bubble radius | 14 px (square corner on the tail side), 8 px/10 px padding |
| Bubble vertical gap | 2 px within a group, 10 px between groups |
| Day divider | centered label, 24 px margins |
| Composer | min 56 px, max ~40 % of pane height, 12 px margins, radius 12 px |
| Chat Info panel | 340 px overlay |
| Command/search dialog | 60 vw, max 700 px |
| Row hover | bg = `alpha(currentColor, 0.06)`; selected = accent @ 0.14 + 3 px leading bar |
| Unread row | bold name + `alpha(accent, 0.08)` bg |

Typography: system default; name 15 px medium, preview 14 px regular, timestamp 12 px dim,
badge 11–12 px bold. Beeper uses a fairly airy density — do not compress below these numbers.

### 12.3 Inbox row widget (factory)

```text
InboxRow (GtkBox H, 60px)
├─ GtkOverlay
│  ├─ Avatar (GtkPicture in GtkClip / AvatarWidgets) 40×40
│  └─ Badge overlay (bottom-end): network icon 16×16 + 2px ring (CssNode: .network-badge)
│      state variant .disconnected → red ✕ badge instead
├─ GtkBox (V, hexpand, 8px spacing 2px)
│  ├─ GtkBox (H): GtkLabel name (bold variant .unread, ellipsize) … GtkLabel time (.dim)
│  └─ GtkBox (H): GtkLabel preview (ellipsize) … [state icons: draft/pin/mute/clock]
│                 … GtkLabel unread pill / checkmarks / @mention
├─ hover action box (GtkRevealer, slide): [Pin] [Archive]  — revealed on :hover
└─ CssClasses: .row .unread .muted .pinned .draft .selected .offline
```

- Use **one** `GtkListBox`/`GtkListView` row widget with CSS classes for all state variants (this is
  how Beeper's DOM works: `isUnread`, `isMuted`, `isPinned`, `is-badge`) — never fork the widget.
- Hover actions: reveal via `GtkGestureMotion` enter/leave; they must not change row width (overlay
  or fixed-width trailing box).
- Middle-click → archive (`GtkGestureClick` button 2).

### 12.4 Network badge rendering

1. Load the brand SVG (one file per network, 16 px canvas, full color).
2. Draw at 16×16 over the avatar corner with a **ring of the row's background color** (2 px) —
   use `GtkOverlay` + a `GtkImage` with a CSS `box-shadow`/border in the themed background color so
   it stays correct in light/dark and over unread-row tint.
3. Variants: `.badge` (on avatar), `.rail` (24 px, spacebar), `.composer` (18 px),
   `.header` (16 px next to title). **Desaturate slightly (opacity .9)** for rail/list per community
   feedback.
4. Disconnected: replace with a red circle + ✕ (or overlay it) and set `.disconnected`; clicking the
   rail icon opens the reconnect pop-up.
5. Badge should be hidden on rows when the network badge setting is off (Beeper's *Minimal* reading
   experience hides network indicators) — keep a setting.

### 12.5 Timeline virtualization

- `GtkListView` over a flattened `GListStore` of `TimelineItem`s (message | day-divider |
  unread-divider | notice | gallery) with `GtkSignalListItemFactory`; bubbles are
  `GtkBox` subclasses with `GtkLabel` (use `pango` markup, `wrap`, `wrap-mode=word-char`).
- Model ordering: build ascending, then reverse via `GtkCustomSorter`, and keep the scroll anchored
  to the bottom (Beeper's bug list is full of "messages stuck at the bottom" issues — get this
  right: on insert near bottom, `scroll_to` the last row).
- Media/avatars: async load with a bounded LRU image cache (PLAN.md perf targets); never block the
  factory.
- Favourites `GtkFlowBox` is small and non-virtualized — fine.
- Inbox: `GtkFilterListModel` (space + network + attribute filter) → `GtkSortListModel`
  (pin/favourite first, then recency) → `GtkListView`. Update filters in place, never rebuild.

### 12.6 Theming implementation

- `AdwStyleManager` default (follow system) with an Appearance override (light/dark/automatic).
- Accent: set `accent-color`/`color-accent` via `AdwStyleManager`'s accent API or a CSS provider on
  the window; expose hex input like Beeper's Color Palette.
- Per-chat theme = scoped `GtkCssProvider` applied to the timeline widget with
  `--bp-bubble-own`, `--bp-bubble-other`, `--bp-chat-bg` custom properties.
- All colors must be defined as CSS nodes/classes (`.row.unread`, `.tick.read`, `.badge`) so
  light/dark is a single override block — Beeper's own history is a graveyard of one-off color bugs.

---

## 13. Prioritized "feels like Beeper" list

### P0 — without these it doesn't feel like Beeper
1. **One unified inbox** with a **network badge on every avatar** and per-network rail filtering;
   no Matrix jargon anywhere.
2. **Inbox semantics exactly as Beeper** (unread / read-not-archived / draft → Inbox; archive pops
   back on activity; low priority = muted+hidden; precedence rules from PLAN.md).
3. **Hover archive button** on rows + `Ctrl+E` (archive+mark read), `Ctrl+Shift+E` (archive all read),
   `Ctrl+;` (toggle archive), `Ctrl+U` (jump to unread).
4. **Row anatomy**: bold name when unread, preview line with **read-status checks** (`✔`/`✔✔`,
   theme-correct color), relative timestamp, unread pill, draft prefix, muted grey-dot-for-mentions.
5. **Favourites avatar grid** on top of the list, drag-reorderable, respecting the unread filter.
6. **Message send status ticks with network-specific styling** (default on) + failed → red + Retry.
7. **Reply grouping with vertical lines** for consecutive replies; day dividers; unread divider.
8. **Reactions** as bubble-attached pills; hidden when the network doesn't support them; quick
   reaction on double-click / `Ctrl+Shift+R`.
9. **Composer fidelity**: Enter sends / Shift+Enter newline, reply/edit transform bar, draft
   persistence in the list, voice note with waveform, emoji `:` autocomplete, attachment previews.
10. **Right-click message menu** with Reply/React/Copy/Forward/Bookmark/Mark-unread/Report.
11. **Dark/light correctness everywhere** (checks, scrollbars, popouts, badges).
12. **Typing indicator** and per-chat/per-account notification settings that actually behave
    (muted → grey dot only, mention → notify).

### P1 — strongly shapes perceived fidelity
13. **Spacebar rail** with spaces (Inbox/Archive/Requests/Low Priority) + accounts, unread badges
    with the no-double-counting rule, red ✕ disconnect state + reconnect pop-up, `Ctrl+S` collapse.
14. **Chat Info panel** with Media grid, Bookmarks below Media, contact info, members, notes, and
    per-chat notification sound (incl. Silent).
15. **`Ctrl+K` search** (recent chats + filters by network/type/time/media) and **`Ctrl+J` command
    bar** (max 700 px).
16. **Link previews** incl. YouTube inline player; **media galleries** for back-to-back sends.
17. **Voice notes**: recording UI, waveform scrub, floating persistent audio player, transcription.
18. **Inbox filter tabs**: Unread / Drafts / Unanswered / Groups / DMs (+ Drafts tab only when
    present).
19. **Multi-select bulk actions** from right-click ("Begin Selecting" / Ctrl-click).
20. **Per-message profiles / hover cards on mentions**; group "Seen by N" on hover of your tick.
21. **Settings as a popout window** with editable Keyboard Shortcuts and a `Ctrl+/` cheat sheet.
22. **Accounts screen**: on-device vs cloud grouping, status states, Reconnect button, add-account
    window with QR/code/web-login flows.

### P2 — polish that rounds it out
23. Incognito mode ("Unread until you reply." + Mark as read button).
24. Forward-to-multiple-networks picker (`Ctrl+Enter`).
25. Chat themes (default + per-chat) and hex color palette.
26. Auto-archive rules + "After archive → open next chat / do nothing".
27. Merged chats (single timeline, combined badge, network indicators between messages).
28. Reminders / Send Later / Undo Send behind a Plus flag (affordances visible, actions stubbed).
29. Sticker & GIF pickers with motion-disable settings.
30. Tray icon + dock/taskbar unread badge (inbox-only count).

---

## 14. Source list

**Official Beeper**
- https://www.beeper.com/ · https://www.beeper.com/changelog/desktop (and `/page/2` … `/page/18`)
- https://blog.beeper.com/2023/07/27/hot-beeper-summer/ (inbox redesign, spacebar, receipts)
- https://blog.beeper.com/2023/08/17/power-moves-beepers-keyboard-shortcuts/
- https://blog.beeper.com/2023/09/29/update-and-enhance/ (network-specific receipts, styling)
- https://blog.beeper.com/2023/10/06/the-stickers-and-more-have-landed/
- https://help.beeper.com/ (help center) — key articles:
  - https://help.beeper.com/inbox-tips-and-tricks-all-apps-guide
  - https://help.beeper.com/pin-vs-favorite-chats
  - https://help.beeper.com/en_US/desktop (index; 19 desktop guides)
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
  - https://help.beeper.com/quick-references/beeper-chat-support-matrix
- https://developers.beeper.com/desktop-api-reference/resources/accounts/methods/list/index.md
  (account status enum)

**Third-party / community (screenshots, DOM structure, real-world behavior)**
- https://www.xda-developers.com/beeper-hands-on/ (screenshots of desktop UI, low-priority auto-import)
- https://gizmodo.com/use-beeper-texts-imessage-google-chat-instagram-dm-1850690228 (layout: rail of
  network icons, cog above conversation list)
- https://gist.github.com/0xdevalias/3d2f5a861335cc1277b21a29d1285cfe (v4 DOM/CSS class evidence:
  `.left`, `.threads`, `.sidebar-thread`, `.pinned-threads`, `.brand-combined-icon.is-badge`,
  `.right-thread`, command bar 60vw/700px)
- https://github.com/beeper/themes (theming, appearance settings, community pain points)
- https://github.com/beeper/themes/issues/6 (sidebar density, pin/archive hover buttons, favourites)
- https://shortcutskeys.com/applications/beeper/shortcuts/ (shortcut table)
- https://www.reddit.com/r/beeper/comments/1uwiw7f/ (2026 bottom-tab UI experiment, reverted)
- https://www.reddit.com/r/beeper/comments/1mq1fq5/ (pin/favourite history)
- https://www.reddit.com/r/beeper/comments/1h8b14h/ (pane switching, `Ctrl+Alt+S`)
- https://9to5google.com/2025/02/25/beeper-desktop-ios-new-apps-beta/ (v4 rewrite built on Texts)
