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
//!
//! The pieces live beside this file (booplet-8zm): `table.rs` (the default
//! [`ROWS`] and their parsed `Binding`s), `keymap.rs` (the user's remap overlay
//! and chord capture), `layers.rs` (the Escape stack), `dispatch.rs` (resolving
//! and applying an action) and `help.rs` (the sheet's rows and platform
//! spelling).

mod dispatch;
mod help;
mod keymap;
mod layers;
mod table;

pub use dispatch::{action_for, action_for_on, apply, dispatch, on_input_key};
pub use help::{HelpRow, event_for_chord, help_rows, key_event, platform_name, primary_name};
pub use keymap::{Keymap, RemapError, bindable, capture, chord_literal, conflict};
pub use layers::{Layer, layer_open, layers, top_layer};
pub use table::{Binding, ROWS, Shortcut, bindings_all, unparsed};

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

#[cfg(all(test, not(feature = "live")))]
mod tests;
