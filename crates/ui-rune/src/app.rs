//! One owner for the whole UI: `AppState`.
//!
//! There is no widget tree, no callback into a widget and no interior
//! mutability: handlers and `poll` receive `&mut AppState`, mutate it, and the
//! view is a pure function of it. That is what makes the GTK crash classes
//! (re-entrant signal handlers, property lookups, double attach) unrepresentable
//! here. `RefCell` is not used anywhere in this crate outside tests.
//!
//! Messages are the Rune idiom: a typed `AppMsg` enum applied by one `update`
//! function, so every state change is explicit and greppable.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use booplet_core::roomlist::preview_line;
use booplet_ui_model::AuthEvent;
use booplet_ui_model::backend::{Backend, BackendEvent, ChatDiff, DEFAULT_MAX_UPLOAD};
use booplet_ui_model::fuzzy::fuzzy;
use booplet_ui_model::live_diff::TimelineChange;
#[cfg(not(feature = "live"))]
use booplet_ui_model::mock::{self, MockBackend};
use booplet_ui_model::model::{
    Account, Avatar, Chat, InboxFilter, LinkPreview, Member, Msg, ReplyRef, Tick, inbox_order,
};
#[cfg(not(feature = "live"))]
use rune::Pixels;
use rune::{Live, TextEdit, Tx};

use crate::attachment::{self, FilePicker, PickedFile};
use crate::compose_mode::{AttachKind, Staged};
use crate::keys::{ChatRowKey, ComposerKey, TimelineKey};
use crate::new_chat::{NewChat, NewChatMsg};
#[cfg(not(feature = "live"))]
use crate::photos;
use crate::wizard::{Effect as WizardEffect, Wizard, WizardMsg};

/// The chat sidebar's width: the inbox column as the user sees it. There is no
/// icon rail in this port (the filters are chips above the list), so the column
/// is one pane, not two.
pub const SIDEBAR_W: f32 = 320.0;
/// The inbox column's minimum width, which is the sidebar alone. GTK put a 48 pt
/// rail in front of it; dropping the rail is a deliberate divergence, so the
/// column no longer pays for a second navigation strip.
pub const SIDEBAR_MIN: f32 = SIDEBAR_W;
pub const CHAT_MIN: f32 = 380.0;
/// Sidebar whenever `width >= SIDEBAR_MIN + CHAT_MIN`; below that, one chat and
/// Ctrl+K. The GTK app's bug (8fcbd17) was a breakpoint *below* the sum of the
/// fixed widths — 640 against a 340 pt sidebar and a 380 pt chat, with a rail on
/// top — so the composer was clipped. This constant is that sum: 320 + 380 = 700
/// with the rail gone (it was 748 while the rail was mounted).
pub const WIDE_AT: f32 = SIDEBAR_MIN + CHAT_MIN;

/// How many messages one back-pagination page loads.
pub const PAGE: usize = 25;
/// The mock account's history depth.
pub const MAX_PAGES: usize = 8;
/// How long a reply jump's ring stays on the message it landed on.
pub const FLASH_SECS: f64 = 1.25;
/// How many chats ⌃⇥ remembers. Enough for a working day of switching, small enough
/// that a stale entry never crowds the walk.
pub const RECENT_MAX: usize = 24;
/// How often a live-write build refreshes its typing notice while the draft is
/// non-empty. Matrix clients typically refresh around every 8–10 s.
pub const TYPING_REFRESH_SECS: f64 = 8.0;

mod media;

mod read;

mod inbox;

mod timeline;

mod messages;

mod shell;

mod compose;

mod backend;

mod poll;

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub until: f64,
    /// A progress line ("Saving file… 42%"): a later update replaces this toast
    /// in place instead of stacking a second one (booplet-nhu).
    pub progress: bool,
}

/// Every state change the UI can make. Handlers enqueue these; `update` is the
/// only place that mutates `AppState`.
#[derive(Clone, Debug)]
pub enum AppMsg {
    Select(String),
    Cycle(i32),
    Filter(InboxFilter),
    /// Keyboard cursor in the inbox list: step by ±1 (↑/↓) without opening.
    Cursor(i32),
    /// Open the chat under the keyboard cursor (Enter).
    OpenCursor,
    /// Archive/unarchive a chat by id. Mock only: the live account is read-only.
    Archive(String),
    /// Archive/unarchive the open chat (Ctrl/⌘+E). Same gate as [`AppMsg::Archive`].
    ArchiveCurrent,
    /// Show the Archive space, or return to the Inbox when it is already shown
    /// (Ctrl/⌘+;).
    ToggleArchiveSpace,
    /// Focus the inbox list from anywhere (Ctrl/⌘+0); in the compact layout it
    /// also brings the inbox page back over the chat.
    FocusInbox,
    /// Leave the compact chat page for the inbox list (the header's back button,
    /// Escape and Alt+Left). A no-op at a wide width.
    CompactBack,
    /// Leave a room by id (write build; the mock drops the row locally).
    Leave(String),
    /// Pin/unpin a chat by id.
    Pin(String),
    /// Mute/unmute a chat by id.
    Mute(String),
    /// Mark a chat unread by id (Beeper's "mark unread").
    MarkUnread(String),
    OpenSwitcher,
    CloseSwitcher,
    SwitcherChanged,
    SwitcherMove(i32),
    SwitcherAccept,
    /// The inbox row's keyboard context menu: open it for a chat, or close it
    /// (`None`). Menu / Shift+F10 on a focused row or the list opens it.
    RowMenu(Option<String>),
    /// Ctrl+U: open the most recent unread chat in the current filter.
    JumpUnread,
    /// Ctrl+Shift+E: archive every read chat (the ux-spec's broom), write-gated.
    ArchiveAllRead,
    /// Ctrl+Shift+U: mark the open chat unread.
    MarkUnreadCurrent,
    /// The new-chat dialog (booplet-k6o): open, filter, step, accept, close.
    NewChat(NewChatMsg),
    /// The forward picker (booplet-njt): open for a message, filter, step,
    /// accept, close.
    Forward(crate::forward::ForwardMsg),
    /// Favourite drag and keyboard reorder (booplet-8af).
    Favourite(crate::favourites::FavMsg),
    Send,
    DraftChanged,
    LoadOlder,
    /// Page a live context window toward the newest messages (booplet-38b):
    /// Ctrl+Shift+N, or the banner's "Newer" button. A live tail has nothing
    /// newer to load, so outside a context window this is a no-op.
    LoadNewer,
    /// Leave a live context window (a search jump into old history) and reopen
    /// the chat at its newest messages.
    BackToLatest,
    /// Rebuild a chat's local event cache and reopen its timeline (booplet-wm1).
    /// Local-only: the cache is a derived copy of server history.
    ReloadHistory(String),
    OpenLightbox(String),
    CloseLightbox,
    /// The media viewer's gestures (P6): open/close, gallery steps, zoom/pan,
    /// save, voice transport. One variant so every lightbox action is one arm
    /// here and one function in `media_viewer`.
    Media(crate::media_viewer::MediaMsg),
    React {
        chat_id: String,
        msg_id: String,
        emoji: String,
    },
    /// The mock stream's simulated incoming message. Mock-only.
    #[cfg(not(feature = "live"))]
    StreamTick,
    Backend(BackendEvent),
    /// A live media blob arrived and is now decoded (P8): `key` is the texture
    /// cache key the planner asked for. The view reads the handle back through
    /// `AppState::media_image`; the commit this causes is what repaints the row.
    MediaLoaded {
        key: String,
        bytes: std::sync::Arc<[u8]>,
    },
    /// A live media fetch failed; the key is remembered so the row does not ask
    /// again on every frame.
    MediaFailed {
        key: String,
    },
    Toast(String),
    ExpireToasts,
    Boot,
    /// Open/close the emoji picker. The composer keeps focus either way.
    TogglePicker,
    /// A character typed while the picker is open: it filters the picker, it does not reach
    /// the draft.
    PickerText(String),
    PickerBackspace,
    /// Arrow movement over the picker grid (dx within a row, dy by rows).
    PickerMove {
        dx: i32,
        dy: i32,
        columns: usize,
    },
    /// Insert the highlighted emoji at the caret (Enter/click).
    PickerAccept,
    /// Insert the emoji at cell `index` (a click, not just the ring's cell).
    PickerPick(usize),
    PickerClose,
    /// Pick a category tab; `None` goes back to recents + popular.
    PickerCategory(Option<usize>),
    /// Pick a skin tone from `emoji::TONES`.
    PickerTone(usize),
    /// The draft changed through the editor: resync completion, mark the draft, convert a
    /// just-closed `:name:` token.
    ComposeChanged,
    CompletionMove(i32),
    CompletionAccept,
    CompletionClose,
    /// Arrow movement over the `@` mention popup.
    MentionMove(i32),
    /// Replace the `@token` with the highlighted member's pill.
    MentionAccept,
    MentionClose,
    /// Start a reply from the timeline (P2's gesture calls this).
    ReplyTo {
        sender: String,
        excerpt: String,
        msg_id: Option<String>,
    },
    /// Edit a message that is already in the timeline (P2's gesture calls this).
    EditMessage(String),
    /// The message whose action bar (react / reply / edit / delete) is open, or
    /// `None`. A click on a bubble opens it (a row-level hover handler would
    /// swallow presses and text-selection drags inside the row).
    ShowActions(Option<String>),
    /// Keyboard message selection: step the pinned action bar / selection by ±1
    /// through the loaded timeline (Ctrl+Shift+↑/↓). No selection starts on the
    /// newest message.
    SelectMessage(i32),
    /// Open the selected (else newest) message's menu from the keyboard.
    MessageActions,
    /// Reply to the selected message, else the newest one (Ctrl+Shift+R).
    ReplyLast,
    /// Copy the selected message's text (Ctrl+Shift+C).
    CopySelected,
    /// Open the selected message's media in the lightbox, or play its voice note
    /// (Ctrl+Shift+O). A file attachment is saved through the same handler as
    /// its card (booplet-x0u.2).
    OpenSelectedMedia,
    /// Save this file attachment: the card, the message menu and Ctrl+Shift+O
    /// all land here (booplet-x0u.2).
    SaveFile(String),
    /// Save the selected message's original file or voice note (Ctrl+Shift+S),
    /// through the same handler (booplet-x0u.3).
    SaveSelected,
    /// Open the selected message's first link (Ctrl+Shift+H).
    OpenSelectedLink,
    /// Jump to the message a reply quote points at: scroll it into view and
    /// ring it for a moment. A no-op (plus a toast) when the original is not in
    /// the loaded page.
    JumpTo(String),
    /// Delete one message from this device only (mock): it keeps its slot and
    /// loses its content. Never a server-side redaction — the live adapter has
    /// no outgoing path and this app is read-only.
    DeleteLocally(String),
    /// Show every reaction of this message, or fold them back to four.
    ExpandReactions(String),
    /// Open the message menu for a message, or close it (`None`). Right-click,
    /// long-press and the Menu key/Shift+F10 all land here: Rune's secondary
    /// gesture owns a focused bubble, and the shortcut table's
    /// `contextmenu, shift+f10` row covers a timeline with no bubble focus.
    MessageMenu(Option<String>),
    /// Open the reaction picker above a bubble, or close it.
    ReactionPicker(Option<String>),
    /// Open the "who reacted" list for one chip. `pinned` keeps it up after the
    /// pointer leaves (a secondary press or a click).
    OpenReactors {
        msg_id: String,
        emoji: String,
        pinned: bool,
    },
    CloseReactors,
    /// The source sheet for a message, or close it (`None`).
    ShowSource(Option<String>),
    /// Copy this message's body (`link = false`) or its first URL (`true`).
    /// A local clipboard write: allowed on the read-only live account too.
    CopyMessage {
        msg_id: String,
        link: bool,
    },
    /// A received typing list for a chat (empty means nobody is typing).
    Typing {
        chat_id: String,
        names: Vec<String>,
    },
    /// Retry a failed send (mock only): the row walks ✓ → ✓✓ again.
    Retry(String),
    /// Leave reply/edit mode, putting an edit's draft back.
    CancelMode,
    /// Open/close the attachments menu above its button.
    ToggleAttach,
    /// Open the file picker for one attachment kind and stage what it returns.
    /// The picker is a trait object: tests and headless scenes get fixtures.
    StageAttach(crate::compose_mode::AttachKind),
    /// Drop the staged attachment.
    RemoveAttach,
    /// A drag carrying files is over the composer (`true`) or left it (`false`).
    DropHover(bool),
    /// The composer's Enter and send button: an edit saves, a reply sends with its quote,
    /// otherwise it is a plain send.
    Submit,
    /// The accounts surface and the add-account / sign-in sheet. Every layer
    /// change is one of these, so Escape, the close buttons and the tests all
    /// take the same path.
    Wizard(WizardMsg),
    /// The keyboard shortcut sheet (⌘/ · Ctrl+/).
    Help(bool),
    /// Walk the most-recently-used chats by ±1 (⌃⇥ / ⌃⇧⇥).
    CycleRecent(i32),
    /// Step through unread chats by ±1 (⌥↑ / ⌥↓).
    CycleUnread(i32),
    /// The settings surface: appearance, notifications, accounts, privacy,
    /// about — and the versioned store behind them (P5).
    Settings(crate::settings::SettingsMsg),
    /// The chat info surface: open/close. Docked at the trailing edge when wide,
    /// a sheet over the whole window when narrow — one element either way, so a
    /// resize across the breakpoint animates the same surface instead of
    /// cross-fading two.
    Info(crate::info_panel::InfoMsg),
    /// The in-chat find bar and the global search layer. P7's Ctrl+F calls
    /// `Search(SearchMsg::FindInChat)`; the chord itself stays in the shortcut
    /// table, which P7 owns.
    Search(crate::search_state::SearchMsg),
}

pub struct AppState {
    pub backend: Rc<dyn Backend>,
    events: Option<Receiver<BackendEvent>>,
    /// The window's wake handle, kept so a deferred live start (see
    /// [`AppState::warm_start`]) can install it on the real backend.
    waker: Option<rune::Waker>,
    /// A live backend that `on_ready` still has to start. The first frame runs on
    /// a placeholder so session setup never blocks it (QA round 2, P2-4).
    pending_live: bool,
    pub chats: Vec<Chat>,
    pub accounts: Vec<Account>,
    pub account_name: String,
    /// The open chat's id (never an index: a list insert must not switch chats).
    pub selected: String,
    pub timeline: Vec<Msg>,
    /// Pages of history prepended above `timeline`.
    pub pages: usize,
    pub loading_older: bool,
    pub composer: TextEdit,
    pub switcher: TextEdit,
    pub switcher_open: bool,
    pub switcher_active: usize,
    /// The new-chat dialog's state (booplet-k6o). Closed by default; the `+`
    /// button and the dialog's own keys drive it through `AppMsg::NewChat`.
    pub new_chat: NewChat,
    /// The forward picker's state (booplet-njt). Closed by default; the message
    /// menu and the picker's own keys drive it through `AppMsg::Forward`.
    pub forward: crate::forward::ForwardPicker,
    /// The favourite grid's drag in progress (booplet-8af). `None` at rest.
    pub fav_drag: Option<crate::favourites::FavDrag>,
    /// A drag that moved just released over its chip; the press that follows
    /// must not also open the chat.
    pub(crate) fav_swallow_press: bool,
    pub filter: InboxFilter,
    /// In the compact layout the inbox is the root page and a chat covers it.
    /// True once the reader goes back to the list, so the page survives a resize
    /// across the breakpoint without becoming a second layout mode: the width
    /// still decides *which* layouts exist, this only remembers the reader's
    /// place inside the narrow one.
    pub compact_list_viewed: bool,
    /// Keyboard cursor in the inbox (a chat id), independent of the open chat.
    pub cursor: Option<String>,
    /// Chats that arrived while the window was open (`ChatDiff::Added`). Their
    /// row enters with presence instead of mounting at full size in one frame;
    /// the set is never pruned, because a chat at the edge stays in the mounted
    /// window and a virtual row's remount on scroll does not replay a transition.
    pub fresh_rows: std::collections::HashSet<String>,
    /// The mock's procedural photos. Mock-only: a live window draws media from
    /// the backend's decoded blobs instead, and the field does not exist there.
    #[cfg(not(feature = "live"))]
    pub photos: Vec<Pixels>,
    /// Live timeline media: the visible-row planner, the decoded-texture LRU and
    /// the requests in flight (P8). The view reads it through
    /// `bubble_image`/`preview_image`/`avatar_image`, never the raw store; the
    /// info panel's grid planner asks it for a row's thumbnail
    /// (`plan_info_row`, booplet-rb8).
    pub(crate) media: crate::media_live::MediaState,
    /// The inbox rows the virtual list last reported visible, so an avatar
    /// delivery can plan the next batch (the in-flight cap makes it batches).
    inbox_avatar_window: Option<std::ops::Range<usize>>,
    /// When the current chat was selected and whether its first picture has been
    /// painted yet: the probe's time-to-first-image, printed under
    /// `BOOPLET_TIMELINE_TRACE` (a duration, never a body).
    media_since: Option<std::time::Instant>,
    media_first_painted: bool,
    /// How many chats this session has opened: the probe's row label in the
    /// trace (a counter, never a room id or a name).
    opened_chats: u32,
    pub lightbox: Option<String>,
    /// The lightbox's gallery, zoom/pan, full-size textures and save state (P6).
    /// `lightbox` above stays the current item's id: P2's bubble and P7's Escape
    /// table read one value, and this owns everything else.
    pub viewer: crate::media_viewer::Viewer,
    /// The voice note that is playing (at most one) and its frame-clock position.
    pub voice: crate::media_voice::VoicePlay,
    /// The decoded note's output (Batch C). The fake sink in tests, fixtures and
    /// headless scenes; the cpal/ALSA sink in the binary, opened on first play.
    pub audio: crate::media_audio::AudioEngine,
    /// The video handoff seam: `xdg-open` in the binary, a recorder in tests.
    pub external: Box<dyn crate::media_video::ExternalPlayer>,
    /// Where "Open in player" stages a clip. `None` in fixtures and tests; the
    /// binary resolves a private temp folder (never the user's Downloads).
    pub media_handoff_dir: Option<std::path::PathBuf>,
    /// Where Save writes. `None` in fixtures and tests (a golden must not write to
    /// the developer's Downloads); the binary resolves the real folder.
    pub media_save_dir: Option<std::path::PathBuf>,
    /// The emoji picker (open, query, category, active cell, tone, recents). While it is
    /// open the composer keeps focus and typing filters the picker.
    pub picker: crate::emoji::Picker,
    /// The `:shortcode:` completion popup, which follows the caret.
    pub completion: crate::emoji::Completion,
    /// The `@` mention picker, which follows the caret like the completion.
    pub mention: crate::mention::Picker,
    /// The open room's joined members, for that picker. A late list for a chat
    /// the reader has left is dropped by the `Members` handler's chat check.
    pub members: Vec<Member>,
    /// Reply/edit mode. P2 owns the timeline gestures that start it; the bar and Submit are
    /// the composer half.
    pub mode: Option<crate::compose_mode::Mode>,
    /// An attachment picked, dropped or pasted, waiting for the next Submit with the
    /// composer's caption. Staging is local and works on a read-only account; only Send is
    /// refused (and a `live-write` build uploads it through the one gated module).
    pub staged: Option<Staged>,
    /// More attachments staged for the same send. The composer shows the first
    /// with a count; submitting queues every one of them.
    pub staged_more: Vec<Staged>,
    /// The picker seam. [`attachment::FakePicker`] in tests, fixtures and headless scenes;
    /// [`attachment::SystemPicker`] only in the real binary's constructor.
    pub file_picker: Box<dyn FilePicker>,
    /// Rune's image decoder for a staged photo's thumbnail. `None` without a window waker
    /// (unit tests, fixtures): the row still draws, with the mock/monogram fallback.
    attach_decoder: Option<rune::ImageCache>,
    /// A file drag is over the composer: draw the drop highlight.
    pub drop_hover: bool,
    /// The attachment upload whose progress ring is walking: `(txn, started_at)`.
    upload: Option<(String, f64)>,
    /// A file attachment's save waiting for its original bytes (booplet-x0u.2).
    pub(crate) pending_save: Option<crate::file_save::Pending>,
    /// A live attachment sent but not yet echoed: `(txn, staged)`, restored if the
    /// backend refuses before a local echo exists.
    pending_attach: Option<(String, Staged)>,
    /// The attachments menu is open above its button.
    pub attach_menu: bool,
    /// Deterministic mock file numbering, kept for the scenes' fixture names.
    attach_seq: usize,
    /// Live scroll offset and max, published by the timeline viewport.
    pub scroll_at: Live<[f32; 2]>,
    /// The timeline scrollbar's thumb rect, in the gutter's points. Bound with
    /// `live_rect`, so a fling moves the thumb without re-running the view.
    pub scroll_thumb: Live<[f32; 4]>,
    /// `[offset, max, viewport, thumb]`: what a drag on the gutter needs.
    pub scroll_geo: Live<[f32; 4]>,
    /// 1 while the timeline overflows, 0 otherwise (faded through `live_opacity`).
    pub scroll_thumb_alpha: Live<f32>,
    pub show_latest: bool,
    pub at_top: bool,
    last_prepend: f64,
    /// The mock's simulated incoming traffic. Mock-only; a live window's rows
    /// arrive as backend events.
    #[cfg(not(feature = "live"))]
    pub stream: bool,
    #[cfg(not(feature = "live"))]
    stream_at: f64,
    #[cfg(not(feature = "live"))]
    stream_seq: u64,
    /// The just-sent message whose tick walks ✓ → ✓✓ → blue ✓✓.
    pub(crate) tick: Option<(String, f64)>,
    pub lab: bool,
    pub toasts: Vec<Toast>,
    pub now: i64,
    /// The message whose action bar is open (P2's react/reply/edit/delete
    /// affordances). One at a time; a click toggles it.
    pub actions_msg: Option<String>,
    /// The inbox row whose keyboard context menu is open (booplet-x0u). The
    /// Menu key and Shift+F10 open it on the focused row or the cursor.
    pub row_menu: Option<String>,
    /// Messages newer than this instant enter with presence motion. Opening a
    /// chat (or receiving a whole page) sets it to *now*, so a freshly mounted
    /// page arrives still — the live smoke's 277 rows × 1.3 s of row springs
    /// were a page counting as "new messages".
    pub fresh_after: i64,
    /// Messages whose reaction list is expanded past the first four pills.
    pub expanded_reactions: std::collections::HashSet<String>,
    /// The message-scoped popovers: context menu, reaction picker, who-reacted
    /// list and source sheet. One value, so Escape's stack and a chat switch
    /// close them together.
    pub menus: crate::timeline_menu::Menus,
    /// The received typing list under the timeline. A `live-write` build also
    /// sends its own notices; a read-only build is receive-only.
    pub typing: crate::timeline_typing::Typing,
    /// The typing notice this build last sent: `(chat_id, at_secs)`. Bounded to
    /// one entry because a notice belongs to the open composer.
    typing_sent: Option<(String, f64)>,
    /// The newest event each chat has already been marked read through, so a
    /// receipt never repeats and never moves backwards (booplet-9yd).
    read_sent: crate::read_policy::Markers,
    /// The debounced read marker's deadline on the frame clock, while the
    /// reader stays at the newest event. Crate-visible: the focus callback in
    /// `notify` starts and cancels it.
    pub(crate) read_due: Option<f64>,
    /// Whether the open timeline is scrolled to its newest row (the last frame's
    /// viewport numbers, alongside `at_top`).
    at_bottom: bool,
    /// The open timeline's last reported visible rows, exclusive end. Used to
    /// name only rows that were on screen when the reader is scrolled up.
    read_visible_end: Option<usize>,
    /// The message a reply jump just landed on; it wears a ring for ~1.2 s.
    pub flash: Option<String>,
    flash_until: f64,
    pub live_error: Option<String>,
    /// The window width of the last drawn frame, one frame behind the viewport
    /// (P11). `info_panel` reads it so a breakpoint change lands on the commit
    /// *after* the resize, where Rune's layout spring can carry the panel
    /// between dock and sheet instead of the resize's instant relayout.
    pub width: f32,
    pub height: f32,
    /// Where the last frame drew the root, written by the root's
    /// `El::on_drawn_layout_tx`. [`AppState::width`] is sampled from it in `poll`.
    pub drawn_width: f32,
    /// Whether `poll` has seen a drawn frame yet. Before it has, a view uses the
    /// immediate viewport width (the correct geometry for the first frame).
    pub frame_known: bool,
    /// The drawn frame's height, sampled like [`AppState::width`]. The saved
    /// window frame reads it on close (booplet-4da).
    pub drawn_height: f32,
    /// Messages sent from this UI, per chat, so switching away and back keeps
    /// the local echo until a real backend supplies it.
    pub(crate) sent: HashMap<String, Vec<Msg>>,
    /// Per-chat composer drafts, kept across switches (not persisted yet).
    drafts: HashMap<String, String>,
    /// The "New messages" divider for the current visit. Recomputed on every
    /// chat open; a message is only new if it was unread when the chat loaded.
    divider: Option<crate::unread_divider::Divider>,
    /// The chat whose first page has already supplied the divider. A later
    /// `TimelineReset` for the same visit is a cache repair, not a new load.
    divider_chat: Option<String>,
    /// The server read position sent immediately before the page about to load
    /// (`BackendEvent::TimelineReadPosition`).
    load_read_through: Option<String>,
    /// This client's newest shown event per chat. The server cannot know what
    /// Booplet displayed without receipts, so re-opening a chat treats rows at
    /// or before this floor as read. Persisted with `ui-state.json`.
    read_floors: HashMap<String, crate::unread_divider::ReadFloor>,
    last_frame: f64,
    pub booted: bool,
    /// Accounts, sign-in and the add-account wizard (P4). Mock flows only.
    pub wizard: Wizard,
    /// The keyboard shortcut sheet, rendered from `shortcuts::ROWS`.
    pub help: bool,
    /// Settings (P5): the surface's state and the preferences it persists.
    pub settings: crate::settings::Settings,
    /// Chats in most-recently-used order, newest first: ⌃⇥ walks this rather than
    /// the inbox order, which is what "back to the chat I was just in" means.
    pub recent: Vec<String>,
    /// Where ⌃⇥ is in `recent`, so a second press keeps walking instead of
    /// bouncing between the last two chats.
    recent_at: usize,
    /// The `ui-state.json` this app remembers its last opened chat in. `None`
    /// for fixtures, tests and headless tooling runs (a golden must not depend
    /// on someone's chat history).
    ui_state: Option<std::path::PathBuf>,
    /// The chat the last session ended on, read once at launch.
    last_chat: Option<String>,
    /// The chat info surface (P11): docked or a sheet, decided by the width.
    pub info_open: bool,
    /// The info panel's shared-media pass (booplet-rb8): the timeline's own
    /// pictures plus the bounded walk below them, and its cursor.
    pub info_media: crate::info_panel::SharedMedia,
    /// The find bar and the global search layer (P11).
    pub search: crate::search_state::Search,
    /// The message a live context window is centred on: a search hit was older
    /// than the loaded pages, so the timeline is the SDK's `/context` window
    /// around it rather than the live tail. `None` in the live window.
    pub context_hit: Option<String>,
    /// The last contact book each account's bridge answered with (booplet-ta9).
    /// The new-chat dialog paints this immediately on a reopen (its avatar
    /// textures are still in the shared media cache) while a fresh bridge
    /// answer replaces it; a live request still runs, so the list stays current.
    pub(crate) new_chat_books: HashMap<String, booplet_ui_model::new_chat::ContactBook>,
    /// A context request in flight (the target id): the arriving window is rung
    /// and centred, exactly as a loaded-page jump is.
    pub pending_context: Option<String>,
    /// A forward page of the context window is in flight (booplet-38b). The
    /// banner's "Newer" control reads it so a second press is one request.
    pub loading_newer: bool,
    /// Whether the context window already holds the room's newest event: the
    /// "Newer" affordance retires and the key says so instead of paging nothing.
    pub context_at_end: bool,
    /// When an arriving message earns a toast, and whether a desktop note would
    /// go out at all. Derived from the Notifications settings page
    /// ([`crate::notify::policy_from`]), never stored twice.
    ///
    /// The desktop seam. [`crate::notify::Noop`] everywhere but a build that opts
    /// in *and* a test that installs a recorder — nothing posts by default.
    pub desktop: Box<dyn crate::notify::Desktop>,
    /// Whether the window has keyboard focus (`AppSpec::on_focus`). An open chat
    /// only suppresses its notification while this is true: a background window
    /// still tells you about the chat it shows.
    pub window_focused: bool,
    /// Whether the window is on screen (`AppSpec::on_visibility`); a hidden
    /// window keeps polling but renders no frames. The tray menu reads this to
    /// offer Show or Hide.
    pub window_visible: bool,
    /// The tray seam (booplet-e16). A real tray exists only while the setting is
    /// on and a build may open one; fixtures keep [`crate::tray::NoopTray`].
    pub tray: Box<dyn crate::tray::Tray>,
    /// Whether `tray` is a real (or test) tray rather than the no-op seam, so
    /// [`AppState::sync_tray`] creates and drops it only on a setting change.
    tray_active: bool,
    /// The last menu state pushed, so `poll` only talks to the tray when the
    /// Show/Hide row or the unread count actually changed. `None` forces the
    /// first menu after [`AppState::install_tray`].
    tray_menu_key: Option<(bool, u32)>,
    /// Rune's handle for the running app, used by a notification click to show,
    /// raise and focus the window (with the portal's activation token where the
    /// compositor needs one). `None` in fixtures, scenes and headless runs.
    handle: Option<rune::AppHandle<AppState>>,
    /// Rune's handle for the window itself: the saved window frame reads the
    /// window's placement through it on close (booplet-4da). `None` where there
    /// is no window.
    window_handle: Option<rune::WindowHandle>,
    /// The XDG autostart directory (`$XDG_CONFIG_HOME/autostart`, else
    /// `$HOME/.config/autostart`), resolved only by the real binary's
    /// constructor (booplet-dj1). `None` in fixtures, tests and headless runs,
    /// so the "Start on login" switch can never write into a developer's home.
    pub autostart_dir: Option<std::path::PathBuf>,
    /// The last policy answer, kept for the tests and for `--trace` debugging:
    /// "why did that message not toast" is a value, not a guess.
    pub last_decision: Option<crate::notify::Decision>,
}

/// Whether `ts` (seconds) is young enough for a capability with `max_age`.
/// `None` means the bridge did not limit the action. A future timestamp (clock
/// skew) counts as fresh.
fn fresh_enough(ts: i64, max_age: Option<u64>) -> bool {
    match max_age {
        None => true,
        Some(max_age) => crate::util::now_secs().saturating_sub(ts).max(0) as u64 <= max_age,
    }
}

impl AppState {
    pub fn new() -> AppState {
        Self::binary(false)
    }

    /// The binary's state, optionally deferring session and photo setup to
    /// [`AppState::warm_start`] (called from `App::on_ready`).
    ///
    /// Rune's guidance is explicit: the first frame draws during window
    /// creation, so keep the initial state and first view cheap and start slow
    /// work from `on_ready`. The live session's tokio runtime and the three
    /// procedural photos are the app-side work QA round 2 (P2-4) saw in front of
    /// the first frame; both are harmless a frame later (the live inbox is
    /// empty until `ChatsReset` anyway).
    fn binary(defer: bool) -> AppState {
        // A live build always opens the real backend — there is no mock branch
        // to fall back to. The placeholder keeps frame 0 cheap until
        // `warm_start` starts the session.
        #[cfg(feature = "live")]
        let pending_live = defer;
        #[cfg(not(feature = "live"))]
        let pending_live = false;
        let mut live_error = None;
        let mut state = if pending_live {
            // The placeholder looks live (the composer stays read-only) and has
            // no rows: `set_chats` selects the remembered/first room when the
            // real backend's `ChatsReset` arrives.
            Self::with_backend_and_store_photos(
                (Rc::new(StartingLive), None),
                ui_state_path(),
                !defer,
            )
        } else if defer {
            let chosen = choose_backend();
            live_error = chosen.live_error;
            // The mock inbox is needed for frame 0; the procedural photos are
            // not (every reader uses `.get(…)` and falls back to a tile).
            Self::with_backend_and_store_photos(
                (chosen.backend, chosen.events),
                ui_state_path(),
                false,
            )
        } else {
            let chosen = choose_backend();
            live_error = chosen.live_error;
            Self::with_backend_and_store_photos(
                (chosen.backend, chosen.events),
                ui_state_path(),
                true,
            )
        };
        state.pending_live = pending_live;
        if let Some(error) = live_error {
            // Live was chosen and could not start: an empty inbox plus the
            // sign-in sheet, never mock rows.
            state.require_sign_in(Some(error));
        }
        // The real binary is the only place the real picker exists. It spawns a
        // dialog only when the user presses Attach; constructing it launches
        // nothing, and under the test harness its constructor refuses.
        state.file_picker = Box::new(attachment::SystemPicker::new());
        // Batch C: the real audio sink opens on the first play (never at
        // startup) and the real video handoff is `xdg-open`. Both refuse
        // headless tooling runs and the test harness, so a `--snap`/`--trace`
        // run keeps the fakes `with_backend` installed.
        if !crate::settings::tooling_run() {
            state.audio = crate::media_audio::AudioEngine::system();
            state.external = Box::new(crate::media_video::SystemExternal::new());
            // Desktop notifications are a live feature: a mock session's
            // simulated messages must never reach the OS. The real notifier
            // starts its own D-Bus thread and answers `false` while there is no
            // session bus, so nothing here blocks the first frame.
            #[cfg(all(target_os = "linux", feature = "live"))]
            {
                state.desktop = Box::new(crate::notify_desktop::SystemDesktop::new());
            }
        }
        state
    }

    /// The startup work Rune's `on_ready` can take off the first frame: start
    /// the deferred live session and build the mock photos. Idempotent, so a
    /// window that is created twice (or a test calling it) is safe.
    ///
    /// `tx.instant()` keeps the second frame still: Rune animates nothing in the
    /// first second, and this state change is not a user gesture.
    pub fn warm_start(&mut self, tx: &mut Tx) {
        #[cfg(feature = "live")]
        if self.pending_live {
            self.pending_live = false;
            match start_live() {
                Ok((backend, events)) => {
                    if let Some(waker) = self.waker.clone() {
                        backend.set_waker(waker);
                    }
                    self.events = events;
                    self.backend = backend;
                }
                Err(error) => {
                    // Live was chosen, so the fallback is the same empty inbox
                    // and the sign-in sheet — never the mock's rows or accounts.
                    self.backend = Rc::new(StartingLive);
                    self.events = None;
                    self.require_sign_in(Some(error));
                }
            }
        }
        // Procedural photos are mock data: the field does not exist in a live
        // build, and a non-live window fills it once.
        #[cfg(not(feature = "live"))]
        if self.photos.is_empty() {
            self.photos = photos::photos();
        }
        // The window exists by now: a frame that no longer fits this display is
        // corrected once (booplet-4da).
        self.restore_window_frame(tx);
        tx.instant();
    }

    /// The binary's constructor: the deterministic mock (or the read-only live
    /// adapter) *and* the saved preferences. Headless tooling runs (`--snap`,
    /// `--strip`, `--trace`, `--script`, `--scene`, and every other offscreen
    /// mode) skip the store — a golden must not depend on the developer's
    /// theme, accent, density, chat history or Downloads folder.
    pub fn app() -> AppState {
        // `cfg!(test)` is belt and braces: a unit test that calls this binary
        // constructor still gets no real data-dir read, Downloads folder or
        // secret store. Integration tests compile the lib without it, but they
        // use `fixture`/`with_backend_for_test`, never this constructor.
        let tooling = crate::settings::tooling_run() || cfg!(test);
        let mut state = AppState::binary(defer_start());
        if tooling {
            // Headless QA (`--snap`/`--trace`/`--strip`) is not a person: it
            // stages fixture files, never a portal, and it never opens an audio
            // device or a system player.
            state.file_picker = Box::new(attachment::FakePicker::default());
            state.audio = crate::media_audio::AudioEngine::fake();
            state.external = Box::new(crate::media_video::FakeExternal::default());
        }
        if !tooling && let Ok(config) = booplet_core::config::Config::from_env() {
            state.settings = crate::settings::Settings::load(&config);
            // P7's switcher history is a preference: the stored walk resumes on
            // the chats this inbox still has, newest first, with the chat the
            // last session ended on at the top.
            state.restore_recent();
            // booplet-qql: the global search chips, without the time anchor.
            state.restore_search_filters();
            // A persisted "close to tray" gets its icon before the first frame;
            // a test, scene or headless run keeps the no-op seam.
            state.sync_tray();
        }
        if !tooling {
            // The binary may write downloads (a lightbox Save); fixtures and
            // tooling never do. Resolving the folder creates it, so a golden
            // must not even ask: `~/Downloads` is the user's, not ours.
            state.media_save_dir = crate::media_save::default_dir();
            state.media_handoff_dir = crate::media_save::handoff_dir();
            // booplet-i9a: a killed save leaves its hidden part file behind.
            // This is startup, before the window (and any frame), so the sweep
            // costs no frame time; it keeps the part file a save already owns.
            if let Some(dir) = state.media_save_dir.as_deref() {
                let pending = state.pending_save.as_ref().map(|save| save.part.clone());
                crate::media_save::sweep_on_start(dir, pending.as_deref());
            }
            // The XDG autostart directory ("Start on login") is the user's
            // config tree; fixtures, tests and tooling keep `None`, so a switch
            // they flip can never write into it (booplet-dj1).
            state.autostart_dir = crate::autostart::default_dir();
        }
        state
    }

    /// The small, instant fixture used by tests and most snapshots. No ui-state
    /// store: a test or a golden must not open the developer's last chat.
    #[cfg(not(feature = "live"))]
    pub fn fixture() -> AppState {
        attachment::picker::note_test_harness();
        let mut state = Self::with_backend_and_store(mock_backend(12), None);
        state.stream = false;
        // Deterministic: the mock provisioning scan only advances when the
        // binary asks for it, so a test or golden can sit on the QR screen.
        state.wizard.auto_scan = false;
        state
    }

    /// A deterministic mock state with `count` chats. `tests/inbox.rs` uses
    /// 1,000 rows: the inbox must stay id-addressed at that size, so filters,
    /// actions and the keyboard cursor cannot depend on an index.
    #[cfg(not(feature = "live"))]
    pub fn with_mock(count: usize) -> AppState {
        attachment::picker::note_test_harness();
        let mut state = Self::with_backend_and_store(mock_backend(count), None);
        state.stream = false;
        state.wizard.auto_scan = false;
        state
    }

    /// A state over an explicit backend and event channel: the live integration
    /// test scripts a backend here (the binary picks one in `choose_backend`).
    /// Media requests and cancellations are visible to the caller's backend.
    ///
    /// No UI-state store: a test must not read or write the developer's real
    /// `ui-state.json` (and the constructor does not resolve one).
    pub fn with_backend_for_test(
        backend: Rc<dyn Backend>,
        events: Option<Receiver<BackendEvent>>,
    ) -> AppState {
        attachment::picker::note_test_harness();
        AppState::with_backend_and_store((backend, events), None)
    }

    /// A scripted backend over an explicit UI-state store (`ui-state.json`):
    /// the restart test uses it to prove the local read floors and the last chat
    /// round-trip. The path is a throwaway file chosen by the test.
    pub fn with_backend_for_test_at(
        backend: Rc<dyn Backend>,
        store: std::path::PathBuf,
    ) -> AppState {
        attachment::picker::note_test_harness();
        AppState::with_backend_and_store((backend, None), Some(store))
    }

    /// A mock state that persists its last opened chat to `path`: the launch
    /// test uses it to restart the app against the same store.
    #[cfg(not(feature = "live"))]
    pub fn with_mock_and_store(count: usize, path: std::path::PathBuf) -> AppState {
        attachment::picker::note_test_harness();
        let mut state = AppState::with_backend_and_store(mock_backend(count), Some(path));
        state.stream = false;
        state.wizard.auto_scan = false;
        state
    }

    /// A mock state whose versioned settings store lives at `path`: the restart
    /// test for P7's persisted MRU order loads a second state from the same file.
    #[cfg(not(feature = "live"))]
    pub fn with_mock_and_settings(count: usize, path: std::path::PathBuf) -> AppState {
        let mut state = AppState::with_mock(count);
        state.settings = crate::settings::Settings::load_from(&path);
        state.restore_recent();
        state.restore_search_filters();
        state
    }

    /// The launch selection: the last chat this store remembers when it is
    /// still in the inbox, else the first row (Beeper's pinned-first order).
    fn with_backend_and_store(
        (backend, events): (Rc<dyn Backend>, Option<Receiver<BackendEvent>>),
        store: Option<std::path::PathBuf>,
    ) -> AppState {
        Self::with_backend_and_store_photos((backend, events), store, true)
    }

    fn with_backend_and_store_photos(
        (backend, events): (Rc<dyn Backend>, Option<Receiver<BackendEvent>>),
        store: Option<std::path::PathBuf>,
        photos: bool,
    ) -> AppState {
        let chats = backend.chats();
        let accounts = backend.accounts();
        let account_name = backend.account_name();
        #[cfg(feature = "live")]
        let _ = photos;
        // Procedural photos are mock data: the field does not exist in a live
        // build, so the flag is only read here.
        #[cfg(not(feature = "live"))]
        let photos = photos && !backend.is_live();
        let last_chat = store.as_deref().and_then(load_last_chat_in);
        let read_floors = store
            .as_deref()
            .map(load_read_floors_in)
            .unwrap_or_default();
        let selected = last_chat
            .as_ref()
            .filter(|id| chats.iter().any(|c| &c.id == *id))
            .cloned()
            .or_else(|| chats.first().map(|c| c.id.clone()))
            .unwrap_or_default();
        let timeline = if selected.is_empty() {
            Vec::new()
        } else {
            backend.open_chat(&selected)
        };
        let mut composer = TextEdit::new("");
        // A read-only account must not open on a caret: the field is not
        // focused, so the "Read-only account" placeholder stays visible.
        composer.focused = live_can_compose(&backend);
        // The mock stream is fixture traffic; a live build has no stream at all.
        #[cfg(not(feature = "live"))]
        let stream = std::env::var_os("BOOPLET_STREAM").is_some() && !backend.is_live();
        let now = crate::util::now_secs();
        let mut state = AppState {
            backend,
            events,
            waker: None,
            pending_live: false,
            chats,
            accounts,
            account_name,
            selected: selected.clone(),
            timeline,
            pages: 0,
            loading_older: false,
            composer,
            switcher: TextEdit::new(""),
            switcher_open: false,
            switcher_active: 0,
            new_chat: NewChat::default(),
            forward: crate::forward::ForwardPicker::default(),
            fav_drag: None,
            fav_swallow_press: false,
            filter: InboxFilter::All,
            compact_list_viewed: false,
            cursor: None,
            fresh_rows: std::collections::HashSet::new(),
            #[cfg(not(feature = "live"))]
            photos: if photos { photos::photos() } else { Vec::new() },
            media: crate::media_live::MediaState::new(),
            inbox_avatar_window: None,
            media_since: None,
            media_first_painted: false,
            opened_chats: 0,
            lightbox: None,
            viewer: crate::media_viewer::Viewer::new(),
            voice: crate::media_voice::VoicePlay::default(),
            audio: crate::media_audio::AudioEngine::fake(),
            external: Box::new(crate::media_video::FakeExternal::default()),
            media_handoff_dir: None,
            media_save_dir: None,
            picker: crate::emoji::Picker::default(),
            completion: crate::emoji::Completion::default(),
            mention: crate::mention::Picker::default(),
            members: Vec::new(),
            mode: None,
            staged: None,
            staged_more: Vec::new(),
            file_picker: Box::new(attachment::FakePicker::default()),
            attach_decoder: None,
            drop_hover: false,
            upload: None,
            pending_attach: None,
            pending_save: None,
            attach_menu: false,
            attach_seq: 0,
            scroll_at: Live::new([0.0, 0.0]),
            scroll_thumb: Live::new([2.5, 0.0, 6.0, 0.0]),
            scroll_geo: Live::new([0.0, 0.0, 1.0, 0.0]),
            scroll_thumb_alpha: Live::new(0.0),
            show_latest: false,
            at_top: false,
            last_prepend: 0.0,
            #[cfg(not(feature = "live"))]
            stream,
            #[cfg(not(feature = "live"))]
            stream_at: 0.0,
            #[cfg(not(feature = "live"))]
            stream_seq: 0,
            tick: None,
            lab: false,
            toasts: Vec::new(),
            now,
            actions_msg: None,
            row_menu: None,
            fresh_after: i64::MAX,
            expanded_reactions: std::collections::HashSet::new(),
            menus: crate::timeline_menu::Menus::default(),
            typing: crate::timeline_typing::Typing::default(),
            typing_sent: None,
            read_sent: crate::read_policy::Markers::default(),
            read_due: None,
            at_bottom: false,
            read_visible_end: None,
            flash: None,
            flash_until: 0.0,
            live_error: None,
            width: WIDE_AT,
            height: 900.0,
            drawn_width: 0.0,
            drawn_height: 0.0,
            frame_known: false,
            sent: HashMap::new(),
            drafts: HashMap::new(),
            divider: None,
            divider_chat: None,
            load_read_through: None,
            read_floors,
            last_frame: 0.0,
            booted: false,
            wizard: Wizard::new(),
            help: false,
            settings: crate::settings::Settings::memory(),
            recent: Vec::new(),
            recent_at: 0,
            info_open: false,
            search: crate::search_state::Search::new(),
            info_media: crate::info_panel::SharedMedia::default(),
            context_hit: None,
            pending_context: None,
            loading_newer: false,
            context_at_end: false,
            new_chat_books: HashMap::new(),
            desktop: Box::new(crate::notify::Noop),
            window_focused: true,
            window_visible: true,
            tray: Box::new(crate::tray::NoopTray),
            tray_active: false,
            tray_menu_key: None,
            handle: None,
            window_handle: None,
            autostart_dir: None,
            last_decision: None,
            ui_state: store,
            last_chat,
        };
        state.note_recent(&selected);
        // The launch chat is a visit too: a mock page can compute its divider
        // now; a live page waits for its first `TimelineReadPosition`/`Reset`.
        state.begin_visit();
        state
    }

    // -- derived state ------------------------------------------------------

    pub fn wide(&self) -> bool {
        self.width >= WIDE_AT
    }

    /// The narrow layout's current page: the open chat covers the inbox, unless
    /// the reader went back to the list (or no chat is open).
    pub fn compact_showing_chat(&self) -> bool {
        !self.selected.is_empty() && !self.compact_list_viewed
    }

    /// Whether Escape/Alt+Left/the back button has a page to return to. At a wide
    /// width the sidebar and chat are both on screen, so there is no page stack.
    pub fn compact_back_available(&self) -> bool {
        !self.wide() && self.compact_showing_chat()
    }

    pub fn selected_chat(&self) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == self.selected)
    }

    pub fn chat(&self, id: &str) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == id)
    }

    /// Inbox indices that pass the current filter, in inbox order.
    pub fn filtered(&self) -> Vec<usize> {
        self.chats
            .iter()
            .enumerate()
            .filter(|(_, c)| self.filter.matches(c))
            .map(|(i, _)| i)
            .collect()
    }

    /// The rows the inbox shows, in Beeper's order: pinned first, then the
    /// newest real message. The view and the keyboard cursor share this.
    pub fn visible_ids(&self) -> Vec<String> {
        let mut rows: Vec<&Chat> = self
            .chats
            .iter()
            .filter(|c| self.filter.matches(c))
            .collect();
        rows.sort_by(|a, b| inbox_order(a, b));
        rows.into_iter().map(|c| c.id.clone()).collect()
    }

    /// The unsent text for a chat: the live composer for the open one, the
    /// stored draft otherwise. Beeper shows it as `Draft: …` in the preview.
    pub fn draft_text(&self, id: &str) -> Option<String> {
        let text = if id == self.selected {
            self.composer.text.clone()
        } else {
            self.drafts.get(id).cloned().unwrap_or_default()
        };
        let text = crate::util::one_line(&text, 140);
        if text.is_empty() { None } else { Some(text) }
    }

    pub fn unread_elsewhere(&self) -> u32 {
        self.chats
            .iter()
            .filter(|c| c.id != self.selected && c.unread > 0 && !c.archived)
            .count() as u32
    }

    /// Ctrl+K results, best first. Empty query = the recent chats.
    pub fn matches(&self) -> Vec<usize> {
        let q = self.switcher.text.trim().to_lowercase();
        if q.is_empty() {
            return self
                .chats
                .iter()
                .enumerate()
                .filter(|(_, c)| !c.archived)
                .take(7)
                .map(|(i, _)| i)
                .collect();
        }
        let mut scored: Vec<(i32, usize)> = self
            .chats
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let name = fuzzy(&q, &c.name);
                let preview = fuzzy(&q, &c.preview).map(|s| s - 20);
                let net = fuzzy(&q, c.network.label()).map(|s| s - 10);
                let best = [name, preview, net].into_iter().flatten().max();
                best.map(|s| (s, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().take(7).map(|(_, i)| i).collect()
    }

    /// The account accepts every write the UI offers. A live account needs the
    /// off-by-default `live-write` feature *and* a backend with a write path;
    /// the mock is always writable. A `live` build without it stays read-only:
    /// the composer, reactions, inbox actions and edits all refuse through this
    /// one predicate.
    pub fn can_write(&self) -> bool {
        if self.backend.is_live() {
            cfg!(feature = "live-write") && self.backend.can_send()
        } else {
            self.backend.can_send()
        }
    }

    /// The composer may send. Same gate as [`AppState::can_write`], plus the
    /// context-window rule: a search hit from months ago is read-only, because a
    /// send there would land in a view that is not the live tail.
    pub fn can_compose(&self) -> bool {
        self.context_hit.is_none() && self.pending_context.is_none() && self.can_write()
    }

    /// The account may add or remove a reaction.
    ///
    /// A live `live-write` build toggles the user's own reaction through the
    /// same gated module as text (the `m.reaction` annotation, or a redaction
    /// of that account's own reaction event). Every other live build keeps
    /// reactions read-only, so the UI does not offer the action there; the mock
    /// applies reactions locally and stays writable. `com.beeper.room_features`
    /// is the network half: a bridge that advertises no reactions (`reaction`
    /// absent or `0`) greys the picker out in every build.
    pub fn can_react(&self) -> bool {
        self.can_write() && self.caps().react
    }

    /// The open chat's `com.beeper.room_features`. A missing chat or a native
    /// Matrix room (no event) allows everything, so a gate never disables an
    /// action by accident.
    pub fn caps(&self) -> booplet_core::features::RoomCapabilities {
        self.selected_chat()
            .map_or_else(Default::default, |chat| chat.caps)
    }

    /// Why replying is unavailable in the open chat, or `None` when it is
    /// offered. The menu shows this as the disabled item's reason and the
    /// handler toasts the same sentence.
    pub fn reply_block(&self) -> Option<&'static str> {
        (!self.caps().reply).then_some("Replies are not supported in this chat")
    }

    /// Why editing `msg` is unavailable, or `None` when the menu may offer it.
    ///
    /// The network gates the action (`edit`), and a bridge that advertises
    /// `edit_max_age` cannot edit an older message. A message with no text has
    /// nothing to put in the composer (the handler keeps its own toast for the
    /// read-only build).
    pub fn edit_block(&self, msg: &Msg) -> Option<&'static str> {
        let caps = self.caps();
        if !caps.edit {
            return Some("Editing is not supported in this chat");
        }
        if !fresh_enough(msg.ts, caps.edit_max_age_secs) {
            return Some("This message is too old to edit");
        }
        (msg.redacted || msg.body.trim().is_empty()).then_some("Nothing to edit on this message")
    }

    /// Why deleting `msg` is unavailable ([`Self::edit_block`]'s delete half:
    /// `delete` and `delete_max_age`).
    pub fn delete_block(&self, msg: &Msg) -> Option<&'static str> {
        let caps = self.caps();
        if !caps.delete {
            return Some("Deleting is not supported in this chat");
        }
        if !fresh_enough(msg.ts, caps.delete_max_age_secs) {
            return Some("This message is too old to delete");
        }
        None
    }

    /// Whether this network accepts one attach kind. Booplet sends a voice
    /// note as `m.audio`, so the Voice item follows the audio capability (the
    /// MSC3245 `voice` pseudo-type is not used yet).
    pub fn supports_attach(&self, kind: AttachKind) -> bool {
        let files = self.caps().files;
        match kind {
            AttachKind::Photo => files.image.send,
            AttachKind::File => files.file.send,
            AttachKind::Voice => files.audio.send,
        }
    }

    /// Why the attach menu may not offer `kind`, or `None`.
    pub fn attach_block(&self, kind: AttachKind) -> Option<&'static str> {
        (!self.supports_attach(kind)).then_some("This chat does not accept that attachment")
    }

    /// Why the attach button is unavailable, or `None` when at least one kind
    /// can be staged and the build can send.
    pub fn attach_button_block(&self) -> Option<&'static str> {
        if !self.can_compose() {
            return Some("This build cannot send");
        }
        if !AttachKind::ALL
            .iter()
            .any(|kind| self.supports_attach(*kind))
        {
            return Some("This chat does not accept attachments");
        }
        None
    }

    /// The attach button: the composer may write and at least one kind is
    /// accepted.
    pub fn can_attach_any(&self) -> bool {
        self.attach_button_block().is_none()
    }

    /// Whether `kind`'s caption goes as an MSC2530 caption in one event
    /// (`true`) or as a separate `m.text` after the file (`false`).
    pub fn caption_supported(&self, kind: AttachKind) -> bool {
        let files = self.caps().files;
        match kind {
            AttachKind::Photo => files.image.caption,
            AttachKind::File => files.file.caption,
            AttachKind::Voice => files.audio.caption,
        }
    }

    // -- update -------------------------------------------------------------

    pub fn update(&mut self, msg: AppMsg, tx: &mut Tx) {
        match msg {
            AppMsg::Boot => self.booted = true,
            AppMsg::Select(id) => self.select(&id, tx),
            AppMsg::Cycle(step) => self.cycle(step, tx),
            AppMsg::Filter(filter) => {
                self.filter = filter;
                if self
                    .cursor
                    .as_deref()
                    .is_some_and(|id| self.visible_ids().iter().all(|v| v != id))
                {
                    self.cursor = None;
                }
                self.ensure_visible(tx);
            }
            AppMsg::Cursor(step) => self.cursor_step(step, tx),
            AppMsg::OpenCursor => {
                if let Some(id) = self.cursor.clone() {
                    self.select(&id, tx);
                    // Enter from the list keeps the list's keyboard mode: the
                    // cursor stays put and typing is routed to the composer by
                    // the list's own key handler.
                    self.composer.focused = false;
                    tx.focus(ChatRowKey::new(&id).as_str(), false);
                }
            }
            AppMsg::Archive(id) => self.archive_chat(&id, tx, false),
            AppMsg::ArchiveCurrent => {
                let id = self.selected.clone();
                if !id.is_empty() {
                    // The open chat stays open (and selected) so a second
                    // Ctrl+E unarchives it: this chord toggles the chat in front
                    // of the reader, unlike a row's archive which keeps a row
                    // selected for the list's cursor.
                    self.archive_chat(&id, tx, true);
                }
            }
            AppMsg::ToggleArchiveSpace => {
                // The inbox's two spaces; a per-network filter is an Inbox
                // breakdown, so Ctrl+; always lands on one of the two spaces.
                let next = if self.filter == InboxFilter::Archived {
                    InboxFilter::All
                } else {
                    InboxFilter::Archived
                };
                self.filter = next;
                if self
                    .cursor
                    .as_deref()
                    .is_some_and(|id| self.visible_ids().iter().all(|v| v != id))
                {
                    self.cursor = None;
                }
                self.ensure_visible(tx);
            }
            AppMsg::FocusInbox => {
                // Narrow: bring the inbox root back over the chat first; the
                // list is focusable, so the next ↑/↓ walks it and Enter opens.
                if !self.wide() {
                    self.compact_list_viewed = true;
                }
                // The cursor starts on the open chat, so Enter reopens it and
                // Menu opens that row's menu before an arrow has moved it.
                if self.cursor.is_none() && !self.selected.is_empty() {
                    self.cursor = Some(self.selected.clone());
                }
                self.composer.focused = false;
                tx.focus_when_shown(crate::keys::ChatListKey::raw().as_str(), false);
            }
            AppMsg::CompactBack => {
                if !self.wide() {
                    self.compact_list_viewed = true;
                    self.composer.focused = false;
                    tx.focus_when_shown(crate::keys::ChatListKey::raw().as_str(), false);
                }
            }
            AppMsg::RowMenu(Some(id)) => {
                self.row_menu = Some(id.clone());
                // The menu's first item takes focus, so arrows and Return walk
                // it without a pointer. `when_shown`: it mounts this commit.
                tx.focus_when_shown(
                    crate::keys::RowMenuItemKey::new(format!("{id}-open")).as_str(),
                    true,
                );
            }
            AppMsg::RowMenu(None) => {
                if let Some(id) = self.row_menu.take() {
                    // Focus goes back where the menu came from: the row, or the
                    // list when the action removed it from this filter.
                    let visible = self.visible_ids().iter().any(|v| v == &id);
                    let key = if visible {
                        crate::keys::ChatRowKey::new(&id).to_string()
                    } else {
                        // The action removed the row from this filter: focus the
                        // cursor row it left behind (the list's next selection).
                        // A chat switch in the same change focused the composer
                        // through its model, which would win, so clear that too.
                        self.composer.focused = false;
                        self.cursor.clone().map_or_else(
                            || crate::keys::ChatListKey::raw().to_string(),
                            |cursor| crate::keys::ChatRowKey::new(&cursor).to_string(),
                        )
                    };
                    tx.focus_when_shown(key, true);
                }
            }
            AppMsg::JumpUnread => self.jump_unread(tx),
            AppMsg::ArchiveAllRead => self.archive_all_read(tx),
            AppMsg::MarkUnreadCurrent => {
                let id = self.selected.clone();
                if !id.is_empty() {
                    self.mark_unread(&id);
                    self.toast("Marked unread".into());
                }
            }
            AppMsg::Pin(id) => self.pin_chat(&id),
            AppMsg::Mute(id) => self.mute_chat(&id),
            AppMsg::MarkUnread(id) => self.mark_unread(&id),
            AppMsg::Leave(id) => self.leave_chat(&id, tx),
            AppMsg::OpenSwitcher => self.open_switcher(),
            AppMsg::CloseSwitcher => self.close_switcher(),
            AppMsg::SwitcherChanged => self.switcher_active = 0,
            AppMsg::SwitcherMove(step) => {
                let n = self.matches().len();
                if n > 0 {
                    let next = self.switcher_active as i32 + step;
                    self.switcher_active = next.clamp(0, n as i32 - 1) as usize;
                }
            }
            AppMsg::SwitcherAccept => {
                if let Some(&i) = self.matches().get(self.switcher_active) {
                    let id = self.chats[i].id.clone();
                    self.select(&id, tx);
                }
            }
            AppMsg::NewChat(msg) => self.new_chat_msg(msg, tx),
            AppMsg::Forward(msg) => self.forward_msg(msg, tx),
            AppMsg::Favourite(msg) => self.favourite_msg(msg, tx),
            AppMsg::Send => self.send(tx),
            AppMsg::DraftChanged => {
                let draft = !self.composer.text.trim().is_empty();
                let id = self.selected.clone();
                if let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) {
                    chat.draft = draft;
                }
                // Keep the stored draft in step so the row preview can show the
                // text after switching chats (Beeper syncs drafts across devices).
                if draft {
                    self.drafts.insert(id, self.composer.text.clone());
                } else {
                    self.drafts.remove(&id);
                }
                self.note_typing(draft);
            }
            AppMsg::LoadOlder => self.load_older(),
            AppMsg::LoadNewer => self.load_newer(),
            AppMsg::BackToLatest => self.back_to_latest(tx),
            AppMsg::ReloadHistory(id) => self.reload_history(&id, tx),
            AppMsg::OpenLightbox(id) => {
                self.update(AppMsg::Media(crate::media_viewer::MediaMsg::Open(id)), tx)
            }
            AppMsg::CloseLightbox => {
                crate::media_viewer::close(self, tx);
            }
            AppMsg::Media(msg) => crate::media_viewer::apply(self, msg, tx),
            AppMsg::React {
                chat_id,
                msg_id,
                emoji,
            } => self.react(&chat_id, &msg_id, &emoji),
            #[cfg(not(feature = "live"))]
            AppMsg::StreamTick => self.stream_tick(),
            AppMsg::Backend(event) => self.backend_event(event, tx),
            AppMsg::MediaLoaded { key, bytes } => {
                // A file save asked for an original, not a texture: write it and
                // stop before the image path can call a PDF an invalid picture.
                if crate::file_save::loaded(self, &key, &bytes) {
                    return;
                }
                // A voice note is not a texture: hand the blob to the audio
                // engine before the image path can call it an invalid picture.
                // An `audio:` key with no pending fetch is a note whose chat
                // left; it is dropped, never decoded as a picture.
                if key.starts_with("audio:") {
                    if let Some(id) = self.audio.loaded(&key, &bytes) {
                        crate::media_viewer::voice_loaded(self, &id, tx);
                    }
                    return;
                }
                let viewer = self.viewer.loaded(&key, &bytes);
                let painted = self.media.loaded(&key, &bytes);
                if painted || viewer {
                    tx.animated();
                }
                if painted
                    && !self.media_first_painted
                    && self.media_since.is_some()
                    && !key.starts_with("avatar:")
                    && !key.starts_with("view:")
                {
                    self.media_first_painted = true;
                    if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_some() {
                        let ms = self
                            .media_since
                            .map(|t| t.elapsed().as_millis())
                            .unwrap_or(0);
                        eprintln!("media: first picture painted {ms} ms after the chat open");
                    }
                }
                // A full screen holds more pictures than the in-flight cap: the
                // first delivery makes room for the next one.
                if painted {
                    self.repump_media();
                }
                // The sidebar's avatars fetch in the same batches, and a delivery
                // is the slot that lets the next one start.
                self.replan_inbox_avatars();
                // The new-chat dialog's contact avatars share the cap too.
                self.plan_new_chat_avatars();
                if self.backend.is_live() && key.starts_with("avatar:") {
                    // The row paints a new texture; make the commit visible even
                    // if the delivery did not decode (a headless test's no-decoder
                    // path still resolves the bookkeeping).
                    tx.animated();
                }
            }
            AppMsg::MediaFailed { key } => {
                if crate::file_save::failed(self, &key) {
                    return;
                }
                if self.audio.failed(&key) {
                    let why = self
                        .audio
                        .last_error
                        .clone()
                        .unwrap_or_else(|| "Could not load that voice note".into());
                    self.toast(why);
                    return;
                }
                self.media.failed(&key);
                // A filmstrip texture that failed is the viewer's (it is a
                // `view:thumb:` key), not the timeline's: remember it there so
                // the strip keeps its blurhash instead of retrying every frame.
                self.viewer.thumb_failed(&key);
                // A failure is also a slot: ask for the next picture in the
                // window instead of leaving it queued behind a dead request.
                self.repump_media();
                self.replan_inbox_avatars();
                self.plan_new_chat_avatars();
            }
            AppMsg::Toast(text) => self.toast(text),
            AppMsg::ExpireToasts => {
                let now = self.last_frame;
                self.toasts.retain(|t| t.until > now);
            }
            AppMsg::TogglePicker => self.toggle_picker(tx),
            AppMsg::PickerText(text) => {
                self.picker.push_text(&text);
                self.picker_active_changed(tx);
            }
            AppMsg::PickerBackspace => {
                self.picker.pop_query();
                self.picker_active_changed(tx);
            }
            AppMsg::PickerMove { dx, dy, columns } => {
                self.picker.move_by(dx, dy, columns);
                self.picker_active_changed(tx);
            }
            AppMsg::PickerAccept => self.accept_picker(tx),
            AppMsg::PickerPick(index) => {
                self.picker.active = index;
                self.accept_picker(tx);
            }
            AppMsg::PickerClose => self.close_picker(tx),
            AppMsg::PickerCategory(group) => {
                self.picker.group = group;
                // A tab always shows that tab's grid: a stale query would keep ranking hits
                // and the click would look dead.
                self.picker.query.clear();
                self.picker.active = 0;
                self.picker_active_changed(tx);
            }
            AppMsg::PickerTone(i) => {
                if let Some(tone) = crate::emoji::TONES.get(i) {
                    self.picker.tone = *tone;
                }
                self.picker_active_changed(tx);
            }
            AppMsg::ComposeChanged => self.compose_changed(tx),
            AppMsg::CompletionMove(step) => self.completion.move_by(step),
            AppMsg::CompletionAccept => self.accept_completion(tx),
            AppMsg::CompletionClose => self.completion.close(),
            AppMsg::MentionMove(step) => self.mention.move_by(step),
            AppMsg::MentionAccept => self.accept_mention(tx),
            AppMsg::MentionClose => self.mention.close(),
            AppMsg::ReplyTo {
                sender,
                excerpt,
                msg_id,
            } => self.start_reply(sender, excerpt, msg_id),
            AppMsg::EditMessage(id) => self.start_edit(&id),
            AppMsg::CancelMode => self.cancel_mode(),
            AppMsg::ToggleAttach => {
                self.attach_menu = !self.attach_menu;
                self.completion.close();
                if self.attach_menu {
                    self.picker.open = false;
                    // The menu is a focused layer: its first item takes focus, so
                    // arrows rove the kinds and Space/Return stage one without a
                    // pointer. `when_shown`: it mounts this commit (booplet-x0u.4).
                    tx.focus_when_shown(crate::keys::AttachOptionKey::new("0").as_str(), true);
                } else {
                    // Escape (the layer) and a second press both land here, so a
                    // closed menu always hands the keyboard back to the composer.
                    self.focus_composer(tx);
                }
            }
            AppMsg::StageAttach(kind) => self.stage_attach(kind, tx),
            AppMsg::RemoveAttach => {
                self.staged = None;
                self.staged_more.clear();
                self.upload = None;
                self.focus_composer(tx);
            }
            AppMsg::DropHover(over) => {
                if self.drop_hover != over {
                    self.drop_hover = over;
                    tx.animated();
                }
            }
            AppMsg::Submit => self.submit(tx),
            AppMsg::ShowActions(id) => self.actions_msg = id,
            AppMsg::SelectMessage(step) => self.select_message(step, tx),
            AppMsg::MessageActions => self.message_actions(tx),
            AppMsg::ReplyLast => self.reply_last(tx),
            AppMsg::CopySelected => self.copy_selected(tx),
            AppMsg::OpenSelectedMedia => self.open_selected_media(tx),
            AppMsg::SaveFile(id) => crate::file_save::save(self, &id),
            AppMsg::SaveSelected => self.save_selected(),
            AppMsg::OpenSelectedLink => self.open_selected_link(tx),
            AppMsg::JumpTo(id) => self.jump_to(&id, tx),
            AppMsg::DeleteLocally(id) => self.delete_locally(&id),
            AppMsg::ExpandReactions(id) => {
                if !self.expanded_reactions.remove(&id) {
                    self.expanded_reactions.insert(id);
                }
            }
            AppMsg::MessageMenu(id) => {
                self.menus.message = id;
                self.menus.picker = None;
                self.menus.reactors = None;
                if let Some(id) = self.menus.message.as_deref() {
                    self.actions_msg = Some(id.to_string());
                    // The menu opens on its first item, so the Menu key, the
                    // toolbar chord and a right-click all land in a focused
                    // menu: arrows move, Return presses (booplet-x0u).
                    let key = crate::timeline_menu::first_item_key(self.can_react(), id);
                    tx.focus_when_shown(crate::keys::MessageMenuItemKey::new(key).as_str(), true);
                }
            }
            AppMsg::ReactionPicker(id) => {
                if !self.can_react() {
                    return;
                }
                self.menus.picker = id;
                self.menus.message = None;
                self.menus.reactors = None;
                if let Some(id) = self.menus.picker.as_deref() {
                    tx.focus_when_shown(
                        crate::keys::ReactionPickerCellKey::new(format!(
                            "{id}-{}",
                            crate::timeline_menu::QUICK[0]
                        ))
                        .as_str(),
                        true,
                    );
                }
            }
            AppMsg::OpenReactors {
                msg_id,
                emoji,
                pinned,
            } => {
                let already = self
                    .menus
                    .reactors
                    .as_ref()
                    .is_some_and(|r| r.msg_id == msg_id && r.emoji == emoji);
                // Hover must not replace a pinned list; a secondary press pins
                // the one it names.
                if !already || pinned {
                    self.menus.reactors = Some(crate::timeline_menu::Reactors {
                        msg_id,
                        emoji,
                        pinned,
                    });
                }
            }
            AppMsg::CloseReactors => self.menus.reactors = None,
            AppMsg::ShowSource(id) => {
                self.menus.source = id;
                self.menus.message = None;
            }
            AppMsg::CopyMessage { msg_id, link } => self.copy_message(&msg_id, link, tx),
            AppMsg::Typing { chat_id, names } => {
                if chat_id == self.selected {
                    self.typing.show(names, self.last_frame);
                }
            }
            AppMsg::Retry(id) => self.retry(&id),
            AppMsg::Wizard(msg) => self.apply_wizard(msg),
            AppMsg::Help(open) => self.set_help(open, tx),
            AppMsg::CycleRecent(step) => self.cycle_recent(step, tx),
            AppMsg::CycleUnread(step) => self.cycle_unread(step, tx),
            AppMsg::Settings(msg) => self.apply_settings(msg, tx),
            AppMsg::Info(msg) => crate::info_panel::apply(self, msg, tx),
            AppMsg::Search(msg) => self.apply_search(msg, tx),
        }
    }

    /// One place for the settings surface's effects. The surface owns its own
    /// state; the app owns what a change means outside it — a palette
    /// crossfade, an account leaving the list, the accounts surface opening
    /// above it.
    fn apply_settings(&mut self, msg: crate::settings::SettingsMsg, tx: &mut Tx) {
        use crate::settings::Effect;
        let was_open = self.settings.open;
        let tray_before = self.settings.notifications.close_to_tray;
        let effect = self.settings.apply(msg);
        if self.settings.notifications.close_to_tray != tray_before {
            // Create the icon the first time the switch goes on, remove it when
            // it goes off. Deciding at close time, not by rebuilding the app,
            // keeps a toggle instant either way.
            self.sync_tray();
        }
        match effect {
            Effect::None => {}
            Effect::Theme => {
                // Every fill, border, shadow and text colour springs on this.
                // Rune leads text's colour so a palette crossfade never dips
                // through zero contrast mid-way; nothing here snaps.
                tx.color_motion(crate::settings::THEME_SPRING);
                tx.animated();
            }
            Effect::Repaint => tx.animated(),
            Effect::Reset { clear_autostart } => {
                tx.color_motion(crate::settings::THEME_SPRING);
                tx.animated();
                self.toast("Settings reset to their defaults".into());
                if clear_autostart {
                    self.sync_autostart(false);
                }
            }
            Effect::Autostart(on) => self.sync_autostart(on),
            Effect::Toast(text) => self.toast(text),
            Effect::ManageAccounts => self.update(AppMsg::Wizard(WizardMsg::Open), tx),
            Effect::RemoveAccount(id) => self.remove_account(&id),
        }
        if self.settings.open != was_open {
            // Focus follows the layer, as it does for the shortcut sheet: the
            // close button while the surface is up, the draft when it goes away.
            if self.settings.open {
                self.composer.focused = false;
                self.picker.open = false;
                self.completion.close();
                self.attach_menu = false;
                tx.focus(crate::keys::SettingsCloseKey::raw().as_str(), false);
            } else {
                self.composer.focused = true;
                tx.focus(ComposerKey::raw().as_str(), false);
            }
        }
    }

    /// Remove an account (mock only). The live account list comes from the
    /// server's `com.beeper.bridge_state`; a local delete there would be
    /// overwritten by the next sync, and unlinking a real network is a bridge
    /// action Beeper itself owns.
    fn remove_account(&mut self, id: &str) {
        if self.backend.is_live() {
            self.toast("Accounts are unlinked in Beeper itself".into());
            return;
        }
        #[cfg(feature = "live")]
        let _ = id;
        #[cfg(not(feature = "live"))]
        {
            let Some(pos) = self
                .accounts
                .iter()
                .position(|account| crate::view::accounts::row_id(account) == id)
            else {
                return;
            };
            let account = self.accounts.remove(pos);
            let name = crate::view::accounts::network_label(&account);
            self.toast(format!("Removed {name} (mock)"));
        }
    }

    /// One place for the wizard's effects: the sheet changes its own state, the
    /// app owns what a finished login means (a new row, a toast) and how a
    /// live sign-in step reaches the backend.
    fn apply_wizard(&mut self, msg: WizardMsg) {
        // The sheet's mode follows the backend that is actually in place. Set
        // before every apply, so a wizard built while the placeholder was up
        // switches to live the moment the real backend lands.
        self.wizard.live = self.backend.is_live();
        let effect = self.wizard.apply(msg, &self.accounts);
        self.apply_wizard_effect(effect);
    }

    fn apply_wizard_effect(&mut self, effect: WizardEffect) {
        match effect {
            WizardEffect::None => {}
            WizardEffect::Toast(text) => self.toast(text),
            #[cfg(not(feature = "live"))]
            WizardEffect::Connected {
                network,
                label,
                name,
            } => {
                let id = format!("mock-login-{}", self.accounts.len() + 1);
                self.accounts.push(Account {
                    network,
                    display_name: name,
                    state: booplet_ui_model::model::AccountState::Connected,
                    bridge_id: format!("{}-{id}", network.id()),
                    login_id: Some(id),
                    username: None,
                    message: None,
                });
                self.toast(format!("{label} connected (mock)"));
            }
            WizardEffect::Auth(request) => {
                if !self.backend.sign_in(request) {
                    self.wizard.live = self.backend.is_live();
                    let effect = self.wizard.auth_event(AuthEvent::Failed(
                        "Sign-in isn't available in this build".into(),
                    ));
                    self.apply_wizard_effect(effect);
                }
            }
        }
    }

    /// There is no signed-in account: show the empty inbox and the sign-in
    /// sheet, with `error` as its explanation. The live build's one failure
    /// path (a session that could not open, a start that failed).
    fn require_sign_in(&mut self, error: Option<String>) {
        if self.backend.is_live() {
            // Nothing from a previous session (or any fixture) may show behind
            // the sheet.
            self.chats.clear();
            self.timeline.clear();
            self.selected.clear();
            self.account_name.clear();
            self.fresh_rows.clear();
            self.divider = None;
            self.divider_chat = None;
            self.load_read_through = None;
        }
        self.live_error = error;
        self.wizard.live = self.backend.is_live();
        self.wizard.prompt_sign_in();
    }

    pub(crate) fn select(&mut self, id: &str, tx: &mut Tx) {
        if self.select_inner(id, tx) {
            self.note_recent(id);
        }
    }

    /// The switch itself, without touching the MRU list: `cycle_recent` walks that
    /// list and must not reorder it under the cursor while it does.
    fn select_inner(&mut self, id: &str, tx: &mut Tx) -> bool {
        if self.chats.iter().all(|c| c.id != id) {
            self.close_switcher();
            return false;
        }
        self.cursor = Some(id.to_string());
        // Opening a chat in the compact layout covers the inbox with it; this is
        // the page stack's push. A wide window ignores the flag. It must happen
        // even when the chosen id is already open: the reader clicked it from
        // the list that is covering it.
        self.compact_list_viewed = false;
        if self.selected != id {
            // Keep the outgoing draft.
            let old = std::mem::take(&mut self.composer.text);
            if !old.trim().is_empty() {
                self.drafts.insert(self.selected.clone(), old);
            }
            // The rows this chat has shown are the local read floor: without
            // receipts the server cannot know, so the next visit treats them as
            // read.
            let leaving = self.selected.clone();
            self.commit_read_floor(&leaving);
            self.note_typing(false);
            // A context window belongs to the chat it was opened in.
            self.context_hit = None;
            self.pending_context = None;
            self.loading_newer = false;
            self.context_at_end = false;
            self.selected = id.to_string();
            self.pages = 0;
            self.loading_older = false;
            // The `@` picker belongs to the chat it was opened in. The members
            // come from the row fixtures at once (mock) or from the open room's
            // member store (live); a live answer arrives as
            // `BackendEvent::Members` and keeps the same chat check.
            self.mention.close();
            self.members = self.backend.members(id);
            self.plan_member_avatars();
            self.backend.request_members(id);
            // The info panel's shared-media pass belongs to the chat it was
            // started for: a switch while the panel is open restarts it.
            if self.info_open {
                self.info_media_start();
            }
            // Popovers belong to the chat they were opened in.
            self.menus.close();
            self.forward.close();
            self.fav_drag = None;
            self.row_menu = None;
            self.typing.clear();
            // The lightbox belongs to the conversation it was opened in, and a
            // voice note from it stops when its chat goes away.
            crate::media_viewer::close(self, tx);
            // A live note still downloading belongs to the chat that is going
            // away: cancel the fetch, then stop the sound.
            if let Some(key) = self.audio.pending_key().map(str::to_owned) {
                let backend = std::rc::Rc::clone(&self.backend);
                backend.cancel_media(&key);
            }
            self.voice.stop();
            self.audio.stop();
            self.at_top = false;
            self.show_latest = false;
            // The read marker belongs to the chat it was scheduled in: a switch
            // cancels it rather than marking the new chat read on the old
            // deadline. The visible-row bound is the outgoing viewport's.
            self.at_bottom = false;
            self.read_due = None;
            self.read_visible_end = None;
            // The outgoing chat's media is no longer visible: abort its fetches
            // (the LRU keeps what already decoded).
            for key in self.media.leave() {
                self.backend.cancel_media(&key);
            }
            // Probe 8: time from the chat switch to the first decoded picture.
            self.media_since = Some(std::time::Instant::now());
            self.media_first_painted = false;
            self.opened_chats = self.opened_chats.wrapping_add(1);
            if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_some() {
                eprintln!(
                    "ui: opened chat #{} (room {:08x})",
                    self.opened_chats,
                    (crate::util::hash64(id) >> 32) as u32
                );
            }
            self.timeline = self.open_timeline(id);
            // A new visit: decide now which rows were unread when it loaded.
            self.begin_visit();
            // The header photo belongs to the chat, not to a timeline row:
            // fetch it now, so it arrives with the first messages even in the
            // compact layout (where the inbox row that shares it is unmounted).
            self.plan_header_avatar();
            // The mock's stand-in for a typing notice: one unread chat in three
            // shows a real participant, as the GTK pane did. It expires on the
            // frame clock; the live adapter supplies real lists instead.
            if !self.backend.is_live()
                && let Some(chat) = self.chats.iter().find(|c| c.id == id)
                && chat.unread > 0
                && crate::util::hash64(id) % 3 == 0
            {
                let who = chat
                    .member_names
                    .first()
                    .cloned()
                    .or_else(|| (!chat.is_dm).then(|| chat.name.clone()))
                    .unwrap_or_else(|| chat.name.clone());
                self.typing.show(vec![who], self.last_frame);
            }
            // A page that was already there arrives still: only messages newer
            // than the moment the chat opened animate in.
            self.fresh_after = crate::util::now_secs();
            let draft = self.drafts.get(id).cloned().unwrap_or_default();
            self.composer = TextEdit::new(draft);
            self.composer.focused = self.can_compose();
            self.composer.focus = self.composer.text.len();
            self.composer.anchor = self.composer.focus;
            if let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) {
                chat.unread = 0;
                chat.mention = false;
            }
            self.now = crate::util::now_secs();
            // A fresh chat starts at its end; one viewport per chat means no
            // programmatic scroll that could cancel a held press.
            let _ = tx;
            // The next launch opens this chat (ui-state), with the floors of
            // every chat visited so far.
            self.save_ui_state();
        }
        // Opening a chat here reads it: a note that still asks for attention is
        // stale (booplet-48e). Best effort — the notifier may hold none.
        self.desktop.withdraw(id);
        self.close_switcher();
        true
    }

    /// Resume the switcher's MRU walk from the settings store (P7). A stored id
    /// that is no longer in the account (removed, another login) is dropped
    /// rather than reopened, and the chat this session opened on becomes the
    /// newest entry — the two stores cannot disagree about "where I was".
    fn restore_recent(&mut self) {
        let mut recent: Vec<String> = self
            .settings
            .recent
            .iter()
            .filter(|id| self.chats.iter().any(|c| &c.id == *id))
            .cloned()
            .collect();
        recent.retain(|id| id != &self.selected);
        if !self.selected.is_empty() {
            recent.insert(0, self.selected.clone());
        }
        recent.truncate(RECENT_MAX);
        self.recent = recent;
        self.recent_at = 0;
    }

    /// Apply the global search layer's saved chips (booplet-qql). The time
    /// anchor is deliberately not restored: the layer re-anchors it when it
    /// opens, so "past week" does not creep between launches.
    fn restore_search_filters(&mut self) {
        self.search.network = self.settings.search.network;
        self.search.kind = self.settings.search.kind;
        self.search.time = self.settings.search.time;
    }

    /// Write the layer's chips through the versioned settings store.
    pub(crate) fn persist_search_filters(&mut self) {
        self.settings
            .set_search_filters(crate::settings::SearchFilters {
                network: self.search.network,
                kind: self.search.kind,
                time: self.search.time,
            });
    }

    /// Remember `id` as the newest entry of the MRU list (⌃⇥ walks it) and reset the
    /// walk to the top, because a plain switch is a new starting point. The list is
    /// persisted in the versioned settings store (P7), not the legacy
    /// `ui-state.json`.
    fn note_recent(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        self.recent.retain(|v| v != id);
        self.recent.insert(0, id.to_string());
        if self.recent.len() > RECENT_MAX {
            self.recent.truncate(RECENT_MAX);
        }
        self.recent_at = 0;
        self.settings.remember_recent(&self.recent);
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// The last opened chat (`ui-state.json`)
// ---------------------------------------------------------------------------

/// The store Rune inherited from the GTK app: `last_chat` plus the local read
/// floors in `ui-state.json` in the core data dir. Rune keeps the same path and
/// preserves every other key, so upgrading from the GTK app keeps the open chat.
pub const UI_STATE_FILE: &str = "ui-state.json";

/// Where the last-chat store lives: an explicit `BOOPLET_UI_STATE` file, or
/// `ui-state.json` in the core data dir.
///
/// Headless tooling runs (`--snap`, `--strip`, `--trace`, `--script`, `--scene`
/// and every other offscreen mode) get no store at all: a golden must not
/// depend on the developer's chat history. Unit tests get no store either —
/// `cfg!(test)` covers a test that accidentally calls a binary constructor —
/// and no test may reach the real `ui-state.json` through this function.
pub fn ui_state_path() -> Option<std::path::PathBuf> {
    // An explicit override is the caller's own throwaway file (tests and the QA
    // harness use it), so it is honoured everywhere.
    if let Some(path) = std::env::var_os("BOOPLET_UI_STATE") {
        return Some(path.into());
    }
    if cfg!(test) || crate::settings::tooling_run() {
        return None;
    }
    booplet_core::config::Config::from_env()
        .ok()
        .map(|config| config.data_dir.join(UI_STATE_FILE))
}

/// `last_chat` from a `ui-state.json`, or `None` when the file is missing,
/// unreadable, not ours, or the user closed the chat (`last_chat: null`).
pub fn load_last_chat_in(path: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("last_chat")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// The local read floors from a `ui-state.json`: chat id → the newest event
/// this client had shown. Missing, unreadable or malformed entries are skipped;
/// a floor is UI state, never a reason to fail a launch.
pub fn load_read_floors_in(
    path: &std::path::Path,
) -> std::collections::HashMap<String, crate::unread_divider::ReadFloor> {
    let Some(value) = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    else {
        return std::collections::HashMap::new();
    };
    let Some(floors) = value.get("read_floors").and_then(|f| f.as_object()) else {
        return std::collections::HashMap::new();
    };
    floors
        .iter()
        .filter(|(id, _)| !id.is_empty())
        .filter_map(|(id, floor)| {
            Some((
                id.clone(),
                crate::unread_divider::ReadFloor {
                    id: floor.get("id")?.as_str()?.to_owned(),
                    ts: floor.get("ts")?.as_i64()?,
                },
            ))
        })
        .take(4096)
        .collect()
}

/// Write `last_chat` and the local read floors into a `ui-state.json`, keeping
/// every other key already in the file (from the GTK app or a later version).
/// Best effort: a read-only home directory must not take the UI down.
pub fn save_ui_state_in(
    path: &std::path::Path,
    chat_id: &str,
    floors: &std::collections::HashMap<String, crate::unread_divider::ReadFloor>,
) {
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({ "version": 2 }));
    let Some(map) = value.as_object_mut() else {
        return;
    };
    if !chat_id.is_empty() {
        map.insert(
            "last_chat".to_string(),
            serde_json::Value::String(chat_id.to_string()),
        );
    }
    let floors: serde_json::Map<String, serde_json::Value> = floors
        .iter()
        .map(|(id, floor)| {
            (
                id.clone(),
                serde_json::json!({ "id": floor.id, "ts": floor.ts }),
            )
        })
        .collect();
    map.insert("read_floors".to_string(), serde_json::Value::Object(floors));
    map.entry("version")
        .or_insert_with(|| serde_json::Value::from(2));
    let Ok(body) = serde_json::to_string_pretty(&value) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, format!("{body}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Write only `last_chat`, preserving any read floors already stored (the live
/// integration test and the legacy import path use this).
pub fn save_last_chat_in(path: &std::path::Path, chat_id: &str) {
    let floors = load_read_floors_in(path);
    save_ui_state_in(path, chat_id, &floors);
}

/// Pick the backend once at startup. A `live` build has exactly one backend:
/// the real account. There is no mock branch and no environment opt-out. A
/// start failure (only a runtime build error) gets an empty live backend plus
/// the sign-in sheet — never mock rows (`Choice::live_error`).
/// `AppState::can_compose` before there is an `AppState`: the same gate.
fn live_can_compose(backend: &Rc<dyn Backend>) -> bool {
    if backend.is_live() {
        cfg!(feature = "live-write") && backend.can_send()
    } else {
        backend.can_send()
    }
}

/// The fixed sentence for a reaction toggle that never reached the queue. The
/// row has already been rolled back; no server text is shown.
fn reaction_failure(removing: bool) -> String {
    if removing {
        "Could not remove your reaction — try again".into()
    } else {
        "Could not add your reaction — try again".into()
    }
}

/// Whether the real window should defer session/photo setup to `on_ready`.
///
/// Headless QA runs warm synchronously: a golden must paint the same photos on
/// frame 0 as it always did. `BOOPLET_DEFER_START=1` forces the deferred path
/// in tooling so `--first-pixels` can measure it (QA round 2, Batch S).
#[cfg(feature = "live")]
fn defer_start() -> bool {
    true
}

#[cfg(not(feature = "live"))]
fn defer_start() -> bool {
    match std::env::var_os("BOOPLET_DEFER_START").as_deref() {
        // A/B switch for the QA harness: 1 forces the deferred path in a
        // headless run, 0 forces the eager one.
        Some(v) if v == "0" => return false,
        Some(_) => return true,
        None => {}
    }
    !crate::settings::tooling_run()
}

#[cfg(not(feature = "live"))]
fn mock_chat_count() -> usize {
    std::env::var("BOOPLET_MOCK_CHATS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1000)
}

/// The live adapter and its event channel, or the reason it could not start.
/// The error is shown by the sign-in sheet; it never carries a token or a code.
#[cfg(feature = "live")]
fn start_live() -> Result<(Rc<dyn Backend>, Option<Receiver<BackendEvent>>), String> {
    match booplet_ui_model::live::LiveBackend::start() {
        Ok(backend) => {
            let events = backend.take_events();
            Ok((Rc::new(backend), events))
        }
        Err(e) => {
            eprintln!("booplet-rune: live backend failed: {e:#}");
            Err(format!("Could not open your Beeper account: {e:#}"))
        }
    }
}

/// What startup picked, plus the error when live was chosen and failed.
struct Choice {
    backend: Rc<dyn Backend>,
    events: Option<Receiver<BackendEvent>>,
    live_error: Option<String>,
}

#[cfg(feature = "live")]
fn choose_backend() -> Choice {
    match start_live() {
        Ok((backend, events)) => Choice {
            backend,
            events,
            live_error: None,
        },
        // No mock fallback: an empty live backend keeps the read-only
        // semantics, and `live_error` opens the sign-in sheet.
        Err(error) => Choice {
            backend: Rc::new(StartingLive),
            events: None,
            live_error: Some(error),
        },
    }
}

#[cfg(not(feature = "live"))]
fn choose_backend() -> Choice {
    let (backend, events) = mock_backend(mock_chat_count());
    Choice {
        backend,
        events,
        live_error: None,
    }
}

/// The mock account with its media event channel (booplet-80y): the same
/// `BackendEvent::Media` → `MediaLoaded` path a live avatar uses, so the mock's
/// contact pictures decode and paint instead of stopping at the initials disc.
#[cfg(not(feature = "live"))]
fn mock_backend(count: usize) -> (Rc<dyn Backend>, Option<Receiver<BackendEvent>>) {
    let backend: Rc<dyn Backend> = Rc::new(MockBackend::new(count));
    let events = backend.take_events();
    (backend, events)
}

/// The live adapter's stand-in before `warm_start` runs, and the empty backend
/// when the live session could not start. It reports itself as live so a
/// read-only build never flashes an enabled composer, and it has no rows: the
/// deferred session's `ChatsReset` is the only inbox source.
struct StartingLive;

impl Backend for StartingLive {
    fn label(&self) -> &str {
        "live"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn chats(&self) -> Vec<Chat> {
        Vec::new()
    }

    fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
        Vec::new()
    }
}

#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;

    fn tx() -> Tx {
        Tx::default()
    }

    #[test]
    fn breakpoint_is_the_sum_of_the_minimums() {
        assert_eq!(SIDEBAR_MIN, 320.0, "the sidebar alone: the rail is gone");
        assert_eq!(WIDE_AT, 700.0);
        assert!(WIDE_AT >= SIDEBAR_MIN + CHAT_MIN);
    }

    #[test]
    fn selecting_by_id_keeps_drafts_and_marks_read() {
        let mut state = AppState::fixture();
        let first = state.selected.clone();
        let second = state.chats[1].id.clone();
        state.composer.text = "unsent".into();
        state.update(AppMsg::Select(second.clone()), &mut tx());
        assert_eq!(state.selected, second);
        assert!(state.composer.text.is_empty());
        assert_eq!(state.chat(&second).map(|c| c.unread), Some(0));
        state.update(AppMsg::Select(first), &mut tx());
        assert_eq!(state.composer.text, "unsent");
    }

    #[test]
    fn warm_start_fills_the_deferred_photos_once() {
        // Batch S: the binary's deferred constructor starts without photos
        // (frame 0 draws a placeholder tile); `on_ready` fills them. A second
        // window creation must not rebuild them.
        let mut state = AppState::fixture();
        state.photos.clear();
        let mut tx = Tx::default();
        state.warm_start(&mut tx);
        assert_eq!(state.photos.len(), 3, "the three mock photos");
        let first = state.photos[0].size();
        assert!(first.0 > 0 && first.1 > 0);
        state.warm_start(&mut tx);
        assert_eq!(state.photos.len(), 3);
        assert_eq!(state.photos[0].size(), first, "the fill is idempotent");
    }

    #[test]
    fn a_missing_id_does_not_switch_or_panic() {
        let mut state = AppState::fixture();
        let before = state.selected.clone();
        state.update(AppMsg::Select("nope".into()), &mut tx());
        assert_eq!(state.selected, before);
    }

    #[test]
    fn sending_requires_a_body_and_appends_a_local_echo() {
        let mut state = AppState::fixture();
        let before = state.timeline.len();
        state.update(AppMsg::Send, &mut tx());
        assert_eq!(state.timeline.len(), before);
        state.composer.text = "hello".into();
        state.update(AppMsg::Send, &mut tx());
        assert!(state.composer.text.is_empty());
        assert_eq!(
            state.timeline.last().map(|m| m.body.as_str()),
            Some("hello")
        );
        assert!(
            state
                .timeline
                .iter()
                .all(|m| m.id != crate::unread_divider::MARKER_ID),
            "sending clears the visit's new-messages divider"
        );
    }

    #[test]
    fn a_sent_message_does_not_come_back_as_a_draft() {
        // booplet-5gs: send cleared the live composer but left the per-chat
        // draft map alone, so re-entering the chat restored the sent text.
        let mut state = AppState::fixture();
        let first = state.selected.clone();
        let second = state.chats[1].id.clone();
        let mut tx = tx();
        state.composer.text = "see you at six".into();
        state.update(AppMsg::DraftChanged, &mut tx);
        assert_eq!(state.draft_text(&first).as_deref(), Some("see you at six"));

        state.update(AppMsg::Send, &mut tx);
        assert!(state.composer.text.is_empty(), "send clears the composer");
        assert_eq!(
            state.draft_text(&first),
            None,
            "send also clears the stored draft"
        );

        state.update(AppMsg::Select(second), &mut tx);
        state.update(AppMsg::Select(first.clone()), &mut tx);
        assert!(
            state.composer.text.is_empty(),
            "re-entering the chat must not restore the sent text"
        );
        assert_eq!(state.draft_text(&first), None);
        assert_eq!(
            state.chat(&first).map(|c| c.draft),
            Some(false),
            "the inbox row is not a draft row after the send"
        );
    }

    #[test]
    fn action_msgs_are_clamped() {
        let mut state = AppState::fixture();
        state.update(AppMsg::SwitcherMove(-5), &mut tx());
        assert_eq!(state.switcher_active, 0);
        let n = state.matches().len();
        state.update(AppMsg::SwitcherMove(99), &mut tx());
        assert!(state.switcher_active < n.max(1));
    }

    #[test]
    fn the_stream_lands_in_the_inbox() {
        let mut state = AppState::fixture();
        state.update(AppMsg::StreamTick, &mut tx());
        state.update(AppMsg::StreamTick, &mut tx());
        assert_eq!(state.stream_seq, 2);
        assert!(state.chats.iter().any(|c| !c.preview.is_empty()));
    }

    #[test]
    fn filtering_switches_to_a_visible_chat() {
        let mut state = AppState::fixture();
        let non_pinned = state.chats.iter().find(|c| !c.pinned).map(|c| c.id.clone());
        let Some(non_pinned) = non_pinned else { return };
        state.update(AppMsg::Select(non_pinned), &mut tx());
        state.update(AppMsg::Filter(InboxFilter::Pinned), &mut tx());
        assert!(state.selected_chat().map(|c| c.pinned).unwrap_or(false));
    }

    #[test]
    fn read_only_live_semantics_default_to_no_sending() {
        struct ReadOnly;
        impl Backend for ReadOnly {
            fn label(&self) -> &str {
                "test"
            }
            fn is_live(&self) -> bool {
                true
            }
            fn chats(&self) -> Vec<Chat> {
                Vec::new()
            }
            fn open_chat(&self, _: &str) -> Vec<Msg> {
                Vec::new()
            }
        }
        let state = AppState::with_backend_for_test(Rc::new(ReadOnly), None);
        assert!(
            !state.can_compose(),
            "a live backend must not send by default"
        );
        assert!(
            !state.can_react(),
            "a live backend with no outgoing path may not send a reaction, \
             even in a live-write build"
        );
        // A test must never resolve (or create) `ui-state.json` in the real
        // data dir. This constructor took the binary path once, and a goldens
        // run moved the developer's `~/.local/share/beeper-lite` to
        // `~/.local/share/booplet` as a side effect.
        assert!(state.ui_state.is_none(), "tests get no UI-state store");
    }

    #[test]
    fn a_test_harness_never_resolves_the_real_ui_state_file() {
        // `cfg!(test)` keeps the unit-test build away from the developer's
        // `ui-state.json` even if a future test calls a binary constructor.
        assert_eq!(ui_state_path(), None);
        assert!(AppState::fixture().ui_state.is_none());
    }
}

/// Live-mode behaviour: a fake backend, no mock data. These run only in a
/// `live` build, where the mock constructors and fixtures do not exist.
#[cfg(all(test, feature = "live"))]
mod live_tests {
    use super::*;
    use crate::wizard::{Layer, SheetKind, SignInStage};
    use booplet_ui_model::backend::AuthRequest;
    use booplet_ui_model::model::Network;
    use std::cell::RefCell;

    fn tx() -> Tx {
        Tx::default()
    }

    /// A live backend for tests: records every sign-in step, and can refuse one
    /// to exercise the "no sign-in in this build" fallback. It has no chats:
    /// the sign-in sheet is the live empty state.
    struct FakeLive {
        signed: RefCell<Vec<AuthRequest>>,
        supports: bool,
    }

    impl FakeLive {
        fn new(supports: bool) -> FakeLive {
            FakeLive {
                signed: RefCell::new(Vec::new()),
                supports,
            }
        }
    }

    impl Backend for FakeLive {
        fn label(&self) -> &str {
            "fake-live"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn account_name(&self) -> String {
            String::new()
        }
        fn chats(&self) -> Vec<Chat> {
            Vec::new()
        }
        fn open_chat(&self, _: &str) -> Vec<Msg> {
            Vec::new()
        }
        fn sign_in(&self, request: AuthRequest) -> bool {
            self.signed.borrow_mut().push(request);
            self.supports
        }
    }

    #[test]
    fn a_live_needs_login_opens_the_sign_in_sheet_not_the_mock() {
        let backend = Rc::new(FakeLive::new(true));
        let mut state = AppState::with_backend_for_test(backend, None);
        state.backend_event(
            BackendEvent::NeedsLogin(Some("The session expired".into())),
            &mut tx(),
        );
        assert!(state.chats.is_empty(), "no mock rows behind the sheet");
        assert!(state.accounts.is_empty(), "no mock accounts");
        assert_eq!(state.wizard.layer, Layer::Accounts);
        assert_eq!(state.wizard.sheet, Some(SheetKind::SignIn));
        assert_eq!(state.wizard.sign_in.stage, SignInStage::Email);
        assert!(state.wizard.live);
        assert_eq!(state.live_error.as_deref(), Some("The session expired"));
        assert!(state.toasts.is_empty(), "the mock fallback toast is gone");
    }

    #[test]
    fn a_live_submit_reaches_the_backend_and_a_refusal_lands_on_the_field() {
        let fake = Rc::new(FakeLive::new(true));
        let backend: Rc<dyn Backend> = fake.clone();
        let mut state = AppState::with_backend_for_test(backend, None);
        state.update(
            AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
            &mut tx(),
        );
        state.wizard.sign_in.fields[0].edit.text = "you@example.com".into();
        // Enter in a field routes to the sign-in submit even though the add
        // sheet does not exist in a live build.
        state.update(AppMsg::Wizard(WizardMsg::Submit), &mut tx());
        assert_eq!(
            fake.signed.borrow().as_slice(),
            &[AuthRequest::Email("you@example.com".into())]
        );
        assert!(state.wizard.sign_in.busy);

        // A backend without a sign-in path answers as a failure, on the field.
        let refusing = Rc::new(FakeLive::new(false));
        let mut state = AppState::with_backend_for_test(refusing, None);
        state.update(
            AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
            &mut tx(),
        );
        state.wizard.sign_in.fields[0].edit.text = "you@example.com".into();
        state.update(AppMsg::Wizard(WizardMsg::SignInSubmit), &mut tx());
        let issue = state.wizard.sign_in.issue.clone().unwrap_or_default();
        assert!(issue.contains("isn't available"), "issue was {issue:?}");
        assert!(!state.wizard.sign_in.busy);
    }

    #[test]
    fn needs_recovery_clears_the_previous_accounts_rows() {
        let backend = Rc::new(FakeLive::new(true));
        let mut state = AppState::with_backend_for_test(backend, None);
        state.chats = vec![Chat::empty("old", "Old chat", Network::Other)];
        state.selected = "old".into();
        state.timeline = vec![Msg::new("m1", "You", "old message", true, 0)];
        state.account_name = "Old account".into();

        state.backend_event(
            BackendEvent::Auth(AuthEvent::NeedsRecovery {
                recovery_enabled: true,
            }),
            &mut tx(),
        );
        assert!(state.chats.is_empty());
        assert!(state.timeline.is_empty());
        assert!(state.selected.is_empty());
        assert!(state.account_name.is_empty());
        assert_eq!(state.wizard.sheet, Some(SheetKind::SignIn));
        assert_eq!(state.wizard.sign_in.stage, SignInStage::Recovery);
        assert!(state.wizard.sign_in.after_login);
    }
}
