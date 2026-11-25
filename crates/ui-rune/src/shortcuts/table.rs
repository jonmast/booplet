//! The default shortcut table and its parsed bindings (booplet-8zm).
//!
//! [`ROWS`] is the only place a default chord is written. `table` parses every
//! literal once, so the help sheet, dispatch and the tests read the same value.

use std::sync::OnceLock;

use rune::Keybind;

use super::*;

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
