//! The keyboard: one table for the bindings *and* the help sheet.
//!
//! Rune resolves modifiers per platform ([`rune::Mods::cmd`] is ⌘ on macOS and Ctrl
//! elsewhere), so a chord is written once as `mod+k` and reads `Ctrl+K` on Linux and
//! `⌘K` on macOS from the same [`rune::Keybind`]. [`ROWS`] is the single source:
//! [`dispatch`] matches key events against it, [`help_rows`] renders it, and
//! `tests/keys_shortcuts.rs` presses every chord on both platform mappings and
//! asserts the resulting state.
//!
//! [`ROWS`] holds the *defaults*. A user's remaps live in a [`Keymap`] (persisted
//! in the settings store, booplet-x0u.6) and every reader — [`action_for_on`],
//! [`help_rows`], the search row's keycap and the Shortcuts page — overlays it,
//! so there is still one effective table and no second list to drift. The page's
//! "press a new chord" mode goes through [`capture`], [`chord_literal`] and
//! [`conflict`]; a chord another row that can be active at the same time already
//! owns is refused with that row's name.
//!
//! Two rules keep the table honest:
//!
//! * A row's [`When`] says where it applies. [`When::Field`] rows are the message
//!   field's own chords (Ctrl+Z, Ctrl+A, Ctrl+C/V, Shift+Enter, Enter): they are
//!   listed for the help sheet and **never claimed** here. `tests/keys_shortcuts.rs`
//!   asserts that, and drives the real `Runtime` to prove the field still gets them.
//! * Escape, the arrows and Page/Home/End are context, not globals: [`When::Layer`]
//!   means "only while something is open", so Escape with nothing open stays the
//!   editor's blur. [`layers`] is the layer stack in paint order, so Escape pops
//!   exactly the topmost one; P6's lightbox and P11's info and find surfaces are
//!   entries there rather than special cases elsewhere. Rune's own modal dismiss
//!   runs before this table for sheets that are `.modal(true, …)`; the
//!   [`Action::CloseLayer`] row is the fallback path (and the one the wizard's
//!   Escape layering has always used).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use rune::{Chord, ChordKey, ChordMod, Key, KeyEvent, KeyPlatform, Keybind, Mods, Tx};

use crate::app::{AppMsg, AppState};

/// A row's stable name in a stored settings file (booplet-x0u.6).
///
/// Storage names a *row*, not an action: `Action::Field` appears five times and
/// `Action::ChatAt` nine, and a user's remap has to land on one line of the
/// sheet. The kebab strings are the wire format; a renamed Rust variant changes
/// nothing a file says. [`ShortcutId::parse`] is the one checked reader, and an
/// id this build does not know is ignored (with a log line) rather than failing
/// the whole store.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutId {
    SwitcherPrev,
    SwitcherNext,
    SwitcherAccept,
    NewChatPrev,
    NewChatNext,
    NewChatAccept,
    ForwardPrev,
    ForwardNext,
    ForwardAccept,
    ForwardAcceptAll,
    CloseLayer,
    MessageMenu,
    Switch,
    FindInChat,
    GlobalSearch,
    Help,
    CycleNext,
    CyclePrev,
    RecentNext,
    RecentPrev,
    UnreadNext,
    UnreadPrev,
    FocusInbox,
    ArchiveCurrent,
    ArchiveSpace,
    JumpUnread,
    ArchiveAllRead,
    MarkUnread,
    CompactBack,
    Chat1,
    Chat2,
    Chat3,
    Chat4,
    Chat5,
    Chat6,
    Chat7,
    Chat8,
    Chat9,
    PageUp,
    PageDown,
    Top,
    Bottom,
    SelectPrev,
    SelectNext,
    MessageActions,
    ReplyLast,
    CopySelected,
    OpenMedia,
    SaveSelected,
    OpenLink,
    Newer,
    FieldSend,
    FieldNewline,
    FieldUndo,
    FieldSelectAll,
    FieldClipboard,
    ToggleTheme,
    Settings,
    CloseWindow,
    Quit,
}

impl ShortcutId {
    /// Every id, in table order: the settings page lists the same order the
    /// sheet does.
    pub const ALL: [ShortcutId; 60] = [
        ShortcutId::SwitcherPrev,
        ShortcutId::SwitcherNext,
        ShortcutId::SwitcherAccept,
        ShortcutId::NewChatPrev,
        ShortcutId::NewChatNext,
        ShortcutId::NewChatAccept,
        ShortcutId::ForwardPrev,
        ShortcutId::ForwardNext,
        ShortcutId::ForwardAccept,
        ShortcutId::ForwardAcceptAll,
        ShortcutId::CloseLayer,
        ShortcutId::MessageMenu,
        ShortcutId::Switch,
        ShortcutId::FindInChat,
        ShortcutId::GlobalSearch,
        ShortcutId::Help,
        ShortcutId::CycleNext,
        ShortcutId::CyclePrev,
        ShortcutId::RecentNext,
        ShortcutId::RecentPrev,
        ShortcutId::UnreadNext,
        ShortcutId::UnreadPrev,
        ShortcutId::FocusInbox,
        ShortcutId::ArchiveCurrent,
        ShortcutId::ArchiveSpace,
        ShortcutId::JumpUnread,
        ShortcutId::ArchiveAllRead,
        ShortcutId::MarkUnread,
        ShortcutId::CompactBack,
        ShortcutId::Chat1,
        ShortcutId::Chat2,
        ShortcutId::Chat3,
        ShortcutId::Chat4,
        ShortcutId::Chat5,
        ShortcutId::Chat6,
        ShortcutId::Chat7,
        ShortcutId::Chat8,
        ShortcutId::Chat9,
        ShortcutId::PageUp,
        ShortcutId::PageDown,
        ShortcutId::Top,
        ShortcutId::Bottom,
        ShortcutId::SelectPrev,
        ShortcutId::SelectNext,
        ShortcutId::MessageActions,
        ShortcutId::ReplyLast,
        ShortcutId::CopySelected,
        ShortcutId::OpenMedia,
        ShortcutId::SaveSelected,
        ShortcutId::OpenLink,
        ShortcutId::Newer,
        ShortcutId::FieldSend,
        ShortcutId::FieldNewline,
        ShortcutId::FieldUndo,
        ShortcutId::FieldSelectAll,
        ShortcutId::FieldClipboard,
        ShortcutId::ToggleTheme,
        ShortcutId::Settings,
        ShortcutId::CloseWindow,
        ShortcutId::Quit,
    ];

    /// The string a store writes for this id (the serde name, so the enum is
    /// the only mapping).
    pub fn id(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// The id a stored string names. The serde enum above is the single
    /// mapping; this is the tolerant read the store uses, so one unknown id
    /// does not fail the whole file.
    pub fn parse(text: &str) -> Option<ShortcutId> {
        serde_json::from_value(serde_json::Value::String(text.to_owned())).ok()
    }

    /// The row this id names.
    pub fn row(self) -> Option<&'static Shortcut> {
        ROWS.iter().find(|row| row.id == self)
    }

    /// The settings page's name for the row: the sheet's title, with the chat
    /// number spelled out for the nine `mod+1…9` lines.
    pub fn title(self) -> &'static str {
        match self {
            ShortcutId::Chat1 => "Jump to chat 1",
            ShortcutId::Chat2 => "Jump to chat 2",
            ShortcutId::Chat3 => "Jump to chat 3",
            ShortcutId::Chat4 => "Jump to chat 4",
            ShortcutId::Chat5 => "Jump to chat 5",
            ShortcutId::Chat6 => "Jump to chat 6",
            ShortcutId::Chat7 => "Jump to chat 7",
            ShortcutId::Chat8 => "Jump to chat 8",
            ShortcutId::Chat9 => "Jump to chat 9",
            _ => self.row().map_or("Shortcut", |row| row.title),
        }
    }

    /// The section the settings page groups this row under.
    pub fn group(self) -> Option<Group> {
        self.row().map(|row| row.group)
    }
}

/// Where a row applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Anywhere, including from the message field (a `Key::Command` chord).
    Anywhere,
    /// Only while the quick switcher is open; it owns the arrows and Return.
    Switcher,
    /// Only while the new-chat dialog is open (booplet-k6o).
    NewChat,
    /// Only while the forward picker is open (booplet-njt).
    Forward,
    /// Only while a layer is open (sheet, lightbox, switcher, wizard, picker, reply).
    Layer,
    /// Only when the message field is *not* focused: Rune gives Page/Home/End to a
    /// focused editor first, which is what a writer expects.
    Timeline,
    /// The message field's own chord. Documented, never claimed by the app.
    Field,
}

/// What a chord asks for. Every variant is applied by [`apply`] through `AppMsg`
/// (or a `Tx` scroll/quit request), so the table has no side effects of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Quick switch: open or close the Ctrl+K palette.
    Switch,
    /// Find in the open conversation (⌘F / Ctrl+F).
    FindInChat,
    /// The global search layer over every chat and message (⌘⇧F / Ctrl+Shift+F).
    GlobalSearch,
    /// The keyboard shortcut sheet.
    Help,
    /// Cycle the current filter by ±1 (⌘↑/↓, Ctrl+↑/↓).
    Cycle(i32),
    /// Walk the most-recently-used chats by ±1 (⌃⇥ / ⌃⇧⇥).
    Recent(i32),
    /// Step through unread chats by ±1 (⌥↑/↓).
    Unread(i32),
    /// Open the Nth chat of the current filter (⌘1…⌘9, 1-based).
    ChatAt(usize),
    /// Archive/unarchive the open chat (⌘E / Ctrl+E).
    ArchiveCurrent,
    /// Archive every read chat in the Inbox (⌘⇧E / Ctrl+Shift+E), write-gated.
    ArchiveAllRead,
    /// Open the most recent unread chat (⌘U / Ctrl+U).
    JumpUnread,
    /// Mark the open chat unread (⌘⇧U / Ctrl+Shift+U).
    MarkUnreadCurrent,
    /// Show the Archive space, or return to the Inbox (⌘; / Ctrl+;).
    ToggleArchiveSpace,
    /// Focus the inbox list from anywhere (⌘0 / Ctrl+0).
    FocusInbox,
    /// Leave the compact chat page for the inbox (Alt+Left, Escape).
    CompactBack,
    /// The accounts surface, where settings live.
    Settings,
    CloseWindow,
    Quit,
    SwitcherMove(i32),
    SwitcherAccept,
    /// The new-chat dialog's own arrows and Return (booplet-k6o).
    NewChatMove(i32),
    NewChatAccept,
    /// The forward picker's arrows and Return (booplet-njt).
    ForwardMove(i32),
    ForwardAccept,
    /// Ctrl+Enter in the forward picker: send to every checked chat (booplet-njt.1).
    ForwardAcceptAll,
    /// Escape: pop exactly one layer.
    CloseLayer,
    /// The message menu from the keyboard (Menu key / Shift+F10).
    MessageMenu,
    /// Step the message selection by ±1 (⌘⇧↑/↓).
    SelectMessage(i32),
    /// Open the selected message's menu (⌘⇧M).
    MessageActions,
    /// Reply to the selected message, else the newest (⌘⇧R).
    ReplyLast,
    /// Copy the selected message's text (⌘⇧C).
    CopySelected,
    /// Open the selected message's media (⌘⇧O).
    OpenSelectedMedia,
    /// Save the selected message's original file or voice note (⌘⇧S).
    SaveSelected,
    /// Open the selected message's first link (⌘⇧H).
    OpenSelectedLink,
    /// Page a live context window toward the newest messages (⌘⇧N).
    Newer,
    /// Flip the palette between light and dark (⌘⇧T).
    ToggleTheme,
    PageUp,
    PageDown,
    Top,
    Bottom,
    /// A message-field chord: listed in the sheet, never claimed here.
    Field,
}

/// A help sheet section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Navigate,
    Lists,
    Timeline,
    Messages,
    Window,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Navigate => "Go to",
            Group::Lists => "Lists and layers",
            Group::Timeline => "Timeline",
            Group::Messages => "Message field",
            Group::Window => "Window",
        }
    }
    pub const ALL: [Group; 5] = [
        Group::Navigate,
        Group::Lists,
        Group::Timeline,
        Group::Messages,
        Group::Window,
    ];
}

/// One row of the table: a stable id, an action, the chords that ask for it, and
/// what the help sheet says about it. `keys` is the [`Keybind`] literal syntax;
/// [`unparsed`] is empty in a green test run, so a typo cannot become a silent
/// dead key. `default_keys` is the row's literal before any user remap.
#[derive(Debug)]
pub struct Shortcut {
    /// The typed id a stored remap names (booplet-x0u.6).
    pub id: ShortcutId,
    pub action: Action,
    pub keys: &'static str,
    pub group: Group,
    pub when: When,
    pub title: &'static str,
    pub detail: &'static str,
}

const fn row(
    id: ShortcutId,
    action: Action,
    keys: &'static str,
    group: Group,
    when: When,
    title: &'static str,
    detail: &'static str,
) -> Shortcut {
    Shortcut {
        id,
        action,
        keys,
        group,
        when,
        title,
        detail,
    }
}

/// The table, in help-sheet order. Scoped rows come before unscoped ones so a plain
/// ↑ while the switcher is open moves its selection rather than nothing.
pub static ROWS: &[Shortcut] = &[
    // -- the quick switcher owns arrows and Return while it is open -------------
    row(
        ShortcutId::SwitcherPrev,
        Action::SwitcherMove(-1),
        "up",
        Group::Lists,
        When::Switcher,
        "Previous result",
        "In the quick switcher",
    ),
    row(
        ShortcutId::SwitcherNext,
        Action::SwitcherMove(1),
        "down",
        Group::Lists,
        When::Switcher,
        "Next result",
        "In the quick switcher",
    ),
    row(
        ShortcutId::SwitcherAccept,
        Action::SwitcherAccept,
        "enter",
        Group::Lists,
        When::Switcher,
        "Open the selected chat",
        "In the quick switcher",
    ),
    // -- the new-chat dialog owns arrows and Return while it is open -----------
    row(
        ShortcutId::NewChatPrev,
        Action::NewChatMove(-1),
        "up",
        Group::Lists,
        When::NewChat,
        "Previous contact",
        "In the new-chat dialog",
    ),
    row(
        ShortcutId::NewChatNext,
        Action::NewChatMove(1),
        "down",
        Group::Lists,
        When::NewChat,
        "Next contact",
        "In the new-chat dialog",
    ),
    row(
        ShortcutId::NewChatAccept,
        Action::NewChatAccept,
        "enter",
        Group::Lists,
        When::NewChat,
        "Open or start the chat",
        "The highlighted contact, or the typed number/username",
    ),
    // -- the forward picker owns arrows and Return while it is open -----------
    row(
        ShortcutId::ForwardPrev,
        Action::ForwardMove(-1),
        "up",
        Group::Lists,
        When::Forward,
        "Previous chat",
        "In the forward picker",
    ),
    row(
        ShortcutId::ForwardNext,
        Action::ForwardMove(1),
        "down",
        Group::Lists,
        When::Forward,
        "Next chat",
        "In the forward picker",
    ),
    row(
        ShortcutId::ForwardAccept,
        Action::ForwardAccept,
        "enter",
        Group::Lists,
        When::Forward,
        "Forward to the highlighted chat",
        "The message menu's Forward action opens this picker",
    ),
    row(
        ShortcutId::ForwardAcceptAll,
        Action::ForwardAcceptAll,
        "mod+enter",
        Group::Lists,
        When::Forward,
        "Send to every checked chat",
        "Space checks a row; with none checked this is the highlighted chat",
    ),
    row(
        ShortcutId::CloseLayer,
        Action::CloseLayer,
        "escape",
        Group::Lists,
        When::Layer,
        "Close the top layer",
        "A sheet, chat info, the find bar, the lightbox, the switcher, a picker or a reply",
    ),
    row(
        ShortcutId::MessageMenu,
        Action::MessageMenu,
        "contextmenu, shift+f10",
        Group::Lists,
        When::Timeline,
        "Message and chat actions",
        "Right-click, the Menu key or Shift+F10: a message's menu; on an inbox row or the list it opens the chat's Archive/Pin/Mute/Mark-unread menu",
    ),
    // -- navigation ------------------------------------------------------------
    row(
        ShortcutId::Switch,
        Action::Switch,
        "mod+k",
        Group::Navigate,
        When::Anywhere,
        "Quick switch",
        "Jump to any chat; type to filter",
    ),
    row(
        ShortcutId::FindInChat,
        Action::FindInChat,
        "mod+f",
        Group::Navigate,
        When::Anywhere,
        "Find in conversation",
        "Search the open chat; Enter and ⇧Enter walk the hits",
    ),
    row(
        ShortcutId::GlobalSearch,
        Action::GlobalSearch,
        "mod+shift+f",
        Group::Navigate,
        When::Anywhere,
        "Search all chats",
        "Every chat and message, everywhere",
    ),
    row(
        ShortcutId::Help,
        Action::Help,
        "mod+/",
        Group::Navigate,
        When::Anywhere,
        "Keyboard shortcuts",
        "This sheet",
    ),
    row(
        ShortcutId::CycleNext,
        Action::Cycle(1),
        "mod+down",
        Group::Navigate,
        When::Anywhere,
        "Next chat",
        "Step down the current filter",
    ),
    row(
        ShortcutId::CyclePrev,
        Action::Cycle(-1),
        "mod+up",
        Group::Navigate,
        When::Anywhere,
        "Previous chat",
        "Step up the current filter",
    ),
    row(
        ShortcutId::RecentNext,
        Action::Recent(1),
        "ctrl+tab",
        Group::Navigate,
        When::Anywhere,
        "Next recent chat",
        "Back to the chat you were just in",
    ),
    row(
        ShortcutId::RecentPrev,
        Action::Recent(-1),
        "ctrl+shift+tab",
        Group::Navigate,
        When::Anywhere,
        "Previous recent chat",
        "Forward again",
    ),
    row(
        ShortcutId::UnreadNext,
        Action::Unread(1),
        "alt+down",
        Group::Navigate,
        When::Anywhere,
        "Next unread",
        "Newest unread first",
    ),
    row(
        ShortcutId::UnreadPrev,
        Action::Unread(-1),
        "alt+up",
        Group::Navigate,
        When::Anywhere,
        "Previous unread",
        "Older unread",
    ),
    row(
        ShortcutId::FocusInbox,
        Action::FocusInbox,
        "mod+0",
        Group::Navigate,
        When::Anywhere,
        "Focus the inbox",
        "↑/↓ walk chats and Enter opens one; in the compact layout it also returns to the list",
    ),
    row(
        ShortcutId::ArchiveCurrent,
        Action::ArchiveCurrent,
        "mod+e",
        Group::Lists,
        When::Anywhere,
        "Archive the open chat",
        "Press again to move it back to the Inbox",
    ),
    row(
        ShortcutId::ArchiveSpace,
        Action::ToggleArchiveSpace,
        "mod+semicolon",
        Group::Lists,
        When::Anywhere,
        "Archive space",
        "Show the Archive, or return to the Inbox",
    ),
    row(
        ShortcutId::JumpUnread,
        Action::JumpUnread,
        "mod+u",
        Group::Navigate,
        When::Anywhere,
        "Jump to unread",
        "The most recent unread chat in this view",
    ),
    row(
        ShortcutId::ArchiveAllRead,
        Action::ArchiveAllRead,
        "mod+shift+e",
        Group::Lists,
        When::Anywhere,
        "Archive all read chats",
        "Pinned chats stay; only the write build sends the change",
    ),
    row(
        ShortcutId::MarkUnread,
        Action::MarkUnreadCurrent,
        "mod+shift+u",
        Group::Lists,
        When::Anywhere,
        "Mark the open chat unread",
        "It returns to the top of the unread list",
    ),
    row(
        ShortcutId::CompactBack,
        Action::CompactBack,
        "alt+left",
        Group::Lists,
        When::Anywhere,
        "Back to the inbox",
        "In the compact layout; Escape does the same",
    ),
    // ⌘1…⌘9 / Ctrl+1…9: the help sheet folds these nine rows into one.
    row(
        ShortcutId::Chat1,
        Action::ChatAt(1),
        "mod+1",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter (networks have their own chips, not chords)",
    ),
    row(
        ShortcutId::Chat2,
        Action::ChatAt(2),
        "mod+2",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat3,
        Action::ChatAt(3),
        "mod+3",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat4,
        Action::ChatAt(4),
        "mod+4",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat5,
        Action::ChatAt(5),
        "mod+5",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat6,
        Action::ChatAt(6),
        "mod+6",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat7,
        Action::ChatAt(7),
        "mod+7",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat8,
        Action::ChatAt(8),
        "mod+8",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    row(
        ShortcutId::Chat9,
        Action::ChatAt(9),
        "mod+9",
        Group::Navigate,
        When::Anywhere,
        "Jump to a chat",
        "The Nth chat in the current filter",
    ),
    // -- the timeline ----------------------------------------------------------
    row(
        ShortcutId::PageUp,
        Action::PageUp,
        "pageup",
        Group::Timeline,
        When::Timeline,
        "Older messages",
        "One screen up",
    ),
    row(
        ShortcutId::PageDown,
        Action::PageDown,
        "pagedown",
        Group::Timeline,
        When::Timeline,
        "Newer messages",
        "One screen down",
    ),
    row(
        ShortcutId::Top,
        Action::Top,
        "home",
        Group::Timeline,
        When::Timeline,
        "Oldest loaded message",
        "The top of the loaded page",
    ),
    row(
        ShortcutId::Bottom,
        Action::Bottom,
        "end",
        Group::Timeline,
        When::Timeline,
        "Newest message",
        "The end of the conversation",
    ),
    row(
        ShortcutId::SelectPrev,
        Action::SelectMessage(-1),
        "mod+shift+up",
        Group::Timeline,
        When::Anywhere,
        "Previous message",
        "Selects the message above and shows its actions; the bar marks it",
    ),
    row(
        ShortcutId::SelectNext,
        Action::SelectMessage(1),
        "mod+shift+down",
        Group::Timeline,
        When::Anywhere,
        "Next message",
        "Selects the message below; with nothing selected, the newest",
    ),
    row(
        ShortcutId::MessageActions,
        Action::MessageActions,
        "mod+shift+m",
        Group::Timeline,
        When::Anywhere,
        "Message actions",
        "The selected message's menu: react, reply, copy, open media, source",
    ),
    row(
        ShortcutId::ReplyLast,
        Action::ReplyLast,
        "mod+shift+r",
        Group::Timeline,
        When::Anywhere,
        "Reply to the selected message",
        "The newest message when nothing is selected",
    ),
    row(
        ShortcutId::CopySelected,
        Action::CopySelected,
        "mod+shift+c",
        Group::Timeline,
        When::Anywhere,
        "Copy the selected message",
        "Its text, not the draft",
    ),
    row(
        ShortcutId::OpenMedia,
        Action::OpenSelectedMedia,
        "mod+shift+o",
        Group::Timeline,
        When::Anywhere,
        "Open the selected message's media",
        "The lightbox for a picture or clip; a voice note plays; a file saves",
    ),
    row(
        ShortcutId::SaveSelected,
        Action::SaveSelected,
        "mod+shift+s",
        Group::Timeline,
        When::Anywhere,
        "Save the selected message's file",
        "A file attachment or a voice note's audio, into Downloads",
    ),
    row(
        ShortcutId::OpenLink,
        Action::OpenSelectedLink,
        "mod+shift+h",
        Group::Timeline,
        When::Anywhere,
        "Open the selected message's link",
        "The first URL in the message",
    ),
    row(
        ShortcutId::Newer,
        Action::Newer,
        "mod+shift+n",
        Group::Timeline,
        When::Anywhere,
        "Newer messages",
        "In a search context window, page toward the newest messages (the banner's Newer button does the same)",
    ),
    // -- the message field's own chords (never claimed) ------------------------
    row(
        ShortcutId::FieldSend,
        Action::Field,
        "enter",
        Group::Messages,
        When::Field,
        "Send",
        "Enter sends; Shift+Enter breaks the line",
    ),
    row(
        ShortcutId::FieldNewline,
        Action::Field,
        "shift+enter",
        Group::Messages,
        When::Field,
        "New line",
        "Without sending",
    ),
    row(
        ShortcutId::FieldUndo,
        Action::Field,
        "mod+z, mod+shift+z",
        Group::Messages,
        When::Field,
        "Undo / redo",
        "The field's own history",
    ),
    row(
        ShortcutId::FieldSelectAll,
        Action::Field,
        "mod+a",
        Group::Messages,
        When::Field,
        "Select all",
        "The draft, not the inbox",
    ),
    row(
        ShortcutId::FieldClipboard,
        Action::Field,
        "mod+c, mod+x, mod+v",
        Group::Messages,
        When::Field,
        "Copy / cut / paste",
        "The selected draft text",
    ),
    // -- the window ------------------------------------------------------------
    row(
        ShortcutId::ToggleTheme,
        Action::ToggleTheme,
        "mod+shift+t",
        Group::Window,
        When::Anywhere,
        "Light / dark theme",
        "Flips the palette; Settings → Appearance keeps System and the accent",
    ),
    row(
        ShortcutId::Settings,
        Action::Settings,
        "mod+comma",
        Group::Window,
        When::Anywhere,
        "Accounts and settings",
        "The accounts surface",
    ),
    row(
        ShortcutId::CloseWindow,
        Action::CloseWindow,
        "mod+w",
        Group::Window,
        When::Anywhere,
        "Close the window",
        "",
    ),
    row(
        ShortcutId::Quit,
        Action::Quit,
        "mod+q",
        Group::Window,
        When::Anywhere,
        "Quit",
        "",
    ),
];

/// Why a remap was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemapError {
    /// The literal is not one bindable chord ("mod+shift+", "s", "mod+a, mod+b").
    Invalid,
    /// Another row that can be active at the same time already uses it.
    Conflict(&'static str),
}

impl std::fmt::Display for RemapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemapError::Invalid => {
                f.write_str("That is not one chord — hold Ctrl/⌘ or Alt and press a key")
            }
            RemapError::Conflict(title) => write!(f, "Already used by \u{201c}{title}\u{201d}"),
        }
    }
}

/// The user's remaps: row ids to the one chord that row now listens for.
///
/// [`ROWS`] stays the defaults; this is the overlay the settings store keeps.
/// Everything that reads a chord — dispatch, the help sheet, the search row's
/// chip — asks this first, so there is still one effective table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    /// Canonical literal per row, in id order. Absent means the row's default.
    remapped: BTreeMap<ShortcutId, String>,
}

impl Keymap {
    /// The user's chord for `row`, or `None` for the table's default.
    pub fn override_for(&self, row: &Shortcut) -> Option<&str> {
        self.remapped.get(&row.id).map(String::as_str)
    }

    /// The chord `row` listens for now, parsed. `None` only if the table's own
    /// literal does not parse (a test asserts that never happens).
    pub fn keys(&self, row: &Shortcut) -> Option<Keybind> {
        match self.override_for(row) {
            Some(literal) => literal.parse::<Keybind>().ok(),
            None => row.keys.parse::<Keybind>().ok(),
        }
    }

    /// Whether `id` has been remapped away from its default.
    pub fn is_remapped(&self, id: ShortcutId) -> bool {
        self.remapped.contains_key(&id)
    }

    /// How many rows the user has remapped.
    pub fn len(&self) -> usize {
        self.remapped.len()
    }

    pub fn is_empty(&self) -> bool {
        self.remapped.is_empty()
    }

    /// Bind `id` to `literal`. The chord must be exactly one bindable chord; a
    /// second chord is not offered (the sheet shows one box per action).
    ///
    /// Rebinding a row to the chord it already has (its default, or the same
    /// keys in another spelling) clears the override instead of storing a
    /// no-op remap.
    pub fn set(&mut self, id: ShortcutId, literal: &str) -> bool {
        let Some(canonical) = bindable(literal) else {
            return false;
        };
        if let (Some(row), Ok(candidate)) = (id.row(), canonical.parse::<Chord>())
            && let Ok(default) = row.keys.parse::<Keybind>()
            && default
                .chords_on(KeyPlatform::current())
                .iter()
                .any(|chord| chord.same_keys(&candidate, KeyPlatform::current()))
        {
            self.remapped.remove(&id);
            return true;
        }
        self.remapped.insert(id, canonical);
        true
    }

    /// Put `id` back on its default.
    pub fn reset(&mut self, id: ShortcutId) {
        self.remapped.remove(&id);
    }

    /// Put every row back on its default.
    pub fn reset_all(&mut self) {
        self.remapped.clear();
    }

    /// The stored form: ids and canonical literals, in id order.
    pub fn stored(&self) -> Vec<(ShortcutId, String)> {
        self.remapped
            .iter()
            .map(|(id, keys)| (*id, keys.clone()))
            .collect()
    }

    /// Read a stored file's entries. Unknown ids, unknown chords and a chord
    /// with no modifier are dropped with a log line — one bad entry must not
    /// reset a whole store, and a bare letter remap would break typing.
    pub fn from_stored(entries: impl IntoIterator<Item = (String, String)>) -> Keymap {
        let mut keymap = Keymap::default();
        for (id, literal) in entries {
            let Some(id) = ShortcutId::parse(&id) else {
                tracing::debug!("shortcuts: ignoring an unknown stored id {id:?}");
                continue;
            };
            if id.row().is_none() {
                tracing::debug!("shortcuts: ignoring a stored id with no row {id:?}");
                continue;
            }
            if !keymap.set(id, &literal) {
                tracing::debug!(
                    "shortcuts: ignoring an unbindable stored chord {literal:?} for {id:?}"
                );
            }
        }
        keymap
    }

    /// The chords `row` listens for, in `platform`'s spelling.
    pub fn labels(&self, row: &Shortcut, platform: KeyPlatform) -> Vec<String> {
        match self.keys(row) {
            Some(keys) => keys
                .chords_on(platform)
                .iter()
                .map(|chord| chord.label_on(platform))
                .collect(),
            None => Vec::new(),
        }
    }

    /// One row's chord list, joined for a chip or a tooltip ("Ctrl+K").
    pub fn summary(&self, id: ShortcutId, platform: KeyPlatform) -> String {
        let Some(row) = id.row() else {
            return String::new();
        };
        self.labels(row, platform).join(" / ")
    }
}

/// The canonical literal for a bindable chord, or `None`.
///
/// A remap is one chord, and it must use a modifier: a bare `s` would be typing.
/// A function key is the exception (F5 is not a character). The primary
/// modifier is written `mod`, so a file made on Linux reads as ⌘ on macOS.
pub fn bindable(literal: &str) -> Option<String> {
    if literal.contains(',') {
        return None;
    }
    let chord = literal.trim().parse::<Chord>().ok()?;
    let has_modifier = chord.has(ChordMod::Primary)
        || chord.has(ChordMod::Ctrl)
        || chord.has(ChordMod::Alt)
        || chord.has(ChordMod::Super);
    if !has_modifier && !matches!(chord.key(), ChordKey::Function(_)) {
        return None;
    }
    Some(chord.to_string())
}

/// The row that already owns `candidate` in a state `id` can also be in, if any.
///
/// Two rows may share a chord only where they cannot both apply: the scoped
/// rows ([`When::Switcher`], [`When::NewChat`], [`When::Forward`], [`When::Layer`],
/// [`When::Timeline`]). An `Anywhere` row applies in every state, and the
/// existing table test (`no_chord_is_bound_twice_where_both_rows_apply`) also
/// refuses two `Layer` rows, so a remap obeys the same rule instead of
/// inventing a looser one. The field's own rows are refused outright: the app's
/// chords win over the editor, so a remap onto Ctrl+C would take copy away from
/// the draft. Checks both platform mappings, because a stored file is shared.
pub fn conflict(keymap: &Keymap, id: ShortcutId, candidate: &Keybind) -> Option<&'static Shortcut> {
    for row in ROWS {
        if row.id == id {
            continue;
        }
        let Some(keys) = keymap.keys(row) else {
            continue;
        };
        let shared = [KeyPlatform::Linux, KeyPlatform::Mac]
            .iter()
            .any(|platform| {
                candidate.chords_on(*platform).iter().any(|chord| {
                    keys.chords_on(*platform)
                        .iter()
                        .any(|other| other.same_keys(chord, *platform))
                })
            });
        if !shared {
            continue;
        }
        // The field's own chords are never claimed *by the table*, but the
        // app's chords run before the editor: a remap onto Ctrl+C would take
        // copy away from the draft. Refuse those too.
        if row.when == When::Field {
            return Some(row);
        }
        let compatible = row.when != When::Anywhere
            && matches!(id.row().map(|r| r.when), Some(when) if when != When::Anywhere)
            && !(row.when == When::Layer && id.row().map(|r| r.when) == Some(When::Layer));
        if !compatible {
            return Some(row);
        }
    }
    None
}

/// The chord `e` is, in the table's literal syntax, or `None` when it is not
/// something the shortcuts page accepts: a modifier-only press, a bare letter,
/// or a key with no chord name.
pub fn chord_literal(e: &KeyEvent, platform: KeyPlatform) -> Option<String> {
    if matches!(e.key, Key::Modifier { .. }) {
        return None;
    }
    let key = match &e.key {
        Key::Command(c) => ChordKey::Char(*c),
        Key::Enter => ChordKey::Enter,
        Key::Tab => ChordKey::Tab,
        Key::Escape => ChordKey::Escape,
        Key::Backspace => ChordKey::Backspace,
        Key::Delete => ChordKey::Delete,
        Key::Insert => ChordKey::Insert,
        Key::Home => ChordKey::Home,
        Key::End => ChordKey::End,
        Key::PageUp => ChordKey::PageUp,
        Key::PageDown => ChordKey::PageDown,
        Key::Left => ChordKey::Left,
        Key::Right => ChordKey::Right,
        Key::Up => ChordKey::Up,
        Key::Down => ChordKey::Down,
        Key::Function(n) => ChordKey::Function(*n),
        Key::ContextMenu => ChordKey::ContextMenu,
        Key::PrintScreen => ChordKey::PrintScreen,
        Key::ScrollLock => ChordKey::ScrollLock,
        Key::Pause => ChordKey::Pause,
        _ => return None,
    };
    let mut chord = Chord::new(key);
    // Off macOS Ctrl *is* the primary, so a captured Ctrl chord is written
    // `mod` (and reads as ⌘ on macOS). `ctrl` is the literal Control key, which
    // only exists as a separate modifier on macOS.
    if e.mods.cmd {
        chord = chord.with(ChordMod::Primary);
    }
    if platform == KeyPlatform::Mac && e.mods.ctrl {
        chord = chord.with(ChordMod::Ctrl);
    }
    if e.mods.alt {
        chord = chord.with(ChordMod::Alt);
    }
    if e.mods.shift {
        chord = chord.with(ChordMod::Shift);
    }
    if e.mods.logo {
        chord = chord.with(ChordMod::Super);
    }
    bindable(&chord.to_string())
}

/// One key press while the settings page is capturing a new chord. Escape
/// cancels; a bindable chord is applied (or refused with the conflict named);
/// everything else is swallowed so a half-pressed chord cannot act on the app
/// behind the sheet. Returns whether the key was consumed.
pub fn capture(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(id) = s.settings.capture.filter(|_| s.settings.open) else {
        return false;
    };
    let platform = KeyPlatform::current();
    if e.key == Key::Escape && !e.mods.cmd && !e.mods.alt && !e.mods.ctrl {
        s.update(
            AppMsg::Settings(crate::settings::SettingsMsg::Capture(None)),
            tx,
        );
        return true;
    }
    match chord_literal(e, platform) {
        Some(literal) => s.update(
            AppMsg::Settings(crate::settings::SettingsMsg::Remap { id, keys: literal }),
            tx,
        ),
        None if matches!(e.key, Key::Modifier { .. }) => {}
        None => s.update(
            AppMsg::Settings(crate::settings::SettingsMsg::CaptureError(
                "That is not one chord — hold Ctrl/⌘ or Alt and press a key".into(),
            )),
            tx,
        ),
    }
    true
}

/// A row with its chords parsed. Two copies of the table would drift; this keeps the
/// literal in [`ROWS]] and the `Keybind` that matches events in one place.
pub struct Binding {
    pub row: &'static Shortcut,
    pub keys: Keybind,
}

fn bindings() -> &'static [Binding] {
    static PARSED: OnceLock<Vec<Binding>> = OnceLock::new();
    PARSED.get_or_init(|| {
        ROWS.iter()
            .filter_map(|row| {
                row.keys
                    .parse::<Keybind>()
                    .ok()
                    .map(|keys| Binding { row, keys })
            })
            .collect()
    })
}

/// The rows whose `keys` literal does not parse. Empty in every green run;
/// `tests/keys_shortcuts.rs` asserts it, so a typo fails instead of going dead.
pub fn unparsed() -> Vec<&'static str> {
    ROWS.iter()
        .filter(|row| row.keys.parse::<Keybind>().is_err())
        .map(|row| row.keys)
        .collect()
}

/// Every parsed row, in table order.
pub fn bindings_all() -> &'static [Binding] {
    bindings()
}

/// One dismissible layer, in paint order: the last entry of [`layers`] is the
/// topmost, so Escape pops exactly that one. The order mirrors the order the
/// root view mounts its overlays ([`crate::view::view`]); a new overlay belongs in
/// both places, or the key would close something the eye cannot see.
///
/// P6's lightbox is a layer of its own ([`Layer::Lightbox`]): the overlay's own
/// key handler closes it while it has focus, and this table is the fallback that
/// makes Escape work from anywhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// The compact layout's chat page covering the inbox (Alt+Left/Escape go
    /// back). Bottom of the stack: a sheet or the composer's reply bar closes
    /// first, exactly as it would over the wide shell.
    CompactChat,
    /// A live search context window (booplet-38b): the SDK's `/context` view
    /// around a months-old hit, read-only. Escape returns to the live tail
    /// ([`crate::app::AppMsg::BackToLatest`]), and like the compact chat page it
    /// is the conversation rather than an overlay, so it does not swallow the
    /// app's global chords.
    Context,
    /// Reply/edit mode (the composer's bar).
    ComposerMode,
    /// The `:shortcode:` completion popup.
    Completion,
    /// The `@` mention popup.
    Mention,
    /// The attachments menu.
    AttachMenu,
    /// The emoji picker.
    Picker,
    /// A message's context menu.
    MessageMenu,
    /// An inbox row's context menu (booplet-x0u).
    RowMenu,
    /// The reaction picker above a bubble.
    ReactionPicker,
    /// The "who reacted" list above a chip.
    Reactors,
    /// The in-chat find bar (P11).
    Find,
    /// The chat info panel or sheet (P11).
    Info,
    /// The global search layer (P11).
    GlobalSearch,
    /// The quick switcher.
    Switcher,
    /// The new-chat dialog (booplet-k6o).
    NewChat,
    /// The forward picker (booplet-njt).
    Forward,
    /// The lightbox (P6).
    Lightbox,
    /// The settings surface (P5).
    Settings,
    /// The accounts surface and its add-account sheet (P4).
    Wizard,
    /// The message source sheet, above every surface it can be opened from.
    Source,
    /// The keyboard shortcut sheet, which mounts above everything else.
    Help,
}

impl Layer {
    /// The layer's name, for tests and trace readers.
    pub fn name(self) -> &'static str {
        match self {
            Layer::CompactChat => "compact chat",
            Layer::Context => "search context window",
            Layer::ComposerMode => "reply/edit",
            Layer::Completion => "shortcode completion",
            Layer::Mention => "mention picker",
            Layer::AttachMenu => "attachments menu",
            Layer::Picker => "emoji picker",
            Layer::MessageMenu => "message menu",
            Layer::RowMenu => "chat menu",
            Layer::ReactionPicker => "reaction picker",
            Layer::Reactors => "who reacted",
            Layer::Find => "find bar",
            Layer::Info => "chat info",
            Layer::GlobalSearch => "global search",
            Layer::Switcher => "switcher",
            Layer::NewChat => "new chat",
            Layer::Forward => "forward",
            Layer::Lightbox => "lightbox",
            Layer::Settings => "settings",
            Layer::Wizard => "accounts/wizard",
            Layer::Source => "message source",
            Layer::Help => "shortcut sheet",
        }
    }
}

/// Every open layer, bottom to top: the stack the root view paints and Escape
/// pops. Exposed so a package that adds an overlay can assert its place in the
/// order (P6's lightbox is `Layer::Lightbox`) instead of growing a second list.
pub fn layers(s: &AppState) -> Vec<Layer> {
    let mut open = Vec::new();
    // Bottom to top, matching `view::view`'s mount order.
    if s.compact_back_available() {
        open.push(Layer::CompactChat);
    }
    // A live context window is the conversation itself, above the compact page
    // (Escape returns to the live tail first, then leaves the compact chat).
    if s.context_hit.is_some() {
        open.push(Layer::Context);
    }
    if s.mode.is_some() {
        open.push(Layer::ComposerMode);
    }
    if s.completion.open {
        open.push(Layer::Completion);
    }
    if s.mention.open {
        open.push(Layer::Mention);
    }
    if s.attach_menu {
        open.push(Layer::AttachMenu);
    }
    if s.picker.open {
        open.push(Layer::Picker);
    }
    if s.menus.message.is_some() {
        open.push(Layer::MessageMenu);
    }
    // A menu whose row left the list is not a layer: Escape must not stop on
    // something the view cannot mount.
    if s.row_menu
        .as_deref()
        .is_some_and(|id| s.chats.iter().any(|c| c.id == id))
    {
        open.push(Layer::RowMenu);
    }
    if s.menus.picker.is_some() {
        open.push(Layer::ReactionPicker);
    }
    if s.menus.reactors.is_some() {
        open.push(Layer::Reactors);
    }
    if s.search.find {
        open.push(Layer::Find);
    }
    if s.info_open {
        open.push(Layer::Info);
    }
    if s.search.open {
        open.push(Layer::GlobalSearch);
    }
    if s.switcher_open {
        open.push(Layer::Switcher);
    }
    if s.new_chat.open {
        open.push(Layer::NewChat);
    }
    if s.forward.open {
        open.push(Layer::Forward);
    }
    if s.lightbox.is_some() {
        open.push(Layer::Lightbox);
    }
    if s.settings.open {
        open.push(Layer::Settings);
    }
    if s.wizard.any_layer() {
        open.push(Layer::Wizard);
    }
    if s.menus.source.is_some() {
        open.push(Layer::Source);
    }
    if s.help {
        open.push(Layer::Help);
    }
    open
}

/// The topmost open layer, if any.
pub fn top_layer(s: &AppState) -> Option<Layer> {
    layers(s).last().copied()
}

/// Whether a layer is open: anything that owns Escape and the arrows.
pub fn layer_open(s: &AppState) -> bool {
    top_layer(s).is_some()
}

fn applies(when: When, s: &AppState) -> bool {
    match when {
        When::Anywhere => true,
        When::Switcher => s.switcher_open,
        When::NewChat => s.new_chat.open,
        When::Forward => s.forward.open,
        When::Layer => layer_open(s),
        When::Timeline => !s.composer.focused && !blocking_layer(s),
        When::Field => false,
    }
}

/// Whether a layer above the compact page owns the keyboard. The compact chat
/// page is itself a layer (Escape/Alt+Left pop it), but it must not swallow the
/// app's global chords: archive, cycle and focus all work while reading a chat.
/// A live context window is the same kind of layer — the conversation, not a
/// modal — so its chords keep working too.
fn blocking_layer(s: &AppState) -> bool {
    top_layer(s).is_some_and(|layer| !matches!(layer, Layer::CompactChat | Layer::Context))
}

/// The action `e` asks for in `s`, resolved with `platform`'s modifier conventions
/// (the running platform in the app; both in the tests).
///
/// `None` means the app leaves the key alone — the message field's own chords, and
/// Escape with nothing open.
pub fn action_for_on(e: &KeyEvent, s: &AppState, platform: KeyPlatform) -> Option<Action> {
    // The table, with the user's remaps overlaid: a remapped chord is the only
    // one that row listens for (booplet-x0u.6).
    for row in ROWS {
        if !applies(row.when, s) {
            continue;
        }
        // While a layer owns the keyboard, ⌘↑/⌘↓ must not switch the chat behind it.
        if blocking_layer(s)
            && matches!(
                row.action,
                Action::Cycle(_)
                    | Action::Recent(_)
                    | Action::Unread(_)
                    | Action::ChatAt(_)
                    | Action::ArchiveCurrent
                    | Action::ArchiveAllRead
                    | Action::JumpUnread
                    | Action::MarkUnreadCurrent
                    | Action::SelectMessage(_)
                    | Action::MessageActions
                    | Action::ReplyLast
                    | Action::CopySelected
                    | Action::OpenSelectedMedia
                    | Action::SaveSelected
                    | Action::OpenSelectedLink
                    | Action::ToggleArchiveSpace
                    | Action::FocusInbox
                    | Action::CompactBack
            )
        {
            continue;
        }
        if s.settings
            .shortcuts
            .keys(row)
            .is_some_and(|keys| keys.matches_on(e, platform))
        {
            return Some(row.action);
        }
    }
    None
}

/// [`action_for_on`] for the running platform.
pub fn action_for(e: &KeyEvent, s: &AppState) -> Option<Action> {
    action_for_on(e, s, KeyPlatform::current())
}

/// Claim a key event for the app. `false` leaves it to the focused editor (or to
/// Rune's own navigation), which is what keeps Ctrl+Z and Shift+Enter the field's.
pub fn dispatch(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    match action_for(e, s) {
        Some(action) => apply(s, action, tx),
        None => false,
    }
}

/// The seam for a text field: chords the app must win even while the editor has
/// focus. Rune routes a focused field's keys to the editor before `on_key`, and a
/// multi-line editor takes ⌘↑/⌘↓ (line start/end) and ⌥↑/⌥↓ (line up/down) for
/// itself. `composer::input_key` calls this first and returns its answer, so the
/// table — not the editor — decides those chords. It is [`dispatch`] because the
/// field's own rows ([`When::Field`]) already resolve to `None`: Ctrl+Z/A/C/V,
/// Shift+Enter, Tab and typing return `false` and stay in the draft.
pub fn on_input_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    dispatch(s, e, tx)
}

/// Apply an action. Returns whether it did anything (Escape with nothing to close,
/// or a jump past the end of the list, changes nothing and returns false so the key
/// stays unclaimed).
pub fn apply(s: &mut AppState, action: Action, tx: &mut Tx) -> bool {
    match action {
        Action::Switch => {
            if s.switcher_open {
                s.update(AppMsg::CloseSwitcher, tx);
            } else {
                s.update(AppMsg::OpenSwitcher, tx);
            }
            true
        }
        Action::FindInChat => {
            // ⌘F always means "the bar in this conversation", even when the
            // global layer is up: that layer's own "This chat" is the inverse.
            s.update(
                AppMsg::Search(crate::search_state::SearchMsg::FindInChat),
                tx,
            );
            true
        }
        Action::GlobalSearch => {
            s.update(AppMsg::Search(crate::search_state::SearchMsg::Open), tx);
            true
        }
        Action::Help => {
            let open = !s.help;
            s.update(AppMsg::Help(open), tx);
            true
        }
        Action::Cycle(step) => {
            s.update(AppMsg::Cycle(step), tx);
            true
        }
        Action::Recent(step) => {
            s.update(AppMsg::CycleRecent(step), tx);
            true
        }
        Action::Unread(step) => {
            s.update(AppMsg::CycleUnread(step), tx);
            true
        }
        Action::ChatAt(n) => {
            let id = s.visible_ids().get(n.saturating_sub(1)).cloned();
            match id {
                Some(id) => {
                    s.update(AppMsg::Select(id), tx);
                    true
                }
                // Fewer chats than that number: the key says nothing.
                None => false,
            }
        }
        Action::ArchiveCurrent => {
            if s.selected_chat().is_none() {
                return false;
            }
            s.update(AppMsg::ArchiveCurrent, tx);
            true
        }
        Action::ArchiveAllRead => {
            s.update(AppMsg::ArchiveAllRead, tx);
            true
        }
        Action::JumpUnread => {
            s.update(AppMsg::JumpUnread, tx);
            true
        }
        Action::MarkUnreadCurrent => {
            if s.selected_chat().is_none() {
                return false;
            }
            s.update(AppMsg::MarkUnreadCurrent, tx);
            true
        }
        Action::ToggleArchiveSpace => {
            s.update(AppMsg::ToggleArchiveSpace, tx);
            true
        }
        Action::FocusInbox => {
            s.update(AppMsg::FocusInbox, tx);
            true
        }
        Action::CompactBack => {
            if !s.compact_back_available() {
                return false;
            }
            s.update(AppMsg::CompactBack, tx);
            true
        }
        Action::ToggleTheme => {
            use crate::settings::Appearance;
            let next = if s.settings.appearance == Appearance::Dark {
                Appearance::Light
            } else {
                Appearance::Dark
            };
            s.update(
                AppMsg::Settings(crate::settings::SettingsMsg::Appearance(next)),
                tx,
            );
            true
        }
        Action::Settings => {
            // The settings surface owns the account list now; P4's accounts
            // surface is its Accounts section (one screen deeper). Ctrl+, goes
            // here and nowhere else, so the binding and the help row agree.
            s.update(AppMsg::Settings(crate::settings::SettingsMsg::Open), tx);
            true
        }
        Action::CloseWindow => {
            tx.close_window();
            true
        }
        Action::Quit => {
            tx.quit();
            true
        }
        Action::SwitcherMove(step) => {
            s.update(AppMsg::SwitcherMove(step), tx);
            true
        }
        Action::SwitcherAccept => {
            s.update(AppMsg::SwitcherAccept, tx);
            true
        }
        Action::NewChatMove(step) => {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Move(step)), tx);
            true
        }
        Action::NewChatAccept => {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Accept), tx);
            true
        }
        Action::ForwardMove(step) => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::Move(step)), tx);
            true
        }
        Action::ForwardAccept => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::Accept), tx);
            true
        }
        Action::ForwardAcceptAll => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::AcceptAll), tx);
            true
        }
        Action::CloseLayer => close_layer(s, tx),
        Action::MessageMenu => {
            let id = s
                .actions_msg
                .clone()
                .or_else(|| s.timeline.last().map(|m| m.id.clone()));
            match id {
                Some(id) => {
                    s.update(AppMsg::MessageMenu(Some(id)), tx);
                    true
                }
                None => false,
            }
        }
        Action::SelectMessage(step) => {
            s.update(AppMsg::SelectMessage(step), tx);
            true
        }
        Action::MessageActions => {
            s.update(AppMsg::MessageActions, tx);
            true
        }
        Action::ReplyLast => {
            s.update(AppMsg::ReplyLast, tx);
            true
        }
        Action::CopySelected => {
            s.update(AppMsg::CopySelected, tx);
            true
        }
        Action::OpenSelectedMedia => {
            s.update(AppMsg::OpenSelectedMedia, tx);
            true
        }
        Action::SaveSelected => {
            s.update(AppMsg::SaveSelected, tx);
            true
        }
        Action::OpenSelectedLink => {
            s.update(AppMsg::OpenSelectedLink, tx);
            true
        }
        Action::Newer => {
            // Only a live context window has a forward page; everywhere else
            // the key says nothing and stays unclaimed.
            if s.context_hit.is_none() {
                return false;
            }
            s.update(AppMsg::LoadNewer, tx);
            true
        }
        Action::PageUp => {
            tx.scroll_page(crate::keys::TimelineKey::new(&s.selected).as_str(), -1);
            true
        }
        Action::PageDown => {
            tx.scroll_page(crate::keys::TimelineKey::new(&s.selected).as_str(), 1);
            true
        }
        Action::Top => {
            tx.scroll_to_y(crate::keys::TimelineKey::new(&s.selected).as_str(), 0.0);
            true
        }
        Action::Bottom => {
            tx.scroll_to_bottom(crate::keys::TimelineKey::new(&s.selected).as_str());
            true
        }
        Action::Field => false,
    }
}

/// Escape, one layer per press, topmost first. [`layers`] is the order; this
/// function is the only place that knows what closing each one means. Each arm
/// mutates state the view mounts, so a press can never close two things — the
/// GTK probe's P1-1/P2-2 bug was Escape reaching the window behind the wizard.
fn close_layer(s: &mut AppState, tx: &mut Tx) -> bool {
    match top_layer(s) {
        None => false,
        Some(Layer::CompactChat) => {
            s.update(AppMsg::CompactBack, tx);
            true
        }
        Some(Layer::Context) => {
            s.update(AppMsg::BackToLatest, tx);
            true
        }
        Some(Layer::ComposerMode) => {
            s.update(AppMsg::CancelMode, tx);
            true
        }
        Some(Layer::Completion) => {
            s.update(AppMsg::CompletionClose, tx);
            true
        }
        Some(Layer::Mention) => {
            s.update(AppMsg::MentionClose, tx);
            true
        }
        Some(Layer::AttachMenu) => {
            // The message the field itself uses, so the menu dismisses one way.
            s.update(AppMsg::ToggleAttach, tx);
            true
        }
        Some(Layer::Picker) => {
            s.update(AppMsg::PickerClose, tx);
            true
        }
        Some(Layer::MessageMenu) => {
            s.update(AppMsg::MessageMenu(None), tx);
            true
        }
        Some(Layer::RowMenu) => {
            s.update(AppMsg::RowMenu(None), tx);
            true
        }
        Some(Layer::ReactionPicker) => {
            s.update(AppMsg::ReactionPicker(None), tx);
            true
        }
        Some(Layer::Reactors) => {
            s.update(AppMsg::CloseReactors, tx);
            true
        }
        Some(Layer::Find) | Some(Layer::GlobalSearch) => {
            s.update(AppMsg::Search(crate::search_state::SearchMsg::Close), tx);
            true
        }
        Some(Layer::Info) => {
            s.update(AppMsg::Info(crate::info_panel::InfoMsg::Close), tx);
            true
        }
        Some(Layer::Switcher) => {
            s.update(AppMsg::CloseSwitcher, tx);
            true
        }
        Some(Layer::NewChat) => {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Close), tx);
            true
        }
        Some(Layer::Forward) => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::Close), tx);
            true
        }
        Some(Layer::Lightbox) => {
            s.update(AppMsg::CloseLightbox, tx);
            true
        }
        Some(Layer::Settings) => {
            // `SettingsMsg::Close` also clears an armed delete, which a bare
            // `open = false` would leave behind for the next visit.
            s.update(AppMsg::Settings(crate::settings::SettingsMsg::Close), tx);
            true
        }
        Some(Layer::Wizard) => {
            s.update(AppMsg::Wizard(crate::wizard::WizardMsg::Escape), tx);
            true
        }
        Some(Layer::Source) => {
            s.update(AppMsg::ShowSource(None), tx);
            true
        }
        Some(Layer::Help) => {
            s.update(AppMsg::Help(false), tx);
            true
        }
    }
}

// ---------------------------------------------------------------------------
// The help sheet's view of the same table
// ---------------------------------------------------------------------------

/// One line of the help sheet: what it does, the detail under it, and the chords
/// that do it in this platform's spelling.
#[derive(Clone)]
pub struct HelpRow {
    pub title: &'static str,
    pub detail: &'static str,
    /// One label per chord ("Ctrl+K", "Ctrl+F"). `⌘1…⌘9` is one label.
    pub keys: Vec<String>,
}

/// The sheet's sections for `platform`, derived from [`ROWS`] with the user's
/// remaps overlaid — the table is the only place a binding is written, so the
/// sheet cannot drift from the keys (booplet-x0u.6).
pub fn help_rows(keymap: &Keymap, platform: KeyPlatform) -> Vec<(Group, Vec<HelpRow>)> {
    let mut out: Vec<(Group, Vec<HelpRow>)> = Vec::new();
    for row in ROWS {
        if let Action::ChatAt(n) = row.action {
            // ⌘1…⌘9 collapses to one line: nine identical titles are noise.
            if n == 1 {
                let first = first_label(keymap, row, platform).unwrap_or_default();
                let last = ROWS
                    .iter()
                    .rfind(|r| matches!(r.action, Action::ChatAt(_)))
                    .and_then(|r| first_label(keymap, r, platform))
                    .unwrap_or_default();
                push_row(
                    &mut out,
                    row.group,
                    HelpRow {
                        title: row.title,
                        detail: row.detail,
                        keys: vec![format!("{first}…{last}")],
                    },
                );
            }
            continue;
        }
        let keys = keymap.labels(row, platform);
        if keys.is_empty() {
            continue;
        }
        push_row(
            &mut out,
            row.group,
            HelpRow {
                title: row.title,
                detail: row.detail,
                keys,
            },
        );
    }
    out
}

fn push_row(out: &mut Vec<(Group, Vec<HelpRow>)>, group: Group, row: HelpRow) {
    if let Some((_, rows)) = out.iter_mut().find(|(g, _)| *g == group) {
        rows.push(row);
        return;
    }
    out.push((group, vec![row]));
}

fn first_label(keymap: &Keymap, row: &Shortcut, platform: KeyPlatform) -> Option<String> {
    keymap.labels(row, platform).into_iter().next()
}

/// The platform's name for the sheet's header ("macOS" / "Linux").
pub fn platform_name(platform: KeyPlatform) -> &'static str {
    match platform {
        KeyPlatform::Mac => "macOS",
        KeyPlatform::Windows => "Windows",
        KeyPlatform::Linux => "Linux",
    }
}

/// The modifier the sheet's header names: ⌘ on macOS, Ctrl elsewhere.
pub fn primary_name(platform: KeyPlatform) -> &'static str {
    match platform {
        KeyPlatform::Mac => "⌘",
        _ => "Ctrl",
    }
}

/// The key event a chord arrives as on `platform`. Modifiers are the ones that
/// platform reports: ⌘ is `cmd + logo` on macOS and Ctrl is `cmd + ctrl` on Linux,
/// exactly as a window delivers them.
pub fn event_for_chord(chord: Chord, platform: KeyPlatform) -> KeyEvent {
    let mut mods = Mods::default();
    for m in chord.mods_on(platform) {
        match m {
            // A bare `cmd` is Rune's own spelling for "this platform's primary
            // modifier" (`Mods`: "a `Mods` with `cmd` and neither key holds
            // `platform`'s primary"). Spelling it out — `cmd + logo` for ⌘,
            // `cmd + ctrl` for Ctrl — would be resolved against *this* build's
            // keyboard, so a Linux test host could not press the macOS form. The
            // modifiers a platform actually reports are asserted by name in
            // `the_platforms_do_not_share_a_command_modifier`.
            ChordMod::Primary => mods.cmd = true,
            ChordMod::Ctrl if platform == KeyPlatform::Mac => mods.ctrl = true,
            ChordMod::Ctrl => {
                mods.cmd = true;
                mods.ctrl = true;
            }
            ChordMod::Alt => mods.alt = true,
            ChordMod::Shift => mods.shift = true,
            ChordMod::Super => mods.logo = true,
        }
    }
    let key = match chord.key() {
        ChordKey::Char(c) => Key::Command(c),
        ChordKey::Enter => Key::Enter,
        ChordKey::Tab => Key::Tab,
        ChordKey::Escape => Key::Escape,
        ChordKey::Backspace => Key::Backspace,
        ChordKey::Delete => Key::Delete,
        ChordKey::Insert => Key::Insert,
        ChordKey::Home => Key::Home,
        ChordKey::End => Key::End,
        ChordKey::PageUp => Key::PageUp,
        ChordKey::PageDown => Key::PageDown,
        ChordKey::Left => Key::Left,
        ChordKey::Right => Key::Right,
        ChordKey::Up => Key::Up,
        ChordKey::Down => Key::Down,
        ChordKey::Function(n) => Key::Function(n),
        ChordKey::ContextMenu => Key::ContextMenu,
        ChordKey::PrintScreen => Key::PrintScreen,
        ChordKey::ScrollLock => Key::ScrollLock,
        ChordKey::Pause => Key::Pause,
        // A future key Rune grows: nothing in the table uses it yet, and a test
        // would fail on the row that did rather than silently pressing F0.
        _ => Key::Function(0),
    };
    KeyEvent { key, mods }
}

/// [`event_for_chord`] for a binding's first chord: what pressing the row looks
/// like. `tests/keys_shortcuts.rs` presses every chord of every row on both
/// platform mappings, so the platform resolution is proven, not assumed.
pub fn key_event(binding: &Binding, platform: KeyPlatform) -> KeyEvent {
    let chord = binding
        .keys
        .chords_on(platform)
        .first()
        .copied()
        .unwrap_or_else(|| Chord::new(ChordKey::Char('k')));
    event_for_chord(chord, platform)
}

#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;

    #[test]
    fn the_table_parses_and_covers_both_platforms() {
        assert!(unparsed().is_empty(), "every keys literal parses");
        for binding in bindings_all() {
            for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
                assert!(
                    !binding.keys.chords_on(platform).is_empty(),
                    "{} has a chord on {platform:?}",
                    binding.row.title
                );
            }
        }
    }

    fn event(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    #[test]
    fn every_row_has_one_distinct_id_and_the_id_list_is_the_table() {
        let ids: Vec<ShortcutId> = ROWS.iter().map(|row| row.id).collect();
        assert_eq!(
            ids,
            ShortcutId::ALL.to_vec(),
            "ALL lists every row, in order"
        );
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "an id names one row");
        for id in ShortcutId::ALL {
            assert!(id.row().is_some(), "every id has a row");
            assert!(!id.title().is_empty(), "{id:?} has a settings title");
            assert_eq!(
                ShortcutId::parse(&id.id()),
                Some(id),
                "the stored id reads back"
            );
        }
    }

    #[test]
    fn a_captured_chord_reads_back_as_the_table_writes_it() {
        for literal in ["mod+shift+s", "mod+k", "ctrl+tab", "alt+up", "f5"] {
            let chord = literal.parse::<Chord>().expect("a chord");
            let captured = chord_literal(
                &event_for_chord(chord, KeyPlatform::Linux),
                KeyPlatform::Linux,
            )
            .expect("a bindable chord");
            let captured = captured.parse::<Chord>().expect("a chord again");
            assert!(
                captured.same_keys(&chord, KeyPlatform::Linux),
                "{literal} round-trips through capture"
            );
        }
        // A bare letter would break typing; a modifier press is not a chord.
        assert_eq!(
            chord_literal(
                &event(
                    Key::Command('s'),
                    Mods {
                        cmd: true,
                        ctrl: true,
                        ..Mods::default()
                    }
                ),
                KeyPlatform::Linux
            )
            .as_deref(),
            Some("mod+s")
        );
        assert_eq!(
            chord_literal(
                &event(Key::Command('s'), Mods::default()),
                KeyPlatform::Linux
            ),
            None
        );
        assert_eq!(
            chord_literal(
                &event(
                    Key::Modifier {
                        modifier: rune::Modifier::ShiftLeft,
                        pressed: true
                    },
                    Mods {
                        shift: true,
                        ..Mods::default()
                    }
                ),
                KeyPlatform::Linux
            ),
            None
        );
        // On macOS a bare Ctrl is the Control key, not the primary: the literal
        // keeps `ctrl` so it still matches there.
        assert_eq!(
            chord_literal(
                &event(
                    Key::Command('j'),
                    Mods {
                        ctrl: true,
                        ..Mods::default()
                    }
                ),
                KeyPlatform::Mac
            )
            .as_deref(),
            Some("ctrl+j")
        );
    }

    #[test]
    fn only_one_modifier_chord_is_bindable() {
        assert_eq!(bindable("mod+shift+s").as_deref(), Some("mod+shift+s"));
        assert_eq!(bindable("f5").as_deref(), Some("f5"));
        assert_eq!(bindable("s"), None, "a bare letter is typing");
        assert_eq!(
            bindable("shift+tab"),
            None,
            "Shift alone is still typing/navigation"
        );
        assert_eq!(bindable("mod+a, mod+b"), None, "a remap is one chord");
        assert_eq!(bindable("mod+"), None);
    }

    #[test]
    fn a_conflicting_chord_is_refused_and_names_the_row() {
        let map = Keymap::default();
        let candidate = "mod+k".parse::<Keybind>().expect("a keybind");
        let taken = conflict(&map, ShortcutId::SaveSelected, &candidate)
            .expect("Quick switch is an Anywhere row");
        assert_eq!(taken.id, ShortcutId::Switch);
        assert_eq!(taken.title, "Quick switch");
        // The row itself never conflicts with its own chord.
        assert!(conflict(&map, ShortcutId::Switch, &candidate).is_none());
        // Two scoped rows that cannot both apply may share a chord, exactly as
        // the table's own duplicate check allows (Switcher vs Timeline).
        let pageup = "pageup".parse::<Keybind>().expect("a keybind");
        assert!(conflict(&map, ShortcutId::SwitcherNext, &pageup).is_none());
        // Two Anywhere rows may not, and a Layer row may not share with a Layer row.
        let esc = "escape".parse::<Keybind>().expect("a keybind");
        assert_eq!(
            conflict(&map, ShortcutId::Switch, &esc).map(|row| row.id),
            Some(ShortcutId::CloseLayer)
        );
        // The field's own Ctrl+C stays copy: a remap may not take it away.
        let copy = "mod+c".parse::<Keybind>().expect("a keybind");
        assert_eq!(
            conflict(&map, ShortcutId::SaveSelected, &copy).map(|row| row.id),
            Some(ShortcutId::FieldClipboard)
        );
    }

    #[test]
    fn a_remap_is_the_chord_dispatch_uses_and_the_sheet_shows() {
        let mut s = AppState::fixture();
        assert_eq!(
            s.settings
                .shortcuts
                .summary(ShortcutId::Switch, KeyPlatform::Linux),
            "Ctrl+K",
            "the default when nothing is remapped"
        );
        let jump = event(
            Key::Command('j'),
            Mods {
                cmd: true,
                ctrl: true,
                alt: true,
                ..Mods::default()
            },
        );
        assert_eq!(action_for_on(&jump, &s, KeyPlatform::Linux), None);
        assert!(s.settings.shortcuts.set(ShortcutId::Switch, "ctrl+alt+j"));
        assert_eq!(
            action_for_on(&jump, &s, KeyPlatform::Linux),
            Some(Action::Switch)
        );
        let old = event_for_chord(
            "mod+k".parse::<Chord>().expect("a chord"),
            KeyPlatform::Linux,
        );
        assert_eq!(
            action_for_on(&old, &s, KeyPlatform::Linux),
            None,
            "the default is gone"
        );
        let sheet = help_rows(&s.settings.shortcuts, KeyPlatform::Linux);
        let keys: Vec<&String> = sheet
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .filter(|row| row.title == "Quick switch")
            .flat_map(|row| row.keys.iter())
            .collect();
        assert_eq!(keys, vec!["Ctrl+Alt+J"], "the sheet shows the user's chord");
    }

    #[test]
    fn a_remap_onto_the_default_is_a_reset() {
        let mut map = Keymap::default();
        assert!(map.set(ShortcutId::Switch, "mod+shift+k"));
        assert!(map.is_remapped(ShortcutId::Switch));
        assert!(
            map.set(ShortcutId::Switch, "mod+k"),
            "the default is bindable"
        );
        assert!(!map.is_remapped(ShortcutId::Switch), "back on the default");
        assert!(map.is_empty());
    }

    #[test]
    fn stored_remaps_read_back_and_bad_entries_are_dropped() {
        let mut map = Keymap::default();
        assert!(map.set(ShortcutId::Switch, "mod+shift+k"));
        assert!(map.set(ShortcutId::CopySelected, "ctrl+alt+c"));
        let stored: Vec<(String, String)> = map
            .stored()
            .into_iter()
            .map(|(id, keys)| (id.id(), keys))
            .collect();
        let mut with_junk = stored.clone();
        with_junk.push(("invented-row".into(), "mod+9".into()));
        with_junk.push(("switch".into(), "s".into()));
        let read = Keymap::from_stored(with_junk);
        assert_eq!(
            read, map,
            "known ids survive; the unknown id and bare letter do not"
        );
        assert_eq!(
            read.summary(ShortcutId::Switch, KeyPlatform::Linux),
            "Ctrl+Shift+K"
        );
    }

    #[test]
    fn field_rows_are_documented_but_never_claimed() {
        let s = AppState::fixture();
        for binding in bindings_all().iter().filter(|b| b.row.when == When::Field) {
            for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
                let e = key_event(binding, platform);
                assert_eq!(
                    action_for_on(&e, &s, platform),
                    None,
                    "{} must stay in the message field",
                    binding.row.title
                );
            }
        }
    }
}
