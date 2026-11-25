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

    /// Tell the room the user is typing, or that they stopped.
    ///
    /// A live-write build sends at most one notice per [`TYPING_REFRESH_SECS`]
    /// while the draft is non-empty, and one stop notice when it empties, the
    /// chat changes or a message is sent. The privacy switch gates it exactly
    /// like the settings surface promises. Read-only and mock builds do nothing:
    /// the row under the timeline is a received list only.
    fn note_typing(&mut self, typing: bool) {
        if !self.backend.is_live()
            || !self.can_write()
            || !self.settings.privacy.typing
            || !self.caps().typing
        {
            return;
        }
        let now = crate::util::now_secs().max(0) as f64;
        match (typing, &self.typing_sent) {
            (true, Some((chat, at))) => {
                if chat == &self.selected && now - at < TYPING_REFRESH_SECS {
                    return;
                }
                if chat != &self.selected {
                    // A leftover notice for the chat we just left: stop it.
                    let old = chat.clone();
                    crate::write_live::set_typing(&*self.backend, &old, false);
                }
            }
            (false, None) => return,
            _ => {}
        }
        if self.selected.is_empty() {
            return;
        }
        let chat = self.selected.clone();
        if crate::write_live::set_typing(&*self.backend, &chat, typing) {
            self.typing_sent = typing.then_some((chat, now));
        }
    }

    /// The read policy's facts about the window and the open chat right now.
    fn read_conditions(&self) -> crate::read_policy::Conditions {
        crate::read_policy::Conditions {
            focused: self.window_focused,
            visible: self.window_visible,
            // The narrow layout can be showing the inbox *over* the chat; a
            // receipt is for the page the reader is on.
            showing_chat: self.wide() || self.compact_showing_chat(),
            at_bottom: self.at_bottom,
            context: self.context_hit.is_some(),
        }
    }

    /// The newest event the reader has seen: the last visible row, or the
    /// newest row while the pinned viewport is at the end.
    fn read_target(&self) -> Option<usize> {
        crate::read_policy::target(&self.timeline, self.read_visible_end, self.at_bottom)
    }

    /// Start the debounced read marker for the open chat, if the reader is at
    /// its newest event. `tx` schedules the wake that fires it; a pending
    /// marker is kept as-is, because the deadline belongs to the latest event
    /// the reader is looking at.
    pub(crate) fn note_read(&mut self, tx: &mut Tx) {
        if self.read_due.is_some() {
            return;
        }
        if !self.backend.is_live() || !self.can_write() || !self.read_conditions().eligible() {
            return;
        }
        let Some(index) = self.read_target() else {
            return;
        };
        if !self
            .read_sent
            .advances(&self.selected, &self.timeline, index)
        {
            return;
        }
        // The debounce runs on the frame clock (`last_frame`, this frame's `t`
        // while poll runs); the wake is the same clock from the runtime's side.
        let due = self.last_frame + crate::read_policy::DEBOUNCE_SECS;
        self.read_due = Some(due);
        tx.wake_at(due);
    }

    /// Send the read marker for the newest event the reader has seen.
    ///
    /// Called from `poll` when the debounce expires. Everything is re-checked
    /// here, because the reader may have scrolled away, lost focus or switched
    /// chats in the meantime. One marker per newest event: the index is compared
    /// against what this chat already reported, so a tick-only batch, a repaired
    /// page or a chat switched away and back cannot repeat it.
    fn send_read(&mut self) {
        if !self.backend.is_live() || !self.can_write() || !self.read_conditions().eligible() {
            return;
        }
        let Some(index) = self.read_target() else {
            return;
        };
        let Some(row) = self.timeline.get(index) else {
            return;
        };
        let (event_id, ts) = (row.id.clone(), row.ts);
        if !self
            .read_sent
            .advances(&self.selected, &self.timeline, index)
        {
            return;
        }
        // The privacy switch chooses `m.read.private`: it still syncs the
        // position to this account's own devices, but the other side is never
        // told. Default is on, as Beeper ships it.
        let private = !self.settings.privacy.read_receipts;
        if crate::write_live::mark_read(&*self.backend, &self.selected, &event_id, private) {
            self.read_sent.record(&self.selected, &event_id, ts);
            let chat_id = self.selected.clone();
            if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                chat.unread = 0;
                chat.mention = false;
            }
            // Read here: the note that asked for attention is stale (booplet-48e).
            self.desktop.withdraw(&chat_id);
        }
    }

    /// The read policy's clock: one wake while the debounce runs, cancel it the
    /// moment the reader stops looking at the newest event, and fire it when due.
    fn read_tick(&mut self, t: f64, tx: &mut Tx) {
        if self.read_due.is_some() && !self.read_conditions().eligible() {
            self.read_due = None;
        }
        match self.read_due {
            Some(due) if t >= due => {
                self.read_due = None;
                self.send_read();
            }
            Some(due) => tx.wake_at(due),
            None => self.note_read(tx),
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

    /// ⌃⇥ / ⌃⇧⇥: step through the chats actually visited, newest first. A chat that
    /// has since left the inbox (archived, filtered out) is skipped rather than
    /// opened behind the current filter.
    fn cycle_recent(&mut self, step: i32, tx: &mut Tx) {
        let live: Vec<String> = self
            .recent
            .iter()
            .filter(|id| self.chats.iter().any(|c| &c.id == *id))
            .cloned()
            .collect();
        if live.len() < 2 {
            return;
        }
        let n = live.len() as i32;
        let next = (self.recent_at as i32 + step).rem_euclid(n) as usize;
        let Some(id) = live.get(next).cloned() else {
            return;
        };
        self.recent_at = next;
        self.select_inner(&id, tx);
    }

    /// ⌥↑ / ⌥↓: the next/previous chat with unread messages, in inbox order. From a
    /// read chat the first press lands on the newest unread; from an unread chat it
    /// steps on, and wraps. With nothing unread the key says so instead of doing
    /// nothing (GTK's silent no-op).
    fn cycle_unread(&mut self, step: i32, tx: &mut Tx) {
        let unread: Vec<String> = self
            .visible_ids()
            .into_iter()
            .filter(|id| {
                self.chats
                    .iter()
                    .any(|c| &c.id == id && c.unread > 0 && !c.archived)
            })
            .collect();
        if unread.is_empty() {
            self.toast("No unread chats".into());
            return;
        }
        let at = unread.iter().position(|id| *id == self.selected);
        let next = match at {
            Some(i) => ((i as i32 + step).rem_euclid(unread.len() as i32)) as usize,
            None if step > 0 => 0,
            None => unread.len() - 1,
        };
        if let Some(id) = unread.get(next).cloned() {
            self.select(&id, tx);
        }
    }

    /// Ctrl+U: open the newest unread chat of the current filter (Beeper's
    /// "jump to unread"). Inbox order is pinned-first then newest, and an unread
    /// row is what the reader means. With nothing unread the key says so.
    fn jump_unread(&mut self, tx: &mut Tx) {
        let id = self.visible_ids().into_iter().find(|id| {
            self.chats
                .iter()
                .any(|c| &c.id == id && c.unread > 0 && !c.archived)
        });
        match id {
            Some(id) => self.select(&id, tx),
            None => self.toast("No unread chats".into()),
        }
    }

    /// Ctrl+Shift+E: archive every read chat in the Inbox (ux-spec §10's broom),
    /// through the one inbox gate. Pinned chats stay: a pin is a deliberate
    /// keep. The open chat stays selected if it survived; otherwise the list
    /// moves to the next visible row.
    fn archive_all_read(&mut self, tx: &mut Tx) {
        if !self.inbox_writable() {
            return;
        }
        let ids: std::collections::HashSet<String> = self
            .chats
            .iter()
            .filter(|c| !c.archived && !c.pinned && c.unread == 0)
            .map(|c| c.id.clone())
            .collect();
        if ids.is_empty() {
            self.toast("No read chats to archive".into());
            return;
        }
        let mut archived = 0usize;
        for chat in &mut self.chats {
            if !ids.contains(&chat.id) {
                continue;
            }
            if self.backend.is_live()
                && !crate::write_live::submit_archive(&*self.backend, &chat.id, true)
            {
                continue;
            }
            chat.archived = true;
            chat.draft = false;
            self.drafts.remove(&chat.id);
            archived += 1;
        }
        if archived == 0 {
            self.toast("Could not update these chats — try again".into());
            return;
        }
        if ids.contains(&self.selected) {
            self.composer.clear();
        }
        self.chats.sort_by(inbox_order);
        // The open chat may have just left the filter.
        self.ensure_visible(tx);
        self.toast(format!("Archived {archived} read chats"));
    }

    /// Open or close the keyboard shortcut sheet. Focus follows the layer: the
    /// sheet's close button while it is up, the composer (or the switcher's field,
    /// if that is still open underneath) when it goes away.
    fn set_help(&mut self, open: bool, tx: &mut Tx) {
        if self.help == open {
            return;
        }
        self.help = open;
        if open {
            self.composer.focused = false;
            tx.focus(crate::keys::HelpCloseKey::raw().as_str(), false);
        } else if self.switcher_open {
            tx.focus(crate::keys::SwitcherInputKey::raw().as_str(), false);
        } else {
            self.composer.focused = true;
            tx.focus(ComposerKey::raw().as_str(), false);
        }
    }

    fn cycle(&mut self, step: i32, tx: &mut Tx) {
        let visible = self.filtered();
        if visible.is_empty() {
            return;
        }
        let at = visible
            .iter()
            .position(|&i| self.chats[i].id == self.selected)
            .unwrap_or(0) as i32;
        let n = visible.len() as i32;
        let next = (at + step).rem_euclid(n) as usize;
        let id = self.chats[visible[next]].id.clone();
        self.select(&id, tx);
    }

    fn ensure_visible(&mut self, tx: &mut Tx) {
        let visible = self.filtered();
        if visible.is_empty() {
            return;
        }
        if !visible.iter().any(|&i| self.chats[i].id == self.selected) {
            let id = self.chats[visible[0]].id.clone();
            self.select(&id, tx);
        }
    }

    // -- inbox actions -------------------------------------------------------

    /// The one gate for inbox mutations. A `live` build without the `live-write`
    /// feature refuses loudly; a live-write build hands the change to the
    /// backend and updates the row optimistically (the next sync confirms it).
    fn inbox_writable(&mut self) -> bool {
        if self.backend.is_live() && !self.can_write() {
            self.toast("Read-only account — this action is disabled".into());
            return false;
        }
        true
    }

    fn archive_chat(&mut self, id: &str, tx: &mut Tx, keep_open: bool) {
        if !self.inbox_writable() {
            return;
        }
        let Some(pos) = self.chats.iter().position(|c| c.id == id) else {
            return;
        };
        let archived = !self.chats[pos].archived;
        if self.backend.is_live()
            && !crate::write_live::submit_archive(&*self.backend, id, archived)
        {
            self.toast("Could not update this chat — try again".into());
            return;
        }
        self.chats[pos].archived = archived;
        let name = self.chats[pos].name.clone();
        if archived {
            // Beeper clears the draft when a chat is archived (§3.5).
            self.chats[pos].draft = false;
            self.drafts.remove(id);
            if id == self.selected {
                self.composer.clear();
            }
        } else {
            // Back in the Inbox, no longer nagging with a stale badge.
            self.chats[pos].unread = 0;
            self.chats[pos].mention = false;
        }
        self.chats.sort_by(inbox_order);
        if !keep_open {
            self.ensure_visible(tx);
        }
        self.toast(if archived {
            format!("Archived {name}")
        } else {
            format!("Moved {name} to Inbox")
        });
    }

    fn pin_chat(&mut self, id: &str) {
        if !self.inbox_writable() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let pinned = !chat.pinned;
        if self.backend.is_live() && !crate::write_live::submit_pin(&*self.backend, id, pinned) {
            self.toast("Could not update the pin — try again".into());
            return;
        }
        chat.pinned = pinned;
        // A pin starts without an order and sorts after the ordered strip; an
        // unpin drops the old order so a later pin cannot resurrect it.
        chat.favourite_order = None;
        let name = chat.name.clone();
        // Pins sort first, so the row must move immediately.
        self.chats.sort_by(inbox_order);
        self.toast(if pinned {
            format!("Pinned {name}")
        } else {
            format!("Unpinned {name}")
        });
    }

    fn mute_chat(&mut self, id: &str) {
        if !self.inbox_writable() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let muted = !chat.muted;
        if self.backend.is_live() && !crate::write_live::submit_mute(&*self.backend, id, muted) {
            self.toast("Could not update the mute — try again".into());
            return;
        }
        chat.muted = muted;
        let name = chat.name.clone();
        self.toast(if muted {
            format!("Muted {name}")
        } else {
            format!("Unmuted {name}")
        });
    }

    fn mark_unread(&mut self, id: &str) {
        if !self.inbox_writable() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        if self.backend.is_live()
            && !crate::write_live::submit_mark_unread(&*self.backend, id, true)
        {
            self.toast("Could not mark the chat unread — try again".into());
            return;
        }
        chat.unread = chat.unread.max(1);
    }

    /// Leave the room: the server starts the leave and the next sync removes the
    /// row. A live-write build hands it to the backend; the mock drops the chat
    /// locally.
    fn leave_chat(&mut self, id: &str, tx: &mut Tx) {
        if self.backend.is_live() && !self.can_write() {
            self.toast("Read-only account — leaving is disabled".into());
            return;
        }
        if self.backend.is_live() && !crate::write_live::submit_leave(&*self.backend, id) {
            self.toast("Could not leave this chat — try again".into());
            return;
        }
        let name = self
            .chat(id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "the chat".into());
        self.chats.retain(|c| c.id != id);
        if self.selected == id {
            self.selected.clear();
            self.timeline.clear();
            self.ensure_visible(tx);
        }
        self.toast(format!("Left {name}"));
    }

    fn cursor_step(&mut self, step: i32, tx: &mut Tx) {
        let ids = self.visible_ids();
        if ids.is_empty() {
            self.cursor = None;
            return;
        }
        let at = self
            .cursor
            .as_deref()
            .and_then(|id| ids.iter().position(|v| v == id))
            .or_else(|| ids.iter().position(|v| *v == self.selected));
        let next = match at {
            Some(i) => (i as i32 + step).clamp(0, ids.len() as i32 - 1) as usize,
            None if step < 0 => ids.len() - 1,
            None => 0,
        };
        self.cursor = ids.get(next).cloned();
        if let Some(id) = self.cursor.clone() {
            tx.scroll_into_view(ChatRowKey::new(&id).as_str());
        }
    }

    /// A printable key typed while the inbox list has focus goes to the
    /// composer, as the GTK pane's list did. The caret and the draft follow, so
    /// the keystroke is not swallowed.
    pub fn type_into_composer(&mut self, text: &str, tx: &mut Tx) {
        if text.is_empty() {
            return;
        }
        let at = self.composer.focus.min(self.composer.text.len());
        self.composer.text.insert_str(at, text);
        self.composer.focus = at + text.len();
        self.composer.anchor = self.composer.focus;
        self.composer.focused = true;
        tx.focus(ComposerKey::raw().as_str(), false);
        self.update(AppMsg::DraftChanged, tx);
    }

    fn open_timeline(&mut self, id: &str) -> Vec<Msg> {
        let mut rows = if self.backend.is_live() {
            // The live adapter answers with TimelineReset; keep the old rows
            // on screen meanwhile.
            self.backend.request_chat(id);
            Vec::new()
        } else {
            self.backend.open_chat(id)
        };
        if let Some(local) = self.sent.get(id) {
            rows.extend(local.iter().cloned());
            rows.sort_by_key(|m| m.ts);
        }
        rows
    }

    // -- the "New messages" divider -----------------------------------------

    /// Start a fresh visit to the selected chat.
    ///
    /// Membership is decided now and kept for the visit: live rows arrive in
    /// `TimelineReset` and compute it there; the mock's page is already in
    /// `self.timeline`. Either way, rows arriving afterwards never join the
    /// new set.
    fn begin_visit(&mut self) {
        self.divider = None;
        self.divider_chat = None;
        self.load_read_through = None;
        if self.selected.is_empty() || self.backend.is_live() {
            // The live page comes later, with its read position.
            return;
        }
        let read_through = self
            .chat(&self.selected)
            .and_then(|chat| crate::unread_divider::mock_read_through(&self.timeline, chat.unread));
        self.start_divider(self.selected.clone(), read_through);
        self.place_divider();
    }

    /// Freeze the divider's anchor for this visit from the loaded page, the
    /// server's read position and the local floor.
    fn start_divider(&mut self, chat_id: String, read_through: Option<String>) {
        let floor = self.read_floors.get(&chat_id);
        let anchor = crate::unread_divider::anchor(&self.timeline, read_through.as_deref(), floor);
        self.divider = anchor.map(crate::unread_divider::Divider::new);
        self.divider_chat = Some(chat_id);
    }

    /// Put the divider row directly above its anchored event. Removing any old
    /// marker first keeps the model's change indices marker-free.
    fn place_divider(&mut self) {
        let Some(divider) = self.divider.clone() else {
            self.strip_divider();
            return;
        };
        if divider.is_cleared() {
            self.strip_divider();
            return;
        }
        let anchor_id = divider.anchor().to_owned();
        let marker = self
            .timeline
            .iter()
            .position(|msg| msg.id == crate::unread_divider::MARKER_ID);
        let Some(anchor) = self.timeline.iter().position(|msg| msg.id == anchor_id) else {
            self.strip_divider();
            return;
        };
        if marker.is_some_and(|marker| marker + 1 == anchor) {
            return;
        }
        self.strip_divider();
        let at = self
            .timeline
            .iter()
            .position(|msg| msg.id == anchor_id)
            .unwrap_or(anchor);
        self.timeline.insert(
            at.min(self.timeline.len()),
            crate::unread_divider::marker_row(),
        );
    }

    fn strip_divider(&mut self) {
        if let Some(at) = self
            .timeline
            .iter()
            .position(|msg| msg.id == crate::unread_divider::MARKER_ID)
        {
            self.timeline.remove(at);
        }
    }

    /// Sending clears the divider for the rest of the visit; later arrivals
    /// must not bring it back.
    fn clear_divider(&mut self) {
        if let Some(divider) = &mut self.divider {
            divider.clear();
        }
        self.strip_divider();
    }

    /// Remember the newest row this chat has shown. Never moves backwards: a
    /// shorter repaired page must not reopen rows already read.
    fn commit_read_floor(&mut self, chat_id: &str) {
        if chat_id.is_empty() {
            return;
        }
        let Some(floor) = crate::unread_divider::ReadFloor::newest(&self.timeline) else {
            return;
        };
        match self.read_floors.get(chat_id) {
            Some(old) if old.ts >= floor.ts => {}
            _ => {
                self.read_floors.insert(chat_id.to_owned(), floor);
            }
        }
    }

    /// Persist the open chat and the local read floors (`ui-state.json`).
    fn save_ui_state(&self) {
        let Some(path) = self.ui_state.as_deref() else {
            return;
        };
        save_ui_state_in(path, &self.selected, &self.read_floors);
    }

    /// The window is closing: commit what this visit showed, then either let
    /// Rune hide it (close to tray) or quit as a normal close does.
    ///
    /// Saving synchronously is Rune's `on_close` contract. A quit that Rune
    /// already started (macOS ⌘Q, the Dock, session shutdown, the tray's Quit)
    /// must not be turned back into a hide: [`rune::quitting`] is true there.
    pub fn closing(&mut self, tx: &mut Tx) {
        self.save_visit();
        if !rune::quitting() && self.close_action() == crate::tray::CloseAction::Quit {
            tx.quit();
        }
    }

    /// The app is quitting (`AppSpec::on_quit`): the tray's Quit and a system
    /// quit close the window without `on_close`, so the visit still has to be
    /// committed and written here.
    pub fn saving_for_quit(&mut self) {
        self.save_visit();
    }

    /// Persist the open chat's read floor and `ui-state.json`, the one write a
    /// close or quit makes.
    fn save_visit(&mut self) {
        let chat_id = self.selected.clone();
        self.commit_read_floor(&chat_id);
        self.save_ui_state();
        // The window is still here on both the close and the quit hook: this is
        // where its frame is recorded (booplet-4da).
        self.remember_window_frame();
    }

    /// What closing the window will do with the current setting and tray. Kept
    /// public as a value so the tests can assert the policy without a window.
    pub fn close_action(&self) -> crate::tray::CloseAction {
        crate::tray::close_action(
            self.settings.notifications.close_to_tray,
            self.tray.registered(),
            self.tray.host(),
        )
    }

    /// The settings pane's warning: the switch is on, but closing will still
    /// quit because there is no tray to get the window back from.
    pub fn close_to_tray_unavailable(&self) -> bool {
        self.settings.notifications.close_to_tray
            && self.close_action() == crate::tray::CloseAction::Quit
    }

    /// Whether a `--hidden` launch may stay in the tray: the same three
    /// conditions closing uses (setting on, icon registered, host present).
    /// Without them the launch starts visible, so an autostarted app is never
    /// invisible with no way back (booplet-dj1).
    pub fn should_start_hidden(&self) -> bool {
        crate::tray::start_hidden(
            self.settings.notifications.close_to_tray,
            self.tray.registered(),
            self.tray.host(),
        )
    }

    /// The `--hidden` half of a launch, run from `App::on_ready` once the tray
    /// probe and the setting are known: hide the window (and mark it not on
    /// screen for the notification and read policies) only when
    /// [`Self::should_start_hidden`] agrees. Anything less leaves the window
    /// visible, which is what a login without a tray must get.
    pub fn start_hidden(&mut self, requested: bool, tx: &mut Tx) {
        if !requested || !self.should_start_hidden() {
            return;
        }
        if let Some(handle) = self.handle.clone() {
            handle.hide();
        }
        self.set_window_visible(false, tx);
    }

    /// Turn the "Start on login" preference into the XDG autostart file.
    ///
    /// A memory-only settings store (fixtures, tests, snapshots) has no
    /// autostart directory, so this is a no-op there and the preference is just
    /// state. The real binary resolves the directory from the environment.
    fn sync_autostart(&mut self, on: bool) {
        let outcome = crate::autostart::apply(self.autostart_dir.as_deref(), on);
        match outcome {
            Ok(crate::autostart::Outcome::Written) => {
                self.toast("Booplet will start when you log in".into());
            }
            Ok(crate::autostart::Outcome::Removed) => {
                self.toast("Booplet will no longer start when you log in".into());
            }
            Ok(crate::autostart::Outcome::LeftAlone) => {
                self.toast("An autostart entry written by another tool was left in place".into());
            }
            Ok(crate::autostart::Outcome::Nothing | crate::autostart::Outcome::Unavailable) => {}
            Err(error) => {
                self.toast(format!("Could not update the login entry: {error}"));
            }
        }
    }

    /// Create or drop the icon when the setting changes. An existing real tray
    /// is kept while the setting stays on, and an unavailable host falls back to
    /// quitting rather than to an invisible window (see [`crate::tray`]).
    pub fn sync_tray(&mut self) {
        let wanted = self.settings.notifications.close_to_tray;
        match (wanted, self.tray_active) {
            (true, false) => self.install_tray(crate::tray::system()),
            (false, true) => {
                self.tray = Box::new(crate::tray::NoopTray);
                self.tray_active = false;
                self.tray_menu_key = None;
            }
            _ => {}
        }
    }

    /// Install a tray seam: the binary's real one, or a [`crate::tray::SharedTray`]
    /// a test drives. Attaches the window's waker so a hidden window still
    /// drains clicks, and pushes the first menu.
    pub fn install_tray(&mut self, tray: Box<dyn crate::tray::Tray>) {
        self.tray = tray;
        self.tray_active = true;
        self.tray_menu_key = None;
        if let Some(waker) = self.waker.clone() {
            self.tray.attach_wake(waker);
        }
        self.push_tray_menu();
    }

    /// The tray menu. Show/Hide reflects the window, the unread row is the
    /// count the inbox shows (disabled: it is a status, not a command), and
    /// Quit is the way out that keeps working when the window is hidden.
    pub fn tray_menu(&self) -> Vec<rune::TrayItem> {
        use crate::tray::{MENU_HIDE, MENU_QUIT, MENU_SHOW, MENU_UNREAD};
        let first = if self.window_visible {
            rune::TrayItem::action(MENU_HIDE, "Hide Booplet")
        } else {
            rune::TrayItem::action(MENU_SHOW, "Show Booplet")
        };
        let unread = crate::inbox_chrome::unread_in(self);
        let count = match unread {
            0 => "No unread chats".to_string(),
            1 => "1 unread chat".to_string(),
            n => format!("{n} unread chats"),
        };
        vec![
            first,
            rune::TrayItem::action(MENU_UNREAD, count).enabled(false),
            rune::TrayItem::Separator,
            rune::TrayItem::action(MENU_QUIT, "Quit Booplet"),
        ]
    }

    fn push_tray_menu(&mut self) {
        if !self.tray_active {
            return;
        }
        let key = (self.window_visible, crate::inbox_chrome::unread_in(self));
        if self.tray_menu_key == Some(key) {
            return;
        }
        self.tray.set_menu(self.tray_menu());
        self.tray_menu_key = Some(key);
    }

    /// The window went off screen or came back (`AppSpec::on_visibility`).
    /// Hiding must clear focus: an open chat counts as "on screen" for the
    /// notification policy only while the window is focused.
    /// The window went off screen or came back (`AppSpec::on_visibility`).
    /// Hiding must clear focus: an open chat counts as "on screen" for the
    /// notification policy only while the window is focused, and it must not be
    /// marked read while hidden to the tray.
    pub fn set_window_visible(&mut self, visible: bool, tx: &mut Tx) {
        self.window_visible = visible;
        if !visible {
            self.window_focused = false;
            self.read_due = None;
        } else {
            self.note_read(tx);
        }
        self.push_tray_menu();
    }

    fn send(&mut self, tx: &mut Tx) {
        self.send_with_reply(None, tx);
    }

    /// The composer's send path: text, optionally with a reply quote.
    ///
    /// On a live-write build the Matrix timeline owns the local echo (P12), so
    /// the UI only hands the text over and updates the inbox row; the row's
    /// bubble arrives through the timeline's own diffs as `Sending → Sent →
    /// Failed`. The mock has no timeline thread, so it appends the echo here and
    /// walks the same tick states on its frame clock.
    fn send_with_reply(&mut self, reply: Option<ReplyRef>, tx: &mut Tx) {
        let reply_to = reply.as_ref().and_then(|r| r.event_id.clone());
        let outgoing = self.outgoing(reply_to);
        let body = outgoing.body.clone();
        if body.is_empty() {
            return;
        }
        if !self.can_compose() {
            self.toast("This build cannot send".into());
            return;
        }
        let chat_id = self.selected.clone();
        let Some(chat) = self.selected_chat() else {
            return;
        };
        let chat_type = chat.chat_type();
        let (can_text, can_reply) = (chat.caps.text, chat.caps.reply);
        if !can_text {
            self.toast("This chat does not accept text messages".into());
            return;
        }
        if reply.is_some() && !can_reply {
            self.toast("Replies are not supported in this chat".into());
            return;
        }
        // Sending means the user was in the chat and saw what was there: the
        // visit's "new messages" divider is cleared for good.
        self.clear_divider();
        self.note_typing(false);
        if self.backend.is_live() {
            self.write_live(chat_id, outgoing, chat_type, tx);
            return;
        }
        let now = crate::util::now_secs();
        let seq = self.sent.get(&chat_id).map(|v| v.len()).unwrap_or(0);
        let mut msg = Msg::new(
            format!("{chat_id}-local-{seq}"),
            "You",
            body.clone(),
            true,
            now,
        );
        msg.fresh = true;
        msg.tick = Tick::Sending;
        msg.reply = reply;
        // The mock demonstrates Beeper's swipe-to-reply on a plain send; the live
        // path never invents a relation (a plain live send carries none).
        if msg.reply.is_none()
            && let Some(last) = self.timeline.iter().rev().find(|m| !m.notice && !m.mine)
        {
            msg.reply = Some(ReplyRef {
                sender: last.sender.clone(),
                excerpt: crate::util::one_line(&last.body, 60),
                event_id: Some(last.id.clone()),
            });
        }
        let id = msg.id.clone();
        self.sent
            .entry(chat_id.clone())
            .or_default()
            .push(msg.clone());
        self.timeline.push(msg);
        self.tick = Some((id, -1.0));
        self.now = now;

        let preview = crate::util::one_line(&preview_line(&body, None, true, chat_type), 120);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.preview = preview;
            chat.ts = now;
            chat.unread = 0;
            chat.draft = false;
            chat.tick = Tick::Sending;
        }
        // `write_live` is the only live caller; this branch is the mock, which
        // accepts synchronously and keeps its own echo.
        let _ = self.backend.send(&chat_id, &body);
        self.composer.clear();
        self.clear_draft(&chat_id);
        self.composer.focused = true;
        self.toasts.retain(|t| !t.text.is_empty());
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
    }

    /// Forget the stored draft for `chat_id` once its text has gone out.
    ///
    /// The composer and the per-chat draft map are two copies of the same text:
    /// clearing only the live composer left the map's value behind, so leaving
    /// and re-entering the chat repopulated the composer with the sent message
    /// (booplet-5gs). Both send paths and the attachment caption path call this
    /// after a successful hand-off; a refused send keeps the draft.
    fn clear_draft(&mut self, chat_id: &str) {
        self.drafts.remove(chat_id);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.draft = false;
        }
    }

    /// The live half of [`Self::send_with_reply`]: the SDK makes the echo, so
    /// there is nothing to append. The call site is compiled out unless the
    /// off-by-default `live-write` feature is on (see [`crate::write_live`]).
    fn write_live(
        &mut self,
        chat_id: String,
        outgoing: booplet_ui_model::Outgoing,
        chat_type: booplet_core::classify::ChatType,
        tx: &mut Tx,
    ) {
        let body = outgoing.body.clone();
        if !crate::write_live::submit_outgoing(&*self.backend, &chat_id, &outgoing) {
            self.toast("This build cannot send".into());
            return;
        }
        let now = crate::util::now_secs();
        let preview = crate::util::one_line(&preview_line(&body, None, true, chat_type), 120);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.preview = preview;
            chat.ts = now;
            chat.unread = 0;
            chat.draft = false;
            chat.tick = Tick::Sending;
        }
        self.now = now;
        self.composer.clear();
        self.clear_draft(&chat_id);
        self.composer.focused = true;
        self.toasts.retain(|t| !t.text.is_empty());
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
    }

    // -- live media (P8) ----------------------------------------------------

    /// Attach the window's wake handle and Rune's image decoder. `AppSpec::setup`
    /// is the only place Rune hands out a waker, so the binary and every scene
    /// call this once; a fixture without it keeps the bookkeeping but paints
    /// no live texture.
    pub fn attach_waker(&mut self, waker: rune::Waker) {
        self.media
            .attach_decoder(rune::ImageCache::new(waker.clone()));
        self.viewer.attach_waker(waker.clone());
        // A staged photo's thumbnail decodes on the same worker as the bubbles.
        self.attach_decoder = Some(rune::ImageCache::new(waker.clone()));
        self.backend.set_waker(waker.clone());
        // A notification click must reach `poll` while the window rests.
        self.desktop.attach_wake(waker.clone());
        // A tray click must reach `poll` while the window is hidden.
        self.tray.attach_wake(waker.clone());
        // A deferred live start installs this on the real adapter.
        self.waker = Some(waker);
    }

    /// Attach Rune's app handle, which a notification click uses to show and
    /// focus the window. Called once from `App::on_ready`; fixtures and headless
    /// runs have no handle and simply select the chat.
    pub fn attach_handle(&mut self, handle: rune::AppHandle<AppState>) {
        self.handle = Some(handle);
    }

    /// Attach Rune's window handle, the only way to read the window's placement
    /// (booplet-4da). Called once from `App::on_ready`, beside
    /// [`Self::attach_handle`]; without a window (fixtures, scenes, headless
    /// runs) the saved frame falls back to the drawn viewport.
    pub fn attach_window_handle(&mut self, window: rune::WindowHandle) {
        self.window_handle = Some(window);
    }

    /// Bound the frame this launch opened at to the display it is on.
    ///
    /// Runs on the first ready frame, after Rune has created the window: the
    /// saved size opened the window already (the spec is fixed at construction),
    /// so a healthy launch changes nothing here. Only a frame that no longer
    /// fits the current display is moved or shrunk (booplet-4da). Wayland hides
    /// positions from clients, so [`rune::WindowHandle::placement`] is `None`
    /// there and the compositor is the one that clamps.
    fn restore_window_frame(&mut self, tx: &mut Tx) {
        let Some(window) = self.window_handle.clone() else {
            return;
        };
        let Some(placed) = window.placement() else {
            return;
        };
        // A maximized window draws at the work area; there is no frame of ours
        // to move until it is restored.
        if placed.maximized {
            return;
        }
        let Some((position, size)) = placed.display else {
            return;
        };
        let scale = if placed.scale.is_finite() && placed.scale > 0.0 {
            placed.scale as f32
        } else {
            1.0
        };
        let display = crate::window_frame::Display {
            position,
            size,
            scale: placed.scale,
        };
        let target = crate::window_frame::clamp(
            self.settings.window,
            &[display],
            crate::settings::MIN_WINDOW,
        );
        let current = (
            placed.content_size.0 as f32 / scale,
            placed.content_size.1 as f32 / scale,
        );
        // A point of slack: the physical size rounds against the scale.
        if (target.width - current.0).abs() > 1.0 || (target.height - current.1).abs() > 1.0 {
            tx.resize_window_instant((target.width, target.height));
        }
        if let Some(target_position) = target.position
            && target_position != placed.position
        {
            window.set_position(target_position);
        }
    }

    /// Remember the frame the window is closing at (booplet-4da).
    ///
    /// Where the platform reports a placement, that is authoritative: the
    /// content size, the outer position and whether it is maximized. A
    /// maximized window's restore frame is the one saved (Windows reports it;
    /// elsewhere the last normal size stands). Where it does not (Wayland hides
    /// positions, so Rune's placement is `None`) the drawn viewport is the size,
    /// the position is dropped, and the maximize flag is not written: the app
    /// cannot observe it through Rune's window API there.
    fn remember_window_frame(&mut self) {
        let mut frame = self.settings.window;
        match self.window_handle.as_ref().and_then(|w| w.placement()) {
            Some(placed) => {
                let scale = if placed.scale.is_finite() && placed.scale > 0.0 {
                    placed.scale as f32
                } else {
                    1.0
                };
                let (width, height) = if placed.maximized {
                    placed.restore.map_or(placed.content_size, |(_, size)| size)
                } else {
                    placed.content_size
                };
                if width > 0 && height > 0 {
                    frame.width = width as f32 / scale;
                    frame.height = height as f32 / scale;
                }
                frame.position = Some(placed.position);
                frame.maximized = placed.maximized;
            }
            None => {
                if self.width >= crate::settings::MIN_WINDOW.0
                    && self.height >= crate::settings::MIN_WINDOW.1
                {
                    frame.width = self.width;
                    frame.height = self.height;
                }
                frame.position = None;
                frame.maximized = false;
            }
        }
        self.settings.set_window_frame(frame);
    }

    /// The timeline viewport's visible rows changed: plan fetches for the media
    /// in them (and cancel what scrolled out). Called from the viewport's
    /// `on_visible_rows`, which ignores the return value: a request changes no
    /// visible state, the bytes arrive later as [`AppMsg::MediaLoaded`].
    pub fn media_window(&mut self, visible: std::ops::Range<usize>, max_w: f32) -> bool {
        // The read policy's "what has been seen" bound (booplet-9yd): the last
        // row the viewport reported on screen. Kept even for a mock backend,
        // because the same bookkeeping decides the boundary once the build has a
        // write path.
        self.read_visible_end = Some(visible.end);
        if !self.backend.is_live() {
            return false;
        }
        let chat_id = self.selected.clone();
        let plan = self.media.plan(&chat_id, &self.timeline, visible, max_w);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
        // The header sits outside the timeline's row window. Planning it here
        // covers the compact layout, where the sidebar (the other mount of the
        // same room texture) never reports a visible window.
        self.plan_header_avatar();
        false
    }

    /// Ask for the next pictures in the current window after a delivery made
    /// room under the in-flight cap. A no-op outside live and before a window.
    fn repump_media(&mut self) {
        let (Some(window), Some(max_w)) = (self.media.window(), self.media.max_w()) else {
            return;
        };
        self.media_window(window, max_w);
    }

    /// The decoded texture for a message's live media, if it has arrived. `max_w`
    /// is the timeline column's width budget: the planner asked for the same
    /// size, so the key matches.
    pub fn bubble_image(&self, msg: &Msg, max_w: f32) -> Option<&rune::Image> {
        let key = msg
            .media_spec
            .as_ref()?
            .cache_key(crate::media_live::bubble_px(
                max_w,
                crate::media_live::REQUEST_SCALE,
            ));
        self.media
            .image(&key)
            .filter(|image| image.error().is_none())
    }

    /// The decoded `Pixels` handle for a cache key, for a view that draws through
    /// `El::pixels` rather than Rune's `Image` (lightbox, video frames).
    pub fn media_pixels(&self, key: &str) -> Option<&rune::Pixels> {
        self.media
            .image(key)
            .filter(|image| image.error().is_none())
            .map(rune::Image::pixels)
    }

    /// The decoded texture for a link card's `og:image`, if it has arrived.
    pub fn preview_image(&self, preview: &LinkPreview) -> Option<&rune::Image> {
        let key = preview
            .image
            .as_ref()?
            .cache_key(crate::media_live::link_px());
        self.media
            .image(&key)
            .filter(|image| image.error().is_none())
    }

    /// The decoded texture for an avatar (`mxc://…`) at `pt` points.
    pub fn avatar_image(&self, mxc: &str, pt: f32) -> Option<&rune::Image> {
        self.avatar_image_spec(&Avatar::plain(mxc), pt)
    }

    /// The decoded texture for an [`Avatar`] (plain or encrypted) at `pt`
    /// points. The bridge-contact rows and every other avatar painter share this
    /// one lookup, so the key the planner requests is the key the view paints.
    pub fn avatar_image_spec(&self, avatar: &Avatar, pt: f32) -> Option<&rune::Image> {
        let key = avatar.spec().cache_key(crate::media_live::avatar_px(
            pt,
            crate::media_live::REQUEST_SCALE,
        ));
        self.media
            .image(&key)
            .filter(|image| image.error().is_none())
    }

    /// Decoded textures resident in the shared media cache (the off-screen
    /// backlog is bounded by `media_live::MEDIA_BYTES`; the pinned viewport is
    /// extra). The inbox avatars share this cache.
    pub fn media_textures_len(&self) -> usize {
        self.media.textures_len()
    }

    /// Decoded bytes resident in the shared media cache, for the memory probe.
    pub fn media_textures_bytes(&self) -> usize {
        self.media.textures_bytes()
    }

    /// The inbox row's room avatar, when the live backend knows the URI and its
    /// texture has arrived. Rows are drawn at 40 pt (favourites at 34), so the
    /// request size is the 40 pt one shared by both: the LRU keeps one texture
    /// per room, downsampled for the smaller cell. The chat header draws the
    /// same texture at 34 pt.
    pub fn chat_avatar_image(&self, chat_id: &str) -> Option<&rune::Image> {
        let avatar = self.backend.avatar(chat_id)?;
        self.avatar_image_spec(&avatar, crate::inbox_row::ROW_AVATAR_PT)
    }

    /// Ask the backend for the open chat's header photo. The header is not a
    /// timeline row, and in the compact layout there is no sidebar to request
    /// the same room texture, so the header must plan it itself.
    fn plan_header_avatar(&mut self) {
        if !self.backend.is_live() || self.selected.is_empty() {
            return;
        }
        let avatar = self.backend.avatar(&self.selected);
        let px = crate::media_live::avatar_px(
            crate::inbox_row::ROW_AVATAR_PT,
            crate::media_live::REQUEST_SCALE,
        );
        let plan = self.media.plan_header_avatar(avatar.as_ref(), px);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
    }

    /// Fetch the `@` picker's avatars at the size its rows draw them. The live
    /// backend de-duplicates by cache key, so a redraw cannot start a second
    /// request; a member with no profile picture keeps the initials disc.
    pub(crate) fn plan_member_avatars(&mut self) {
        if !self.backend.is_live() || self.members.is_empty() {
            return;
        }
        // The picker's rows and the info panel's roster draw the same people at
        // different sizes. The panel's size is only fetched while it is open.
        let mut sizes = vec![crate::view::composer::MENTION_AVATAR_PT];
        if self.info_open {
            sizes.push(crate::info_panel::INFO_AVATAR_PT);
        }
        let mut requests = Vec::new();
        for member in &self.members {
            let Some(avatar) = member.avatar.as_ref().filter(|avatar| !avatar.is_empty()) else {
                continue;
            };
            let spec = avatar.spec();
            for &pt in &sizes {
                let px = crate::media_live::avatar_px(pt, crate::media_live::REQUEST_SCALE);
                let key = spec.cache_key(px);
                if self.media.image(&key).is_none() {
                    requests.push(booplet_ui_model::MediaRequest {
                        key,
                        spec: spec.clone(),
                        px,
                    });
                }
            }
        }
        for request in requests {
            self.backend.request_media(request);
        }
    }

    /// Fetch the new-chat dialog's contact avatars (booplet-ta9). The dialog
    /// draws at most `new_chat::MAX_ROWS` rows and all of them are on screen, so
    /// the planner treats every avatar as visible: the shared request ledger
    /// skips what is in flight or already failed, and the texture cache skips
    /// what is resident, which is what makes a filter change or a reopen instant.
    pub(crate) fn plan_new_chat_avatars(&mut self) {
        if !self.new_chat.open {
            return;
        }
        let rows: Vec<(String, Avatar)> = self
            .new_chat
            .rows()
            .iter()
            .filter_map(|row| {
                let contact = row.contact()?;
                let avatar = contact.avatar.clone().filter(|avatar| !avatar.is_empty())?;
                Some((contact.id.clone(), avatar))
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let px = crate::media_live::avatar_px(
            crate::view::new_chat::ROW_AVATAR_PT,
            crate::media_live::REQUEST_SCALE,
        );
        let plan = self.media.plan_contact_avatars(&rows, px);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
    }

    /// The inbox viewport's visible rows changed: plan live room-avatar fetches
    /// for them, one per visible row, and cancel the ones that scrolled away.
    ///
    /// Paint-only like [`AppState::media_window`]: the handler returns false, so
    /// a scroll does not commit a view pass for a request.
    pub fn inbox_avatar_window(&self) -> Option<std::ops::Range<usize>> {
        self.inbox_avatar_window.clone()
    }

    pub fn inbox_media_window(&mut self, visible: std::ops::Range<usize>) -> bool {
        self.inbox_avatar_window = Some(visible);
        self.replan_inbox_avatars();
        false
    }

    fn replan_inbox_avatars(&mut self) {
        if !self.backend.is_live() {
            return;
        }
        let Some(range) = self.inbox_avatar_window.clone() else {
            return;
        };
        let ids = self.visible_ids();
        // The planner looks ahead by one viewport each way, so it needs the
        // avatar rows around the window, not only the visible ones. A chat
        // without a photo keeps its place with an empty avatar so the margin's
        // row indices stay aligned with the list.
        let mut rows = Vec::with_capacity(ids.len());
        for id in &ids {
            rows.push((id.clone(), self.backend.avatar(id).unwrap_or_default()));
        }
        let px = crate::media_live::avatar_px(
            crate::inbox_row::ROW_AVATAR_PT,
            crate::media_live::REQUEST_SCALE,
        );
        let plan = self.media.plan_inbox_avatars(&rows, range, px);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
    }

    fn load_older(&mut self) {
        if self.pages >= MAX_PAGES || self.loading_older || self.selected.is_empty() {
            return;
        }
        if self.backend.is_live() {
            self.loading_older = true;
            self.backend.request_older(&self.selected, PAGE);
            return;
        }
        let before = self.timeline.first().map(|m| m.ts).unwrap_or(self.now);
        // `older` answers newest-first (the server's `dir=b` order); the timeline
        // is oldest-first, so the page is reversed before it is prepended.
        let mut rows = self.backend.older(&self.selected, before, PAGE);
        if rows.is_empty() {
            self.loading_older = false;
            return;
        }
        rows.reverse();
        self.timeline.splice(0..0, rows);
        self.pages += 1;
    }

    /// Page a live context window toward the newest messages (booplet-38b). The
    /// SDK's event-focused timeline can paginate forwards, so a reader can keep
    /// going past the window's first page without leaving it; the arriving rows
    /// are ordinary appends. Only a context window has a forward page: the live
    /// tail is already the newest, and a mock jump pages the timeline itself.
    fn load_newer(&mut self) {
        if self.context_hit.is_none() || self.loading_newer || self.selected.is_empty() {
            return;
        }
        if self.context_at_end {
            self.toast("Already at the newest messages in this window".into());
            return;
        }
        if !self.backend.is_live() {
            return;
        }
        self.loading_newer = true;
        self.backend.request_newer(&self.selected, PAGE);
    }

    /// Rebuild the open chat's local event cache and reload its newest page
    /// (booplet-wm1). Local-only: the cache is derived from server history, and
    /// nothing is written to the account. The mock has no cache to clear, so it
    /// simply reopens its fixture page.
    fn reload_history(&mut self, chat_id: &str, tx: &mut Tx) {
        if chat_id != self.selected || chat_id.is_empty() {
            return;
        }
        self.context_hit = None;
        self.pending_context = None;
        self.loading_newer = false;
        self.context_at_end = false;
        self.pages = 0;
        self.loading_older = false;
        self.at_top = false;
        self.show_latest = false;
        if self.backend.is_live() {
            self.backend.reload_history(chat_id);
            self.toast("Reloading this chat's history…".to_string());
        } else {
            self.timeline = self.open_timeline(chat_id);
            self.begin_visit();
            self.toast("History reloaded".to_string());
        }
        tx.settle();
    }

    /// Return from a live context window (a search hit from months ago) to the
    /// chat's newest messages. The mock never opens one — its jump pages the
    /// timeline — so this is the live path; a mock call is a no-op reset.
    fn back_to_latest(&mut self, tx: &mut Tx) {
        if self.context_hit.take().is_none() && self.pending_context.take().is_none() {
            return;
        }
        let chat_id = self.selected.clone();
        self.pending_context = None;
        self.loading_newer = false;
        self.context_at_end = false;
        if chat_id.is_empty() {
            return;
        }
        if self.backend.is_live() {
            // The focused timeline ends and the live one is rebuilt from the
            // event cache; the old rows stay on screen until the reset arrives.
            self.pages = 0;
            self.loading_older = false;
            self.begin_visit();
            self.backend.request_chat(&chat_id);
        } else {
            self.timeline = self.open_timeline(&chat_id);
            self.pages = 0;
            self.begin_visit();
        }
        // The window was read-only; returning to the live chat must put the
        // caret back in a writable composer (the booplet-38b acceptance), not
        // leave the keyboard on nothing.
        if self.can_compose() {
            self.focus_composer(tx);
        }
        tx.settle();
    }

    fn react(&mut self, chat_id: &str, msg_id: &str, emoji: &str) {
        if !self.can_write() {
            self.toast("Read-only account — reactions are disabled".into());
            return;
        }
        if !self.caps().react {
            self.toast("Reactions are not supported in this chat".into());
            return;
        }
        if chat_id != self.selected {
            return;
        }
        let removing = self.reaction_is_mine(msg_id, emoji);
        // Optimistic: a live-write build shows the toggle immediately; the SDK's
        // aggregation replaces this row when the annotation/redaction lands.
        self.apply_reaction_local(msg_id, emoji);
        if self.backend.is_live() {
            if !crate::write_live::submit_reaction(&*self.backend, chat_id, msg_id, emoji) {
                self.apply_reaction_local(msg_id, emoji);
                self.toast(reaction_failure(removing));
            }
            return;
        }
        // The mock's local toggle is the whole write; it only records that the
        // action happened.
        let _ = self.backend.react(chat_id, msg_id, emoji);
    }

    /// Whether this account already has `emoji` on `msg_id` in the local page.
    fn reaction_is_mine(&self, msg_id: &str, emoji: &str) -> bool {
        self.timeline
            .iter()
            .find(|m| m.id == msg_id)
            .and_then(|m| m.reactions.iter().find(|r| r.emoji == emoji))
            .is_some_and(|r| r.mine)
    }

    /// Apply one reaction toggle to the local page (mock write, live echo).
    fn apply_reaction_local(&mut self, msg_id: &str, emoji: &str) {
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            if let Some(slot) = msg.reactions.iter_mut().find(|r| r.emoji == emoji) {
                if slot.mine {
                    slot.mine = false;
                    slot.count = slot.count.saturating_sub(1);
                    slot.senders.retain(|name| name != "You");
                    if slot.count == 0 {
                        msg.reactions.retain(|r| r.emoji != emoji);
                    }
                } else {
                    slot.mine = true;
                    slot.count += 1;
                    if !slot.senders.iter().any(|name| name == "You") {
                        slot.senders.insert(0, "You".to_string());
                    }
                }
            } else {
                let mut reaction =
                    booplet_ui_model::model::Reaction::new(emoji.to_string(), 1, true);
                reaction.senders.push("You".to_string());
                msg.reactions.push(reaction);
            }
        }
        // The who-reacted list is about one immutable chip: a toggle changes or
        // removes it, so the list closes rather than showing a stale count.
        if self
            .menus
            .reactors
            .as_ref()
            .is_some_and(|r| r.msg_id == msg_id && r.emoji == emoji)
        {
            self.menus.reactors = None;
        }
    }

    /// Copy one message's text, or its first link, to the clipboard. This is a
    /// local read of what is already on screen, so the read-only live account
    /// allows it (GTK's menu did too).
    /// Ctrl+Shift+↑/↓: move the keyboard selection through the loaded timeline.
    /// The pinned action bar (`actions_msg`) is the selection: it shows which
    /// message the chords act on, and the scroll follows it. The composer keeps
    /// focus, so typing a reply after selecting still lands in the draft.
    fn select_message(&mut self, step: i32, tx: &mut Tx) {
        if self.timeline.is_empty() {
            return;
        }
        let at = self
            .actions_msg
            .as_deref()
            .and_then(|id| self.timeline.iter().position(|m| m.id == id));
        let last = self.timeline.len() - 1;
        let next = match at {
            Some(i) => (i as i32 + step).clamp(0, last as i32) as usize,
            // No selection yet: the newest message is the one a reader replies to.
            None => last,
        };
        let Some(msg) = self.timeline.get(next) else {
            return;
        };
        let id = msg.id.clone();
        self.actions_msg = Some(id.clone());
        tx.scroll_into_view(crate::keys::MessageBubbleKey::new(&id).as_str());
    }

    /// The message a keyboard action applies to: the selected one, else the
    /// newest real message.
    fn keyboard_target(&self) -> Option<String> {
        if let Some(id) = self.actions_msg.as_deref()
            && self.timeline.iter().any(|m| m.id == id)
        {
            return Some(id.to_string());
        }
        self.timeline
            .iter()
            .rev()
            .find(|m| !m.notice && !m.redacted)
            .map(|m| m.id.clone())
    }

    /// The selected message's menu (Ctrl+Shift+M): the same menu the Menu key
    /// and a right-click open, anchored to the message, focused on its first
    /// item so arrows and Return walk it.
    fn message_actions(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            return;
        };
        self.actions_msg = Some(id.clone());
        self.update(AppMsg::MessageMenu(Some(id)), tx);
    }

    /// Ctrl+Shift+R: reply to the selected message, else the newest one.
    fn reply_last(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message to reply to".into());
            return;
        };
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        let (sender, excerpt) = (
            if msg.mine {
                "You".to_string()
            } else {
                msg.sender.clone()
            },
            crate::util::one_line(&msg.body, 60),
        );
        self.actions_msg = Some(id.clone());
        self.update(
            AppMsg::ReplyTo {
                sender,
                excerpt,
                msg_id: Some(id),
            },
            tx,
        );
        self.focus_composer(tx);
    }

    /// Ctrl+Shift+C: copy the selected message's text.
    fn copy_selected(&mut self, tx: &mut Tx) {
        match self.keyboard_target() {
            Some(id) => self.copy_message(&id, false, tx),
            None => self.toast("No message selected".into()),
        }
    }

    /// Ctrl+Shift+O: the selected message's picture or clip in the lightbox, or
    /// play/pause its voice note. A message with neither says so.
    fn open_selected_media(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message selected".into());
            return;
        };
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        match msg.media {
            booplet_ui_model::model::Media::Image
            | booplet_ui_model::model::Media::Video
            | booplet_ui_model::model::Media::Sticker => {
                self.update(AppMsg::OpenLightbox(id), tx);
            }
            booplet_ui_model::model::Media::Voice => self.update(
                AppMsg::Media(crate::media_viewer::MediaMsg::VoiceToggle(id)),
                tx,
            ),
            booplet_ui_model::model::Media::File => {
                // The same handler the card and the menu's Save file use, so a
                // keyboard reader reaches the pointer path's outcome exactly.
                crate::file_save::save(self, &id);
            }
            booplet_ui_model::model::Media::None => {
                self.toast("No media on this message".into());
            }
        }
    }

    /// Ctrl+Shift+S: save the selected message's original file (a file
    /// attachment or a voice note's audio) through the one save handler.
    fn save_selected(&mut self) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message selected".into());
            return;
        };
        crate::file_save::save(self, &id);
    }

    /// Ctrl+Shift+H: open the first link the selected message offers.
    fn open_selected_link(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message selected".into());
            return;
        };
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        match crate::timeline_menu::first_link(msg) {
            Some(url) => {
                let _ = tx.open_url(&url);
            }
            None => self.toast("This message has no link".into()),
        }
    }

    fn copy_message(&mut self, msg_id: &str, link: bool, tx: &mut Tx) {
        let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id) else {
            return;
        };
        let (text, what) = if link {
            match crate::timeline_menu::first_link(msg) {
                Some(url) => (url, "link"),
                None => {
                    self.toast("This message has no link".into());
                    return;
                }
            }
        } else {
            if msg.body.is_empty() {
                self.toast("This message has no text".into());
                return;
            }
            (msg.body.clone(), "text")
        };
        tx.copy(text);
        self.menus.message = None;
        self.toast(format!("Copied {what}"));
    }

    /// Scroll a reply quote's original message into view and ring it. A missing
    /// original (not in the loaded page) is a toast, never a wrong-row action.
    fn jump_to(&mut self, source_id: &str, tx: &mut Tx) {
        let Some(index) = self.timeline.iter().position(|m| m.id == source_id) else {
            return;
        };
        let Some(target) = crate::timeline_rows::jump_target(&self.timeline, index) else {
            self.toast("That message is not in the loaded history".into());
            return;
        };
        let Some(id) = self.timeline.get(target).map(|m| m.id.clone()) else {
            return;
        };
        let key = crate::keys::MessageRowKey::new(&id);
        tx.scroll_center(key.as_str());
        self.flash_message(&id);
    }

    /// Ring `id` for a moment: a reply jump landed on it, and a scene wants the
    /// ring in a still. Public so a scene can show the state a gesture leaves.
    pub fn flash_message(&mut self, id: &str) {
        self.flash = Some(id.to_string());
        self.flash_until = self.last_frame + FLASH_SECS;
    }

    /// Delete a message: the mock marks its row locally (its stand-in for a
    /// redaction); a live-write build sends the redaction and lets the server's
    /// timeline echo clear the row.
    fn delete_locally(&mut self, msg_id: &str) {
        // The network half: a bridge with no redaction capability (gmessages
        // RCS has only `delete_for_me`) refuses before anything is queued.
        if let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id)
            && let Some(reason) = self.delete_block(msg)
        {
            self.toast(reason.into());
            return;
        }
        if self.backend.is_live() {
            if !self.can_write() {
                self.toast("Read-only account — deleting is disabled".into());
                return;
            }
            let chat_id = self.selected.clone();
            if !crate::write_live::submit_delete(&*self.backend, &chat_id, msg_id) {
                self.toast("Could not delete this message — try again".into());
            }
            return;
        }
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            msg.redacted = true;
            msg.body.clear();
            msg.media = booplet_ui_model::model::Media::None;
            msg.photo = None;
            msg.media_spec = None;
            msg.link_preview = None;
            msg.reply = None;
            msg.reactions.clear();
            msg.utd = false;
        }
    }

    /// Retry a failed send: the row walks ◷ → ✓ → ✓✓ → blue ✓✓ again.
    ///
    /// On a live-write build the failed bubble is the SDK's local echo, keyed by
    /// its transaction id; the backend re-queues that exact event (same txn id)
    /// and the timeline reports the new state. The mock restarts its own walk.
    fn retry(&mut self, msg_id: &str) {
        let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id) else {
            return;
        };
        if msg.tick != Tick::Failed {
            return;
        }
        if self.backend.is_live() {
            let chat_id = self.selected.clone();
            let is_media = msg.media != booplet_ui_model::model::Media::None;
            // The row's own content, pills included: the retry's fallback
            // re-queues it, and a mention must keep its rich shape there.
            let outgoing = match self.timeline.iter().find(|m| m.id == msg_id) {
                Some(msg) => {
                    let reply_to = msg.reply.as_ref().and_then(|r| r.event_id.clone());
                    let pills: Vec<booplet_core::mentions::PillRange> = msg
                        .mentions
                        .iter()
                        .filter_map(|mention| {
                            booplet_core::mentions::pill_at(
                                &msg.body,
                                mention.start..mention.end,
                                &mention.user_id,
                            )
                        })
                        .collect();
                    booplet_ui_model::Outgoing::with_mentions(
                        msg.body.clone(),
                        booplet_core::mentions::sorted(pills),
                        reply_to,
                    )
                }
                None => return,
            };
            let accepted = if is_media {
                // The queue holds the attachment's bytes and caption; retrying
                // unwedges that echo, same transaction id, no second upload.
                crate::write_live::retry_attachment(&*self.backend, &chat_id, msg_id)
            } else {
                crate::write_live::retry(&*self.backend, &chat_id, msg_id, &outgoing)
            };
            if !accepted {
                return;
            }
            if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
                msg.tick = Tick::Sending;
            }
            if is_media {
                self.upload = Some((msg_id.to_string(), -1.0));
            }
            self.tick = None;
            return;
        }
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            msg.tick = Tick::Sending;
            self.tick = Some((msg_id.to_string(), -1.0));
        }
    }

    /// The mock stream's one simulated incoming message. Mock-only: a live
    /// window's arrivals are backend events.
    #[cfg(not(feature = "live"))]
    fn stream_tick(&mut self) {
        if self.chats.is_empty() {
            return;
        }
        self.stream_seq += 1;
        let now = crate::util::now_secs();
        let n = self.chats.len().clamp(1, 40);
        let index = ((self.stream_seq as usize) * 13 + 3) % n;
        let chat = self.chats[index].clone();
        let msg = mock::incoming(&chat, self.stream_seq, now);
        let preview = crate::util::one_line(
            &preview_line(
                &msg.body,
                Some(msg.sender.as_str()),
                msg.mine,
                chat.chat_type(),
            ),
            120,
        );
        // Policy first (it only reads the row's muted flag and the open chat), then
        // the row: the toast and the badge tell the same story in one frame.
        let mention = chat.id != self.selected && self.stream_seq % 9 == 0;
        self.notify_message(&chat.id, &msg, mention);
        if chat.id == self.selected {
            self.timeline.push(msg);
        } else if let Some(row) = self.chats.iter_mut().find(|c| c.id == chat.id) {
            row.unread = (row.unread + 1).min(99);
            if self.stream_seq % 9 == 0 {
                row.mention = true;
            }
        }
        if let Some(row) = self.chats.iter_mut().find(|c| c.id == chat.id) {
            row.preview = preview;
            row.ts = now;
        }
        self.chats.sort_by(inbox_order);
        self.now = now;
    }

    fn backend_event(&mut self, event: BackendEvent, tx: &mut Tx) {
        match event {
            BackendEvent::ChatsReset(rows) => self.set_chats(rows),
            BackendEvent::ChatDiffs(diffs) => {
                let mut arrived = false;
                for diff in diffs {
                    match diff {
                        ChatDiff::Reset(rows) => {
                            // Which rows counted as unread before the reset: one
                            // that comes back read was read elsewhere (another
                            // client, or the phone), so its note is stale.
                            let was_unread: Vec<(String, u32)> = self
                                .chats
                                .iter()
                                .filter(|c| c.unread > 0)
                                .map(|c| (c.id.clone(), c.unread))
                                .collect();
                            self.set_chats(rows);
                            for (id, unread) in was_unread {
                                self.withdraw_if_went_read(&id, unread);
                            }
                        }
                        // A chat arriving while the window is open enters at the list's
                        // edge with presence (its row reads `fresh_rows`); a chat that was
                        // already here only changed, so its row must not replay the entrance.
                        ChatDiff::Added(chat) => {
                            if let Some(slot) = self.chats.iter_mut().find(|c| c.id == chat.id) {
                                *slot = chat;
                            } else {
                                self.fresh_rows.insert(chat.id.clone());
                                self.chats.push(chat);
                                arrived = true;
                            }
                            self.chats.sort_by(inbox_order);
                        }
                        ChatDiff::Set(chat) => {
                            let before = self
                                .chats
                                .iter()
                                .find(|c| c.id == chat.id)
                                .map_or(0, |c| c.unread);
                            let id = chat.id.clone();
                            if let Some(slot) = self.chats.iter_mut().find(|c| c.id == chat.id) {
                                *slot = chat;
                            } else {
                                self.chats.push(chat);
                            }
                            self.chats.sort_by(inbox_order);
                            self.withdraw_if_went_read(&id, before);
                        }
                        ChatDiff::Remove(id) => self.chats.retain(|c| c.id != id),
                    }
                }
                // A backend event is not input-caused, so it would land at once
                // (rune's "motion has a cause" rule). An arrival is worth its entrance.
                if arrived {
                    tx.animated();
                }
                self.ensure_visible(tx);
                // A room-list update can be the moment the open chat's avatar
                // URI first becomes known; plan the header photo again.
                self.plan_header_avatar();
            }
            BackendEvent::Accounts(accounts) => self.accounts = accounts,
            BackendEvent::NewChat(event) => {
                self.new_chat_msg(NewChatMsg::Event(event), tx);
            }
            // Genuinely new live messages (booplet-184). The batch's diffs
            // arrived first, so each row is already up to date; the arrival
            // carries everything the policy needs either way.
            BackendEvent::Arrived(arrivals) => {
                for arrival in &arrivals {
                    self.notify_arrival(arrival);
                }
            }
            BackendEvent::SessionReady { account_name } => {
                self.account_name = account_name;
                self.live_error = None;
            }
            BackendEvent::TimelineReadPosition {
                chat_id,
                read_through,
            } => {
                if chat_id == self.selected {
                    self.load_read_through = read_through;
                }
            }
            BackendEvent::TimelineReset { chat_id, rows } => {
                if chat_id != self.selected {
                    return;
                }
                // A live tail replaces whatever view was there (including a
                // context window): the banner and any pending jump are over.
                self.context_hit = None;
                self.pending_context = None;
                self.loading_newer = false;
                self.context_at_end = false;
                let mut rows = rows;
                let page_empty = rows.is_empty();
                if let Some(local) = self.sent.get(&chat_id) {
                    rows.extend(local.iter().cloned());
                    rows.sort_by_key(|m| m.ts);
                }
                self.timeline = rows;
                // The first page of a visit decides which rows are new; a later
                // reset in the same visit is a cache repair and keeps the
                // divider anchored where the load put it.
                //
                // An *empty* first page is a placeholder the live adapter sends
                // at once while a slow history page loads (booplet-wm1). It must
                // not freeze an empty divider membership: the first page that
                // actually lands starts the visit's divider (the `TimelineChanges`
                // arm below).
                let first_page = self.divider_chat.as_deref() != Some(chat_id.as_str());
                let empty_first = first_page && page_empty;
                let read_through = if empty_first {
                    None
                } else {
                    self.load_read_through.take()
                };
                if first_page && !empty_first {
                    self.start_divider(chat_id.clone(), read_through);
                }
                self.place_divider();
                // A whole page arriving is not "new messages": nothing in it
                // animates in.
                self.fresh_after = crate::util::now_secs();
                self.loading_older = false;
                // This page was already there when the chat opened. Rune gives
                // rows new to an existing growth stack a track starting at zero,
                // so without landing them the page unfolds over ~0.4 s: the
                // viewport begins at the top of a short stack, the rows grow,
                // the content overflows, and the pinned end then scrolls down —
                // the upward jitter of booplet-8g2. Settling keeps the mount
                // transitions (nothing snaps or fades) and lands every height,
                // so the pinned viewport is at the newest row on this frame.
                tx.settle();
                self.note_read(tx);
            }
            BackendEvent::TimelineChanges { chat_id, changes } => {
                if chat_id != self.selected {
                    return;
                }
                // The model's change indices are marker-free; take the divider
                // row out, apply, then put it back above its anchored event.
                // A tick-only batch moves no index, so it need not churn the row.
                let positional = changes
                    .iter()
                    .any(|change| !matches!(change, TimelineChange::Tick { .. }));
                if positional {
                    self.strip_divider();
                }
                let mut loaded = false;
                // A replacement is a page, not an arrival: it lands whole for
                // the same reason a TimelineReset does (the cache-repair path
                // sends one, and a timeline restart can too).
                let mut page = false;
                // The live adapter publishes an empty placeholder page while a
                // slow history fetch runs (booplet-wm1); the first real page then
                // arrives as a prepend. That page, not the placeholder, is what
                // decides the visit's unread membership.
                let empty_before = self.timeline.is_empty();
                let mut first_page_landed = false;
                for change in changes {
                    match change {
                        TimelineChange::Replace(rows) => {
                            let non_empty = !rows.is_empty();
                            let mut rows = rows;
                            if let Some(local) = self.sent.get(&chat_id) {
                                rows.extend(local.iter().cloned());
                                rows.sort_by_key(|m| m.ts);
                            }
                            self.timeline = rows;
                            loaded = true;
                            page = true;
                            first_page_landed |= non_empty;
                        }
                        TimelineChange::Insert { at, rows } => {
                            let at = at.min(self.timeline.len());
                            if at == 0 {
                                loaded = true;
                                first_page_landed |= !rows.is_empty();
                            }
                            self.timeline.splice(at..at, rows);
                        }
                        TimelineChange::Remove { at, len } => {
                            let end = (at + len).min(self.timeline.len());
                            if at < end {
                                self.timeline.drain(at..end);
                            }
                        }
                        TimelineChange::Update { at, msg } => {
                            if let Some(slot) = self.timeline.get_mut(at) {
                                *slot = msg;
                            }
                        }
                        TimelineChange::Tick { event_id, tick } => {
                            if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == event_id) {
                                msg.tick = tick;
                            }
                        }
                    }
                }
                if positional {
                    if self.divider_chat.as_deref() != Some(chat_id.as_str())
                        && empty_before
                        && first_page_landed
                    {
                        let read_through = self.load_read_through.take();
                        self.start_divider(chat_id.clone(), read_through);
                    }
                    self.place_divider();
                    // Any page landing in a context window answers the forward
                    // request (the only one such a window makes); the edge event
                    // says when there is nothing newer left.
                    if self.context_hit.is_some() {
                        self.loading_newer = false;
                    }
                }
                if loaded {
                    self.loading_older = false;
                }
                if page {
                    tx.settle();
                }
                self.note_read(tx);
            }
            BackendEvent::Members { chat_id, members } => {
                if chat_id == self.selected {
                    self.members = members;
                    self.plan_member_avatars();
                    // The list may arrive *after* the user typed `@` (the live
                    // fetch is async). Re-sync on the token still before the
                    // caret, not only when a popup was already open.
                    let (_, cursor) = self.composer.range();
                    if crate::mention::active_query(&self.composer.text, cursor).is_some() {
                        self.mention
                            .sync(&self.composer.text, cursor, &self.members);
                        if self.mention.open {
                            self.completion.close();
                        }
                    }
                }
            }
            BackendEvent::Typing { chat_id, names } => {
                if chat_id == self.selected {
                    self.typing.show(names, self.last_frame);
                }
            }
            BackendEvent::TimelineAppend { chat_id, msg } => {
                if chat_id == self.selected {
                    self.timeline.push(msg.clone());
                }
                let chat_type = self
                    .chat(&chat_id)
                    .map(|c| c.chat_type())
                    .unwrap_or(booplet_core::classify::ChatType::Dm);
                let preview = crate::util::one_line(
                    &preview_line(&msg.body, Some(msg.sender.as_str()), msg.mine, chat_type),
                    120,
                );
                if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                    chat.preview = preview;
                    chat.ts = msg.ts;
                    if chat_id != self.selected {
                        chat.unread = (chat.unread + 1).min(99);
                    }
                }
                self.chats.sort_by(inbox_order);
                // The notification policy (P11) runs after the row is updated, so
                // a toast and the badge tell the same story.
                self.notify_message(&chat_id, &msg, false);
                self.note_read(tx);
            }
            BackendEvent::TimelinePrepend { chat_id, rows } => {
                if chat_id == self.selected {
                    self.timeline.splice(0..0, rows);
                    // Older pages are not new: the divider stays on its event.
                    self.place_divider();
                }
                self.loading_older = false;
            }
            BackendEvent::TimelineContext {
                chat_id,
                target,
                rows,
            } => {
                if chat_id != self.selected {
                    return;
                }
                if rows.is_empty() {
                    // The SDK could not fetch a window (the event is gone, the
                    // room is not readable, the build failed): do not strand the
                    // reader in a read-only view with no rows.
                    self.pending_context = None;
                    self.toast("Could not open that message".into());
                    return;
                }
                // A context window is not a visit: the unread divider belongs to
                // the live tail, not to rows from months ago.
                self.divider = None;
                self.divider_chat = Some(chat_id.clone());
                self.context_hit = Some(target.clone());
                self.pending_context = None;
                self.loading_newer = false;
                self.context_at_end = false;
                self.timeline = rows;
                self.loading_older = false;
                self.fresh_after = crate::util::now_secs();
                tx.settle();
                tx.scroll_center(crate::keys::MessageRowKey::new(&target).as_str());
                self.flash_message(&target);
            }
            BackendEvent::TimelineEnd { chat_id, at_end } => {
                if chat_id != self.selected {
                    return;
                }
                self.loading_newer = false;
                // Only a context window has a forward edge to report; a live
                // tail that somehow answers must not retire the banner.
                if self.context_hit.is_some() {
                    self.context_at_end = at_end;
                }
            }
            BackendEvent::HistoryBatch(batch) => {
                if self.apply_history_batch(batch) {
                    tx.settle();
                }
            }
            BackendEvent::MediaBatch(batch) => {
                if self.apply_media_batch(batch) {
                    tx.settle();
                }
            }
            BackendEvent::MessageSearch(batch) => {
                if self.apply_global_batch(batch) {
                    tx.settle();
                }
            }
            BackendEvent::Media { key, bytes } => {
                self.update(AppMsg::MediaLoaded { key, bytes }, tx);
            }
            BackendEvent::MediaFailed { key } => {
                self.update(AppMsg::MediaFailed { key }, tx);
            }
            BackendEvent::SaveProgress {
                key,
                received,
                total,
            } => crate::file_save::progress(self, &key, received, total),
            BackendEvent::SaveFinished { key } => {
                crate::file_save::finished(self, &key);
            }
            BackendEvent::SaveFailed { key, why } => {
                crate::file_save::failed_why(self, &key, &why);
            }
            BackendEvent::Notice(text) => self.toast(text),
            BackendEvent::SendRejected { chat_id, body } => {
                // The send never became an echo: put the text back so a refused
                // live send cannot silently eat the draft (P12).
                if chat_id == self.selected {
                    if self.composer.text.trim().is_empty() {
                        self.composer.replace_text(body);
                        self.composer.focused = true;
                    }
                    // The send had already cleared the stored draft; resync it
                    // with the composer so leaving the chat cannot lose it.
                    self.update(AppMsg::DraftChanged, tx);
                } else {
                    // The user switched away before the refusal: keep the text
                    // as that chat's draft instead of dropping it.
                    self.drafts.insert(chat_id.clone(), body);
                    if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                        chat.draft = true;
                    }
                }
                self.toast("Could not send — your message is back in the composer".into());
            }
            BackendEvent::AttachmentRejected { chat_id, txn } => {
                // The upload refused before any echo: restore the staged row so
                // the file is not lost, and say why in the same fixed sentence
                // the other refusals use.
                if chat_id == self.selected
                    && let Some((pending, staged)) = self.pending_attach.take()
                    && pending == txn
                {
                    self.staged = Some(staged);
                    self.composer.focused = true;
                }
                self.upload = None;
                self.toast("Could not upload — the attachment is still staged".into());
            }
            BackendEvent::ReactionRejected {
                chat_id,
                msg_id,
                emoji,
            } => {
                // The optimistic pill is already on screen: undo exactly that
                // toggle and say it did not go out. A chat switch before the
                // failure has no visible row to correct.
                if chat_id != self.selected {
                    return;
                }
                // The local row still holds the optimistic state: `mine` means
                // the attempt was to add, so the rollback undoes an add.
                let removing = !self.reaction_is_mine(&msg_id, &emoji);
                self.apply_reaction_local(&msg_id, &emoji);
                self.toast(reaction_failure(removing));
            }
            BackendEvent::NeedsLogin(detail) => {
                if self.backend.is_live() {
                    // Live was chosen: no mock behind the sheet. The empty
                    // inbox plus the sign-in step is the whole fallback.
                    self.require_sign_in(Some(
                        detail.unwrap_or_else(|| "Sign in to Beeper".into()),
                    ));
                    return;
                }
                #[cfg(not(feature = "live"))]
                {
                    self.live_error = Some(detail.unwrap_or_else(|| "Sign in to Beeper".into()));
                    self.toast("Live session unavailable — using the mock".into());
                }
            }
            BackendEvent::Auth(event) => {
                self.wizard.live = self.backend.is_live();
                if matches!(event, AuthEvent::NeedsRecovery { .. }) {
                    // Sign-in succeeded but the session starts on the recovery
                    // step: nothing from the previous account may show behind it.
                    self.chats.clear();
                    self.timeline.clear();
                    self.selected.clear();
                    self.account_name.clear();
                    self.live_error = None;
                }
                let effect = self.wizard.auth_event(event);
                self.apply_wizard_effect(effect);
            }
        }
    }

    fn set_chats(&mut self, mut rows: Vec<Chat>) {
        rows.sort_by(inbox_order);
        self.chats = rows;
        if self.selected.is_empty() && !self.chats.is_empty() {
            // A live launch has no rows at construction: pick the chat this
            // store remembers when it is still in the inbox, else the first row
            // (the pinned one).
            let id = self
                .last_chat
                .clone()
                .filter(|id| self.chats.iter().any(|c| &c.id == id))
                .or_else(|| self.chats.first().map(|c| c.id.clone()))
                .unwrap_or_default();
            self.selected = id.clone();
            self.timeline = self.open_timeline(&id);
            self.begin_visit();
            // The launch's own chat is a probe open too: time its first picture.
            self.media_since = Some(std::time::Instant::now());
            self.media_first_painted = false;
        }
        // The room list also carries newly known avatar URIs: re-plan the open
        // chat's header photo even when the selection did not change.
        self.plan_header_avatar();
    }

    /// A row a backend update brought from unread to read was read somewhere
    /// else (Beeper syncs read state across clients): the note asking for
    /// attention is stale (booplet-48e). Reading here is covered by `send_read`
    /// and by opening the chat.
    fn withdraw_if_went_read(&mut self, id: &str, before: u32) {
        if before == 0 {
            return;
        }
        if self.chats.iter().any(|c| c.id == id && c.unread == 0) {
            self.desktop.withdraw(id);
        }
    }

    // -- switcher / toasts --------------------------------------------------

    fn open_switcher(&mut self) {
        self.switcher_open = true;
        self.switcher = TextEdit::new("");
        self.switcher.focused = true;
        self.switcher_active = 0;
        self.composer.focused = false;
    }

    fn close_switcher(&mut self) {
        self.switcher_open = false;
        self.switcher = TextEdit::new("");
        self.switcher_active = 0;
        self.composer.focused = true;
    }

    pub fn toast(&mut self, text: String) {
        let until = self.last_frame + 4.0;
        self.toasts.push(Toast {
            text,
            until,
            progress: false,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    /// A progress line: replace the last toast when it is one, so a download
    /// that reports every 256 KB does not fill the toast stack with percentages
    /// (booplet-nhu). The deadline is refreshed, so the line stays while the
    /// bytes keep landing.
    pub fn toast_progress(&mut self, text: String) {
        let until = self.last_frame + 4.0;
        if let Some(last) = self.toasts.last_mut().filter(|t| t.progress) {
            last.text = text;
            last.until = until;
            return;
        }
        self.toasts.push(Toast {
            text,
            until,
            progress: true,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    /// Apply a message from a place that has no `Tx` (a modal's dismiss
    /// callback). The request only mutates state, so a fresh `Tx` is honest.
    pub fn quiet(&mut self, msg: AppMsg) {
        let mut tx = Tx::default();
        self.update(msg, &mut tx);
    }

    /// The frame clock, in seconds since the window opened. The view reads it for
    /// anything that moves between frames (a voice note's position); it is the same
    /// clock `poll` is given, so the two never disagree.
    pub fn clock(&self) -> f64 {
        self.last_frame
    }

    // -- frame poll ---------------------------------------------------------

    /// Called once per frame. Returns true when visible state changed.
    pub fn poll(&mut self, t: f64, tx: &mut Tx) -> bool {
        let dt = (t - self.last_frame).clamp(0.0, 0.25);
        self.last_frame = t;
        self.now = crate::util::now_secs();
        let mut changed = false;

        // A notification click is an input from outside this window: open the
        // chat it names, then show/raise the window (with the portal's
        // activation token on Wayland) so it can take focus. Selecting first
        // means the window opens on the right room. A click changes nothing to
        // write to the account: read markers still need `can_write`.
        let clicks = self.desktop.take_clicks();
        if !clicks.is_empty() {
            for click in clicks {
                self.update(AppMsg::Select(click.chat_id), tx);
                match (self.handle.as_ref(), click.token.as_deref()) {
                    (Some(handle), Some(token)) if !token.is_empty() => handle.activate(token),
                    (Some(handle), _) => handle.open(),
                    (None, _) => {}
                }
            }
            changed = true;
        }

        // A tray click is the same input from outside: Show brings the window
        // back (with the host's activation token where Wayland needs one), Hide
        // leaves the process polling, and Quit ends it. This runs while the
        // window is hidden, which is exactly when the tray is the only input.
        let tray = self.tray.take_events();
        if !tray.is_empty() {
            for action in tray {
                match action {
                    crate::tray::TrayAction::Show { token } => {
                        match (self.handle.as_ref(), token.as_deref()) {
                            (Some(handle), Some(token)) if !token.is_empty() => {
                                handle.activate(token);
                            }
                            (Some(handle), _) => handle.open(),
                            (None, _) => {}
                        }
                    }
                    crate::tray::TrayAction::Hide => {
                        if let Some(handle) = self.handle.as_ref() {
                            handle.hide();
                        }
                    }
                    crate::tray::TrayAction::Quit => {
                        if let Some(handle) = self.handle.as_ref() {
                            handle.quit();
                        }
                    }
                }
            }
            changed = true;
        }
        // A new message changes the unread row; a hide or show changes the
        // first row. Both are cheap and only reach the tray thread on a change.
        self.push_tray_menu();

        // A decoded picture reports its real pixel size only after Rune's worker
        // finishes. Re-weigh it against the media budget here, on the frame the
        // worker wakes, so a server-returned original cannot hide behind the
        // requested-thumbnail estimate.
        if self.media.settle_weights() {
            changed = true;
        }

        // A voice note plays on the frame clock: each frame it moves the played
        // portion on and asks for the next one, and at the end (or paused) it asks
        // for nothing. A note whose message left the timeline cannot keep playing.
        if let Some(id) = self.voice.id.clone() {
            if self.timeline.iter().all(|m| m.id != id) {
                self.voice.stop();
                self.audio.stop();
                changed = true;
            } else if self.voice.tick(t, tx) {
                changed = true;
                if self.voice.is_playing() {
                    // The frame clock drives the waveform; pushing it into the
                    // sink corrects any drift in the audio callback.
                    self.audio.tick(self.voice.position_ms(t).max(0.0) as u64);
                } else if self.voice.ended {
                    self.audio.end();
                }
            }
        }
        // A reply jump's ring fades out on its own.
        if self.flash.is_some() && t > self.flash_until {
            self.flash = None;
            changed = true;
        }
        // An action bar belongs to a message; one that is no longer in the
        // timeline cannot keep it.
        if let Some(id) = self.actions_msg.clone()
            && self.timeline.iter().all(|m| m.id != id)
        {
            self.actions_msg = None;
            changed = true;
        }
        // Message popovers are about one row: a redaction or a replaced page
        // closes them instead of leaving a menu over a stranger.
        if self.menus.prune(&self.timeline) {
            changed = true;
        }
        // Typing is transient. While it is up, wake once when it is due; a
        // cleared row asks for no frames at all, so the window rests.
        if self.typing.poll(t) {
            changed = true;
        }
        if let Some(due) = self.typing.wake_at() {
            tx.wake_at(due);
        }
        // P11: the root's drawn width, one frame behind. The breakpoint decision
        // for chat info reads this (not the immediate viewport), so the *next*
        // commit carries the panel between dock and sheet on Rune's layout spring
        // instead of the resize frame, which Rune lays out instantly.
        let drawn_w = self.drawn_width;
        let drawn_h = self.drawn_height;
        if drawn_h > 0.0 && (drawn_h - self.height).abs() > 0.5 {
            self.height = drawn_h;
            changed = true;
        }
        if drawn_w > 0.0 && (drawn_w - self.width).abs() > 0.5 {
            let knew = self.frame_known;
            self.width = drawn_w;
            self.frame_known = true;
            changed = true;
            if knew {
                // An input did not cause this commit, so say the motion is meant:
                // without it the breakpoint would land at once like a poll's.
                tx.animated();
            }
        }
        // The find bar's hit list follows the timeline (a page prepended above it,
        // a message arriving below, a chat switch) without every mutation site
        // knowing search exists. Hits are held by id, so this updates the count,
        // never the reader's place.
        if self.search_tick() {
            changed = true;
        }
        // The Chat Info panel's shared-media pass: the mock is pumped one page a
        // frame, and a live grid plans its thumbnails. Paint-only for live, so a
        // scroll or a delivery does not ask for an extra view pass.
        if self.info_media_tick() {
            changed = true;
        }

        // A live backend delivers events on a channel. It also holds the window's
        // waker (`Backend::set_waker`), so every queued event wakes this poll:
        // there is no periodic drain. A resting window asks for no frames at all
        // (the idle-CPU rule); the sync thread's first event asks for one.
        if self.events.is_some() {
            let mut arrived = false;
            for _ in 0..32 {
                let event = self.events.as_ref().and_then(|rx| rx.try_recv().ok());
                let Some(event) = event else { break };
                match event {
                    // Media decodes on Rune's image worker and paints through its
                    // own handle; the delivery still goes through the one media
                    // hook P2's view reads.
                    BackendEvent::Media { key, bytes } => {
                        self.update(AppMsg::MediaLoaded { key, bytes }, tx)
                    }
                    BackendEvent::MediaFailed { key } => {
                        self.update(AppMsg::MediaFailed { key }, tx)
                    }
                    event => self.backend_event(event, tx),
                }
                changed = true;
                arrived = true;
            }
            if arrived {
                // A message the server brought still animates: its row slides
                // to its new place and the unread badge pops. Rune would land an
                // uncaused commit instantly, which is the "nothing jumps" rule
                // this package is asked to keep.
                tx.animated();
            }
        }

        // The delivery tick walks ◷ → ✓ → ✓✓ → blue ✓✓ over ~1.4 s, each stage a
        // new keyed glyph that springs in (P12 added the pending clock, which the
        // live timeline also reports for an unacknowledged echo).
        if let Some((id, started)) = self.tick.clone() {
            if started < 0.0 {
                self.tick = Some((id.clone(), t));
            } else {
                let elapsed = t - started;
                let want = if elapsed > 1.35 {
                    Tick::Read
                } else if elapsed > 0.75 {
                    Tick::Delivered
                } else if elapsed > 0.30 {
                    Tick::Sent
                } else {
                    Tick::Sending
                };
                if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == id) {
                    if msg.tick.stage() < want.stage() {
                        msg.tick = want;
                        changed = true;
                    }
                }
                if elapsed > 2.6 {
                    self.tick = None;
                }
            }
        }

        // The attachment upload's ring walks while its row is sending. The
        // fraction is a working signal on the frame clock (the SDK does not
        // expose per-byte progress through the queued attachment path); when the
        // row leaves Sending the ring unmounts, and the sent tick takes over.
        if let Some((id, started)) = self.upload.clone() {
            if started < 0.0 {
                self.upload = Some((id, t));
                tx.wake_after(std::time::Duration::from_millis(16));
            } else if self
                .timeline
                .iter()
                .find(|m| m.id == id)
                .is_some_and(|m| m.tick == Tick::Sending)
            {
                tx.wake_after(std::time::Duration::from_millis(16));
            } else {
                self.upload = None;
                changed = true;
            }
        }
        // A live attachment has an echo once the timeline carries its row: the
        // pre-echo restore no longer applies.
        if let Some((txn, _)) = &self.pending_attach
            && self.timeline.iter().any(|m| &m.id == txn)
        {
            self.pending_attach = None;
        }

        // Mock stream: one incoming message every ~3 s while enabled. A live
        // build has no stream field and its messages arrive from the backend.
        #[cfg(not(feature = "live"))]
        if self.stream && !self.backend.is_live() {
            tx.wake_after(std::time::Duration::from_millis(500));
            if t - self.stream_at > 3.0 {
                self.stream_at = t;
                self.stream_tick();
                changed = true;
                tx.animated();
            }
        }

        // Scroll bookkeeping, published live by the viewport (no commit/frame).
        let [offset, max] = self.scroll_at.get();
        let show_latest = max > 0.0 && max - offset > 220.0;
        if show_latest != self.show_latest {
            self.show_latest = show_latest;
            changed = true;
        }
        let at_top = max > 60.0 && offset < 24.0;
        if at_top != self.at_top {
            self.at_top = at_top;
            changed = true;
        }
        // The read policy's half of the same numbers (booplet-9yd): a receipt is
        // for a reader who is at the newest event, and this is where that is
        // decided. The tick also schedules its own wake, so an idle chat still
        // sends the marker once.
        self.at_bottom = crate::read_policy::at_bottom([offset, max]);
        self.read_tick(t, tx);
        // Back-pagination: reaching the top loads one page. The viewport's
        // `scroll_anchor()` keeps the reader's row in place across the prepend.
        if at_top && !self.loading_older && self.pages < MAX_PAGES && t - self.last_prepend > 1.5 {
            self.last_prepend = t;
            self.load_older();
            changed = true;
        }

        // The wizard's mock scan: one poll per second while a QR or code step
        // waits, and no timer at all otherwise. A complete step asks for
        // nothing, so the window goes back to zero idle frames. Mock-only.
        #[cfg(not(feature = "live"))]
        if let Some(due) = self.wizard.wake_at(t) {
            tx.wake_at(due);
            if self.wizard.tick(t) {
                changed = true;
                tx.animated();
            }
        }

        if !self.toasts.is_empty() {
            let now = self.last_frame;
            let before = self.toasts.len();
            self.toasts.retain(|toast| toast.until > now);
            if self.toasts.len() != before {
                changed = true;
            }
            tx.wake_after(std::time::Duration::from_millis(500));
        }
        let _ = dt;
        changed
    }
}

// ---------------------------------------------------------------------------
// Composer: emoji picker, `:shortcode:` completion, reply/edit mode
// ---------------------------------------------------------------------------
//
// The picker and the completion popup are one dataset with two surfaces: a pick in either
// place updates the same recents, so the next open shows it. Nothing here takes focus away
// from the composer — that is what keeps the picker feeling attached to the input rather
// than to the window.
impl AppState {
    fn toggle_picker(&mut self, tx: &mut Tx) {
        if self.picker.open {
            self.close_picker(tx);
            return;
        }
        self.attach_menu = false;
        self.picker.open = true;
        self.picker.active = 0;
        self.picker.query.clear();
        self.completion.close();
        self.mention.close();
        self.focus_composer(tx);
    }

    fn close_picker(&mut self, tx: &mut Tx) {
        self.picker.open = false;
        self.picker.query.clear();
        self.picker.active = 0;
        self.focus_composer(tx);
    }

    /// The composer owns the keyboard whether the picker was opened by a click (which moves
    /// focus to the button) or by a key. Typing must keep filtering the picker.
    fn focus_composer(&mut self, tx: &mut Tx) {
        self.composer.focused = true;
        tx.focus(crate::keys::ComposerKey::raw().as_str(), false);
    }

    /// After the grid changes (filter, category, tone), keep the ring on a cell and in view.
    fn picker_active_changed(&mut self, tx: &mut Tx) {
        self.picker.clamp();
        let key = crate::keys::PickerCellKey::new(self.picker.active.to_string());
        tx.scroll_into_view(key.as_str());
    }

    /// Insert the highlighted cell at the caret. The picker stays open for a second pick;
    /// the query clears so the full grid comes back.
    fn accept_picker(&mut self, tx: &mut Tx) {
        let Some(emoji) = self.picker.active_emoji() else {
            return;
        };
        let glyph = self.picker.glyph(emoji).to_string();
        self.picker.remember(emoji);
        self.composer.insert(&glyph);
        self.picker.query.clear();
        self.picker.active = 0;
        self.picker.group = None;
        self.focus_composer(tx);
    }

    fn compose_changed(&mut self, tx: &mut Tx) {
        // One draft path: the inbox's `Draft:` preview and per-chat drafts stay in step with
        // the emoji work below.
        self.update(AppMsg::DraftChanged, tx);
        if self.picker.open {
            // Typing went to the picker's query, not the draft; nothing to complete.
            self.mention.close();
            return;
        }
        let (start, end) = self.composer.range();
        if start == end
            && let Some((open, close, name)) =
                booplet_core::emoji::complete_token(&self.composer.text, end)
            && let Some(emoji) = booplet_core::emoji::lookup(name)
        {
            // The closing colon completes the token: `:joy:` becomes the glyph plus a space.
            let glyph = self.picker.glyph(emoji).to_string();
            self.picker.remember(emoji);
            let next = self.composer.text[close..].chars().next();
            let text = crate::emoji::insertion(&glyph, next);
            self.composer.set_selection(open, close);
            self.composer.insert(&text);
            self.completion.close();
            self.mention.close();
            return;
        }
        let cursor = end;
        let recents = self.picker.recents.clone();
        self.completion.sync(&self.composer.text, cursor, &recents);
        if self.completion.open {
            // One caret popup at a time; `:` wins while it has a hit.
            self.mention.close();
        } else {
            self.mention
                .sync(&self.composer.text, cursor, &self.members);
        }
    }

    /// Insert the highlighted member as one pill at the caret. The id travels
    /// in the pill, so the send path never re-parses a display name.
    fn accept_mention(&mut self, tx: &mut Tx) {
        let Some(member) = self.mention.current().cloned() else {
            return;
        };
        let (_, cursor) = self.composer.range();
        let Some(trigger) = crate::mention::active_query(&self.composer.text, cursor) else {
            self.mention.close();
            return;
        };
        let next = self.composer.text[cursor..].chars().next();
        self.composer.replace_with_pill(
            trigger.start..cursor,
            member.user_id.clone(),
            &member.name,
        );
        // One space so the next word is not glued to the pill, unless the caret
        // already has whitespace after it. It is outside the pill, so a second
        // Backspace deletes it before the token.
        if next.is_none_or(|c| !c.is_whitespace()) {
            self.composer.insert(" ");
        }
        self.mention.close();
        self.focus_composer(tx);
    }

    /// The composer's draft as one outgoing message, mention pills included.
    ///
    /// `body` is trimmed, so every pill range moves by the trimmed prefix; a
    /// range the body can no longer hold (a bug, or a pill at a trimmed edge)
    /// is dropped rather than sent as a broken anchor.
    fn outgoing(&self, reply_to: Option<String>) -> booplet_ui_model::Outgoing {
        let text = &self.composer.text;
        let body = text.trim().to_string();
        let lead = text.len() - text.trim_start().len();
        let mut pills = Vec::new();
        for (range, user_id) in self.composer.pills() {
            if !user_id.starts_with('@') {
                continue;
            }
            let start = range.start.saturating_sub(lead);
            let end = range.end.saturating_sub(lead).min(body.len());
            if let Some(pill) = booplet_core::mentions::pill_at(&body, start..end, user_id) {
                pills.push(pill);
            }
        }
        booplet_ui_model::Outgoing::with_mentions(
            body,
            booplet_core::mentions::sorted(pills),
            reply_to,
        )
    }

    fn accept_completion(&mut self, tx: &mut Tx) {
        let Some(emoji) = self.completion.current() else {
            return;
        };
        let glyph = self.picker.glyph(emoji).to_string();
        self.picker.remember(emoji);
        let (_, cursor) = self.composer.range();
        // Recompute the token at accept time: the caret may have moved since the popup
        // synced, and a stale range would replace the wrong text.
        if let Some(trigger) = booplet_core::emoji::active_query(&self.composer.text, cursor) {
            let next = self.composer.text[cursor..].chars().next();
            let text = crate::emoji::insertion(&glyph, next);
            self.composer.set_selection(trigger.start, cursor);
            self.composer.insert(&text);
        } else {
            self.composer.insert(&glyph);
        }
        self.completion.close();
        self.focus_composer(tx);
    }

    fn start_reply(&mut self, sender: String, excerpt: String, msg_id: Option<String>) {
        if let Some(reason) = self.reply_block() {
            self.toast(reason.into());
            return;
        }
        self.mode = Some(crate::compose_mode::Mode::reply(sender, excerpt, msg_id));
        self.completion.close();
        self.mention.close();
        self.picker.open = false;
        self.composer.focused = true;
    }

    fn start_edit(&mut self, id: &str) {
        if !self.can_compose() {
            self.toast("This build cannot edit".into());
            return;
        }
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        // The network half first: an unsupported edit or an older-than-the-
        // bridge's-limit message never reaches the composer. An edit also needs
        // text to put there: a voice note or an image has none here (a caption
        // edit is P2's timeline work), and a redacted row is not editable.
        if let Some(reason) = self.edit_block(msg) {
            self.toast(reason.into());
            return;
        }
        let mode = crate::compose_mode::Mode::edit(msg, self.composer.text.clone());
        let body = msg.body.clone();
        let mentions = msg.mentions.clone();
        self.mode = Some(mode);
        self.composer.replace_text(body);
        // Re-seed the row's mention pills: an edit that leaves them alone must
        // keep the rich mention instead of sending the bare display name. The
        // label is the text already in the body, so this only restores the mark.
        for mention in mentions.iter().rev() {
            let label = self
                .composer
                .text
                .get(mention.start..mention.end)
                .unwrap_or_default()
                .to_owned();
            if !mention.user_id.starts_with('@') || label.is_empty() {
                continue;
            }
            self.composer.replace_with_pill(
                mention.start..mention.end,
                mention.user_id.clone(),
                &label,
            );
        }
        self.composer.set_caret(self.composer.text.len());
        self.composer.focused = true;
        self.completion.close();
        self.mention.close();
        self.picker.open = false;
    }

    fn cancel_mode(&mut self) {
        if let Some(restored) = self.mode.take() {
            if let Some(draft) = restored.restored_draft() {
                let draft = draft.to_string();
                self.composer.replace_text(draft);
                self.composer.set_caret(self.composer.text.len());
            }
        }
        self.composer.focused = true;
    }

    /// The composer's Enter: an edit saves in place, a reply sends with its quote, anything
    /// else is a plain send. A refused or empty submit keeps the mode so nothing is lost.
    fn submit(&mut self, tx: &mut Tx) {
        let body = self.composer.text.trim().to_string();
        if crate::compose_mode::count(&body) > crate::compose_mode::MAX_CHARS {
            self.toast(format!(
                "Message too long — {} characters, the limit is {}",
                crate::compose_mode::count(&body),
                crate::compose_mode::MAX_CHARS
            ));
            return;
        }
        let Some(mode) = self.mode.take() else {
            if self.staged.is_some() {
                self.queue_staged(None, tx);
            } else {
                self.send(tx);
            }
            return;
        };
        if !self.can_compose()
            || (body.is_empty() && self.staged.is_none() && self.staged_more.is_empty())
        {
            // Put the mode back; the bar stays and the draft is untouched.
            self.mode = Some(mode);
            if !self.can_compose() {
                self.toast("This build cannot send".into());
            }
            return;
        }
        if mode.is_edit() {
            let Some(msg_id) = (match &mode {
                crate::compose_mode::Mode::Edit { msg_id, .. } => Some(msg_id.clone()),
                _ => None,
            }) else {
                self.mode = Some(mode);
                return;
            };
            if self.backend.is_live() {
                let chat_id = self.selected.clone();
                let outgoing = self.outgoing(None);
                if !crate::write_live::submit_edit(&*self.backend, &chat_id, &msg_id, &outgoing) {
                    self.mode = Some(mode);
                    self.toast("Could not edit this message — try again".into());
                    return;
                }
                self.composer.clear();
                self.composer.focused = true;
                self.toast("Message edited".into());
                return;
            }
            if crate::compose_mode::apply_edit(&mut self.timeline, &msg_id, &body) {
                self.composer.clear();
                self.composer.focused = true;
                self.toast("Message edited".into());
            } else {
                // The row is gone (a redaction or a chat switch): never edit a neighbour.
                self.mode = Some(mode);
            }
            return;
        }
        let reply = mode.reply_ref();
        if self.staged.is_some() {
            self.queue_staged(reply, tx);
            return;
        }
        self.send_with_reply(reply, tx);
    }

    // -- attachments: the picker seam, staging and the one upload path --------

    /// Open the picker for `kind`, then stage its answer.
    ///
    /// Staging is a local act: it works on a read-only account too (the row and
    /// its caption prepare locally, Send refuses with the existing toast). Only
    /// the picker is allowed to touch the desktop, and it is the injected seam.
    fn stage_attach(&mut self, kind: AttachKind, tx: &mut Tx) {
        self.attach_menu = false;
        if let Some(reason) = self.attach_block(kind) {
            self.toast(reason.into());
            return;
        }
        if self.mode.is_some() {
            self.toast("Finish the edit or reply first".into());
            return;
        }
        let Some(picked) = self.file_picker.pick(kind.pick_kind()) else {
            // A cancel (or a system with no dialog installed) stages nothing.
            self.focus_composer(tx);
            return;
        };
        if !kind.pick_kind().accepts(&picked.path) {
            self.toast(kind.label().to_string() + " needs a matching file type");
            return;
        }
        self.stage_picked(picked, kind, tx);
    }

    /// A dropped file (or the first of several).
    ///
    /// Called from the composer's `on_drop_files`; a drop is the OS's own file
    /// handle, so there is no picker and no portal at all.
    pub fn stage_dropped(&mut self, paths: &[std::path::PathBuf], tx: &mut Tx) {
        if paths.is_empty() {
            return;
        }
        if self.mode.is_some() {
            self.toast("Finish the edit or reply first".into());
            return;
        }
        // A drop carries every file the user dragged: stage them all, and the
        // next Send queues one media event per file with the caption on the
        // first (the multi-attachment half of the write build).
        for path in paths {
            let kind = AttachKind::for_path(path);
            if let Some(reason) = self.attach_block(kind) {
                self.toast(reason.into());
                continue;
            }
            match PickedFile::at(path.clone()) {
                Some(picked) => self.stage_picked(picked, kind, tx),
                None => self.toast(attachment::picker::Refusal::Unreadable.toast()),
            }
        }
    }

    /// A pasted image, as the clipboard's PNG bytes.
    ///
    /// Called from the composer field's `on_input_paste`, which returns `true`
    /// so the PNG is never typed into the draft as text.
    pub fn stage_pasted(&mut self, bytes: std::sync::Arc<[u8]>, tx: &mut Tx) {
        if let Some(reason) = self.attach_block(AttachKind::Photo) {
            self.toast(reason.into());
            return;
        }
        if self.mode.is_some() {
            self.toast("Finish the edit or reply first".into());
            return;
        }
        let size = bytes.len() as u64;
        if let Err(refusal) = attachment::picker::check_size(size, self.max_upload_size()) {
            self.toast(refusal.toast());
            return;
        }
        self.attach_seq += 1;
        let staged = Staged::from_pasted(format!("pasted-image-{}.png", self.attach_seq), bytes);
        #[cfg(not(feature = "live"))]
        let mut staged = staged;
        #[cfg(not(feature = "live"))]
        {
            staged.photo = Some((self.attach_seq + 2) % self.photos.len().max(1));
        }
        self.stage_slot(staged);
        self.focus_composer(tx);
    }

    /// Put one prepared attachment in the first free staging slot. A second and
    /// further file joins the same send instead of replacing the first.
    fn stage_slot(&mut self, staged: Staged) {
        if self.staged.is_none() {
            self.staged = Some(staged);
        } else {
            self.staged_more.push(staged);
        }
    }

    /// The one gate every staging path shares: the size budget, the staged row
    /// and its thumbnail. Nothing is read from the file here beyond metadata.
    fn stage_picked(&mut self, picked: PickedFile, kind: AttachKind, tx: &mut Tx) {
        if let Err(refusal) = attachment::picker::check_size(picked.size, self.max_upload_size()) {
            self.toast(refusal.toast());
            return;
        }
        self.attach_seq += 1;
        let mut staged = Staged::from_picked(&picked, kind);
        if kind == AttachKind::Photo {
            // The mock scenes and unit tests keep a deterministic thumbnail; a
            // real window decodes the picked file on Rune's image worker.
            #[cfg(not(feature = "live"))]
            {
                staged.photo = Some((self.attach_seq + 2) % self.photos.len().max(1));
            }
            if let Some(decoder) = &self.attach_decoder {
                staged.preview = Some(decoder.file(&picked.path, 44.0, 2.0));
            }
        }
        self.stage_slot(staged);
        self.attach_menu = false;
        self.drop_hover = false;
        self.focus_composer(tx);
    }

    /// The server's mocked upload budget, which the staged row is checked
    /// against before a byte leaves the process.
    pub fn max_upload_size(&self) -> u64 {
        let limit = self.backend.max_upload_size();
        if limit == 0 {
            DEFAULT_MAX_UPLOAD
        } else {
            limit
        }
    }

    /// The staged attachment's upload fraction, for the sending row's ring.
    pub fn upload_fraction(&self, txn: &str) -> Option<f32> {
        let (id, started) = self.upload.as_ref()?;
        if id != txn || *started < 0.0 {
            return None;
        }
        let elapsed = (self.last_frame - started).max(0.0);
        // Fast at first, then easing out; the ring is a "working" signal, not a
        // byte counter (the SDK does not expose per-byte progress here).
        Some((elapsed / 1.1).clamp(0.06, 0.97) as f32)
    }

    /// Queue every staged attachment: the first carries the composer's caption
    /// and clears the draft, the rest follow as their own media events. One Send
    /// with several files is the multi-attachment half of the write build.
    fn queue_staged(&mut self, reply: Option<ReplyRef>, tx: &mut Tx) {
        let Some(first) = self.staged.take() else {
            self.send_with_reply(reply, tx);
            return;
        };
        let more = std::mem::take(&mut self.staged_more);
        let mut rest = more.into_iter();
        if !self.queue_attachment(first, reply.clone(), tx, true) {
            self.staged_more.extend(rest);
            return;
        }
        while let Some(extra) = rest.next() {
            if !self.can_compose() {
                self.staged_more.push(extra);
                self.staged_more.extend(rest);
                break;
            }
            self.queue_attachment(extra, reply.clone(), tx, false);
        }
    }

    /// Queue one staged attachment. `primary` is the first file of the send: it
    /// owns the caption, the composer clear and the upload ring.
    ///
    /// Mock: a local media row with the same delivery tick a text send gets.
    /// Live-write: one `live_write::send_attachment` through the backend, whose
    /// timeline makes the local echo; a default build has no call site and
    /// refuses with the read-only toast.
    fn queue_attachment(
        &mut self,
        staged: Staged,
        reply: Option<ReplyRef>,
        tx: &mut Tx,
        primary: bool,
    ) -> bool {
        if !self.can_compose() {
            if primary {
                self.staged = Some(staged);
            } else {
                self.staged_more.push(staged);
            }
            self.toast("This build cannot send".into());
            return false;
        }
        if primary {
            self.note_typing(false);
        }
        // The caption is the composer's draft as an `Outgoing`: an `@` mention
        // in it keeps its pill ranges, so the media event (or the split text
        // event) carries `formatted_body`/`m.mentions` exactly as a send does.
        let caption = if primary {
            self.outgoing(None)
        } else {
            booplet_ui_model::Outgoing::plain(String::new(), None)
        };
        let Some(chat) = self.selected_chat() else {
            if primary {
                self.staged = Some(staged);
            } else {
                self.staged_more.push(staged);
            }
            return false;
        };
        let chat_type = chat.chat_type();
        let chat_id = self.selected.clone();
        let now = crate::util::now_secs();
        self.attach_seq += 1;
        let txn = format!("{chat_id}-attach-{}-{}", now, self.attach_seq);

        if crate::write_live::echo_from_timeline(&*self.backend) {
            // The live adapter owns the echo; the ring walks from the submit
            // until the echo reports Sent (or Failed, where retry is offered).
            let reply_to = reply.as_ref().and_then(|r| r.event_id.clone());
            if !crate::write_live::submit_attachment(
                &*self.backend,
                &chat_id,
                &staged,
                (!caption.body.is_empty()).then_some(&caption),
                reply_to.as_deref(),
                &txn,
            ) {
                if primary {
                    self.staged = Some(staged);
                } else {
                    self.staged_more.push(staged);
                }
                self.toast("Could not start the upload — the attachment is still staged".into());
                return false;
            }
            if primary {
                self.upload = Some((txn.clone(), -1.0));
            }
            self.pending_attach = Some((txn, staged.clone()));
            // The upload is accepted: this visit's divider is cleared for good.
            self.clear_divider();
            self.now = now;
            if primary {
                self.composer.clear();
                self.clear_draft(&chat_id);
                self.focus_composer(tx);
            }
            tx.scroll_to_bottom(TimelineKey::raw().as_str());
            return true;
        }

        #[cfg(not(feature = "live"))]
        let seq = self.sent.get(&chat_id).map(|v| v.len()).unwrap_or(0);
        let mut msg = Msg::new(
            txn.clone(),
            "You",
            if caption.body.is_empty() {
                staged.name.clone()
            } else {
                caption.body.clone()
            },
            true,
            now,
        );
        msg.fresh = true;
        msg.tick = Tick::Sending;
        msg.media = staged.kind.media();
        #[cfg(not(feature = "live"))]
        {
            msg.photo = staged.photo.or_else(|| {
                (staged.kind == AttachKind::Photo).then(|| (seq + 2) % self.photos.len().max(1))
            });
        }
        #[cfg(feature = "live")]
        {
            msg.photo = None;
        }
        msg.reply = reply;
        self.clear_divider();
        self.sent
            .entry(chat_id.clone())
            .or_default()
            .push(msg.clone());
        self.timeline.push(msg);
        if primary {
            self.tick = Some((txn.clone(), -1.0));
            self.upload = Some((txn, -1.0));
        }
        self.now = now;
        let described = if caption.body.is_empty() {
            format!("{} (attachment)", staged.kind.label())
        } else {
            caption.body.clone()
        };
        let preview = crate::util::one_line(&preview_line(&described, None, true, chat_type), 120);
        if let Some(row) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            row.preview = preview;
            row.ts = now;
            row.unread = 0;
            row.draft = false;
            row.tick = Tick::Sending;
        }
        if primary {
            self.composer.clear();
            self.clear_draft(&chat_id);
            self.focus_composer(tx);
        }
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
        true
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
