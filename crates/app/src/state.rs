//! Shared application state: filters, spaces, current selection, and the actions
//! the widgets trigger. Keeps widgets dumb and the backend boundary clean.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::backend::Backend;
use crate::live::proto::ChatDiff;
use crate::media_cache::BoundedCache;
use crate::model::*;
use crate::ui::chat::ChatPane;
use crate::ui::inbox::InboxPane;
use crate::ui::spacebar::Spacebar;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Inbox,
    Archive,
    LowPriority,
}

impl Space {
    pub fn title(self) -> &'static str {
        match self {
            Space::Inbox => "Inbox",
            Space::Archive => "Archive",
            Space::LowPriority => "Low priority",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterKind {
    All,
    Unread,
    Dms,
    Groups,
}

fn ordering(o: std::cmp::Ordering) -> gtk::Ordering {
    match o {
        std::cmp::Ordering::Less => gtk::Ordering::Smaller,
        std::cmp::Ordering::Equal => gtk::Ordering::Equal,
        std::cmp::Ordering::Greater => gtk::Ordering::Larger,
    }
}

#[derive(Default, Clone)]
pub struct Criteria {
    pub space: Option<Space>,
    pub network: Option<Network>,
    pub kind: Option<FilterKind>,
    pub search: String,
}

impl Criteria {
    pub fn matches(&self, c: &ChatData) -> bool {
        if c.hidden {
            return false;
        }
        let space = self.space.unwrap_or(Space::Inbox);
        let in_space = match space {
            Space::Inbox => !c.archived && !c.low_priority,
            Space::Archive => c.archived,
            Space::LowPriority => c.low_priority && !c.archived,
        };
        if !in_space {
            return false;
        }
        if let Some(net) = self.network {
            if c.network != net {
                return false;
            }
        }
        if let Some(kind) = self.kind {
            let ok = match kind {
                FilterKind::All => true,
                FilterKind::Unread => c.unread > 0,
                FilterKind::Dms => c.is_dm,
                FilterKind::Groups => !c.is_dm,
            };
            if !ok {
                return false;
            }
        }
        if !self.search.is_empty() {
            let q = self.search.to_lowercase();
            if !c.name.to_lowercase().contains(&q)
                && !c.preview.to_lowercase().contains(&q)
                && !c.network.label().to_lowercase().contains(&q)
            {
                return false;
            }
        }
        true
    }
}

#[derive(Default, Clone, Copy)]
pub struct Counts {
    pub inbox: u32,
    pub archive: u32,
    pub low: u32,
    /// Unread chats per network, partitioned by space. The sums never exceed
    /// the matching space count (no double counting): a network badge is a
    /// breakdown of the space badge, not an additional count.
    pub network_inbox: [u32; 6],
    pub network_archive: [u32; 6],
    pub network_low: [u32; 6],
}

impl Counts {
    /// Count one chat. `counts()` feeds every store row through this.
    pub fn add(&mut self, d: &ChatData) {
        if d.hidden || d.unread == 0 {
            return;
        }
        let idx = Network::ALL.iter().position(|n| *n == d.network);
        if !d.archived && !d.low_priority {
            self.inbox += 1;
            if let Some(idx) = idx {
                self.network_inbox[idx] += 1;
            }
        } else if d.archived {
            self.archive += 1;
            if let Some(idx) = idx {
                self.network_archive[idx] += 1;
            }
        } else {
            self.low += 1;
            if let Some(idx) = idx {
                self.network_low[idx] += 1;
            }
        }
    }

    /// Per-network unread counts for the space whose badge they break down.
    pub fn network_for(&self, space: Space) -> &[u32; 6] {
        match space {
            Space::Inbox => &self.network_inbox,
            Space::Archive => &self.network_archive,
            Space::LowPriority => &self.network_low,
        }
    }
}

pub struct AppState {
    pub backend: Rc<dyn Backend>,
    pub store: gio::ListStore,
    pub filter: gtk::CustomFilter,
    pub sort_model: gtk::SortListModel,
    pub criteria: Rc<RefCell<Criteria>>,
    pub space: Cell<Space>,
    pub network: Cell<Option<Network>>,
    pub kind: Cell<FilterKind>,

    pub current_chat: RefCell<Option<ChatSummary>>,
    pub spacebar: RefCell<Option<Rc<Spacebar>>>,
    pub inbox: RefCell<Option<Rc<InboxPane>>>,
    pub chat: RefCell<Option<Rc<ChatPane>>>,
    pub window: RefCell<Option<gtk::ApplicationWindow>>,
    pub toast: RefCell<Option<gtk::Label>>,

    /// Row id → position in `store`. Kept in sync with every diff so later
    /// room updates (which carry an id, not a stale index) can be applied.
    pub chat_index: RefCell<HashMap<String, usize>>,
    pub sorter: gtk::CustomSorter,
    pub accounts: RefCell<Vec<AccountData>>,
    pub account_name: RefCell<String>,
    /// Decoded avatars, bounded by `media_cache`.
    pub textures: Rc<RefCell<BoundedCache<gtk::cairo::ImageSurface>>>,
    /// Decoded timeline images (larger, separate and tighter bound).
    pub media_textures: Rc<RefCell<BoundedCache<gtk::cairo::ImageSurface>>>,
    pub texture_requests: RefCell<HashSet<String>>,

    /// Root stack: boot / onboarding / main shell.
    pub root_stack: RefCell<Option<gtk::Stack>>,
    pub shell_installed: Cell<bool>,
    pub shell_first_batch: Cell<bool>,
    pub events: RefCell<Option<std::sync::mpsc::Receiver<crate::live::proto::BackendEvent>>>,
    pub onboarding: RefCell<Option<Rc<crate::ui::onboarding::Onboarding>>>,

    /// Settings popout + add-network wizard (one each; reused if reopened).
    pub accounts_window: RefCell<Option<gtk::Window>>,
    pub wizard: RefCell<Option<gtk::Window>>,
    /// Right-hand Chat Info panel.
    pub info_split: RefCell<Option<adw::OverlaySplitView>>,
    /// Full media files staged for playback (live downloads + mock assets).
    pub media_files: RefCell<HashMap<String, std::path::PathBuf>>,
    pub media_file_requests: RefCell<HashSet<String>>,
    /// One process-wide voice player: switching notes stops the old pipeline.
    pub voice: Rc<crate::ui::voice::VoicePlayer>,
    /// Inbox alert banners the user dismissed for the current account state.
    pub alerts_dismissed: RefCell<HashSet<String>>,
    /// The open image/video viewer (owned here so closing frees its textures).
    pub viewer: RefCell<Option<Rc<crate::ui::viewer::Viewer>>>,
    /// Narrow single-chat ("side window") layout. `None` until the shell is
    /// installed; widgets hold this state to avoid a second copy of the mode.
    pub compact: RefCell<Option<Rc<crate::ui::compact::CompactShell>>>,
    /// True while the compact layout is active. Read by row/timeline code so
    /// narrow-specific sizing does not need a second source of truth.
    pub compact_mode: Cell<bool>,
    /// Per-chat composer drafts (chat id → text). Kept in memory only; the
    /// inbox row shows `Draft: …` while one exists.
    pub drafts: RefCell<HashMap<String, String>>,
    /// The preview a chat had before a draft replaced it, restored when the
    /// draft is emptied or sent.
    draft_prev_preview: RefCell<HashMap<String, String>>,
    /// One pending debounced inbox-preview flush for drafts: (chat, latest text).
    draft_pending: Rc<RefCell<Option<(ChatSummary, String)>>>,
    /// True while the debounce timer above is armed (shared with the timer).
    draft_flush_pending: Rc<Cell<bool>>,
}

impl AppState {
    pub fn new(backend: Rc<dyn Backend>) -> Rc<Self> {
        let chats = backend.chats();
        let store = gio::ListStore::new::<ChatSummary>();
        store.extend_from_slice(&chats);

        let criteria = Rc::new(RefCell::new(Criteria {
            space: Some(Space::Inbox),
            ..Default::default()
        }));

        let c = criteria.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            let Some(chat) = obj.downcast_ref::<ChatSummary>() else {
                return false;
            };
            let data = chat.data();
            c.borrow().matches(&data)
        });

        let sorter = gtk::CustomSorter::new(|a, b| {
            let (Some(a), Some(b)) = (
                a.downcast_ref::<ChatSummary>(),
                b.downcast_ref::<ChatSummary>(),
            ) else {
                return gtk::Ordering::Equal;
            };
            let (ad, bd) = (a.data(), b.data());
            let apin = ad.pinned || ad.favorite;
            let bpin = bd.pinned || bd.favorite;
            ordering(bpin.cmp(&apin).then_with(|| bd.ts.cmp(&ad.ts)))
        });

        let filter_model = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let sort_model = gtk::SortListModel::new(Some(filter_model), Some(sorter.clone()));

        let chat_index = chats
            .iter()
            .enumerate()
            .map(|(i, c)| (c.data().id.clone(), i))
            .collect();
        let accounts = backend
            .accounts()
            .iter()
            .map(|a| a.data().clone())
            .collect();
        let account_name = backend.account_name().to_owned();

        Rc::new(AppState {
            backend,
            store,
            filter,
            sort_model,
            criteria,
            space: Cell::new(Space::Inbox),
            network: Cell::new(None),
            kind: Cell::new(FilterKind::All),
            current_chat: RefCell::new(None),
            spacebar: RefCell::new(None),
            inbox: RefCell::new(None),
            chat: RefCell::new(None),
            window: RefCell::new(None),
            toast: RefCell::new(None),
            chat_index: RefCell::new(chat_index),
            sorter,
            accounts: RefCell::new(accounts),
            account_name: RefCell::new(account_name),
            textures: Rc::new(RefCell::new(BoundedCache::new(160))),
            media_textures: Rc::new(RefCell::new(BoundedCache::new(32))),
            texture_requests: RefCell::new(HashSet::new()),
            root_stack: RefCell::new(None),
            shell_installed: Cell::new(false),
            shell_first_batch: Cell::new(false),
            events: RefCell::new(None),
            onboarding: RefCell::new(None),
            accounts_window: RefCell::new(None),
            wizard: RefCell::new(None),
            info_split: RefCell::new(None),
            media_files: RefCell::new(HashMap::new()),
            media_file_requests: RefCell::new(HashSet::new()),
            voice: Rc::new(crate::ui::voice::VoicePlayer::new()),
            alerts_dismissed: RefCell::new(HashSet::new()),
            viewer: RefCell::new(None),
            compact: RefCell::new(None),
            compact_mode: Cell::new(false),
            drafts: RefCell::new(HashMap::new()),
            draft_prev_preview: RefCell::new(HashMap::new()),
            draft_flush_pending: Rc::new(Cell::new(false)),
            draft_pending: Rc::new(RefCell::new(None)),
        })
    }

    // -- live accounts ------------------------------------------------------

    pub fn accounts(&self) -> Vec<AccountData> {
        self.accounts.borrow().clone()
    }

    pub fn set_accounts(&self, accounts: Vec<AccountData>, name: String) {
        *self.accounts.borrow_mut() = accounts;
        if !name.is_empty() {
            *self.account_name.borrow_mut() = name;
        }
        self.alerts_dismissed.borrow_mut().clear();
        if let Some(spacebar) = &*self.spacebar.borrow() {
            spacebar.rebuild_networks();
        }
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.refresh_alerts();
        }
        if let Some(window) = &*self.accounts_window.borrow() {
            crate::ui::accounts::refresh(window);
        }
    }

    /// Accounts grouped by network, in rail order with `Other` last.
    pub fn accounts_by_network(&self) -> Vec<(Network, Vec<AccountData>)> {
        let accounts = self.accounts.borrow();
        let mut out: Vec<(Network, Vec<AccountData>)> = Vec::new();
        for network in Network::ALL {
            let group: Vec<AccountData> = accounts
                .iter()
                .filter(|a| a.network == network)
                .cloned()
                .collect();
            if !group.is_empty() {
                out.push((network, group));
            }
        }
        let other: Vec<AccountData> = accounts
            .iter()
            .filter(|a| a.network == Network::Other)
            .cloned()
            .collect();
        if !other.is_empty() {
            out.push((Network::Other, other));
        }
        out
    }

    /// Worst state for a network: an error beats a pending state, which beats
    /// connected. Used for the rail ✕ and the per-network tooltip.
    pub fn network_state(&self, network: Network) -> Option<AccountState> {
        let accounts = self.accounts.borrow();
        let mut rank = 0;
        let mut worst: Option<AccountState> = None;
        for a in accounts.iter().filter(|a| a.network == network) {
            let r = if a.state.needs_attention() {
                3
            } else if a.state.is_pending() {
                2
            } else {
                1
            };
            if r > rank {
                rank = r;
                worst = Some(a.state);
            }
        }
        worst
    }

    /// Account needing the loudest banner (error first, then pending).
    pub fn attention_account(&self) -> Option<AccountData> {
        let dismissed = self.alerts_dismissed.borrow();
        let accounts = self.accounts.borrow();
        accounts
            .iter()
            .filter(|a| a.state.needs_attention())
            .find(|a| !dismissed.contains(&format!("{}:{}", a.bridge_id, a.login_id)))
            .cloned()
            .or_else(|| {
                accounts
                    .iter()
                    .filter(|a| a.state == AccountState::TransientDisconnect)
                    .find(|a| !dismissed.contains(&format!("{}:{}", a.bridge_id, a.login_id)))
                    .cloned()
            })
    }

    pub fn dismiss_alert(&self, account: &AccountData) {
        self.alerts_dismissed
            .borrow_mut()
            .insert(format!("{}:{}", account.bridge_id, account.login_id));
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.refresh_alerts();
        }
    }

    /// Wizard completion for the mock backend: add/refresh a connected login.
    pub fn add_connected_account(&self, network: Network, display: &str) {
        let mut accounts = self.accounts.borrow_mut();
        if let Some(existing) = accounts
            .iter_mut()
            .find(|a| a.network == network && a.state.needs_attention())
        {
            existing.state = AccountState::Connected;
            existing.raw_state = "CONNECTED".into();
            existing.message = None;
            existing.user_action = None;
            existing.display = display.to_owned();
        } else {
            let mut account = AccountData::new(network, display, AccountState::Connected);
            account.raw_state = "CONNECTED".into();
            account.bridge_id = network.id().to_owned();
            account.login_id = format!("{}-new", network.id());
            accounts.push(account);
        }
        drop(accounts);
        if let Some(spacebar) = &*self.spacebar.borrow() {
            spacebar.rebuild_networks();
        }
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.refresh_alerts();
        }
        if let Some(window) = &*self.accounts_window.borrow() {
            crate::ui::accounts::refresh(window);
        }
        self.flash_toast(format!("{} connected", network.label()));
    }

    /// A local playable file for `media_id`, requesting a download if needed.
    pub fn media_file(&self, media_id: &str) -> Option<std::path::PathBuf> {
        if let Some(path) = self.media_files.borrow().get(&format!("file:{media_id}")) {
            return Some(path.clone());
        }
        if let Some(path) = self.backend.media_file(media_id) {
            self.media_files
                .borrow_mut()
                .insert(format!("file:{media_id}"), path.clone());
            return Some(path);
        }
        let key = format!("file:{media_id}");
        if self.media_file_requests.borrow_mut().insert(key.clone()) {
            if !self.backend.request_media_file(media_id) {
                self.media_file_requests.borrow_mut().remove(&key);
            }
        }
        None
    }

    pub fn note_media_file(&self, key: String, path: String) {
        self.media_file_requests.borrow_mut().remove(&key);
        self.media_files
            .borrow_mut()
            .insert(key, std::path::PathBuf::from(path));
        if let Some(chat) = &*self.chat.borrow() {
            chat.queue_draw();
        }
    }

    /// Request an avatar at 2× the display size, at most once per key.
    pub fn ensure_avatar(&self, mxc: &str, px: u32) {
        if mxc.is_empty() {
            return;
        }
        let key = format!("avatar:{mxc}@{}", px * 2);
        if self.textures.borrow().contains(&key) || self.textures.borrow().failed(&key) {
            return;
        }
        if self.texture_requests.borrow_mut().insert(key) {
            self.backend.request_avatar(mxc, px);
        }
    }

    /// Request a timeline thumbnail at 2× the display size.
    pub fn ensure_media(&self, media_id: &str, px: u32) {
        let key = format!("media:{media_id}@{}", px * 2);
        if self.media_textures.borrow().contains(&key) || self.media_textures.borrow().failed(&key)
        {
            return;
        }
        if self.texture_requests.borrow_mut().insert(key) {
            self.backend.request_media(media_id, px);
        }
    }

    // -- incremental room-list model ---------------------------------------

    /// Apply `RoomListService` diffs to the `GtkListView` model without ever
    /// rebuilding the full list. `Reset` only happens on the first page (and if
    /// the SDK itself resets the vector), never per row.
    pub fn apply_chat_diffs(&self, diffs: Vec<ChatDiff>) {
        for diff in diffs {
            match diff {
                ChatDiff::Reset(values) => {
                    let objects: Vec<ChatSummary> =
                        values.iter().cloned().map(ChatSummary::new).collect();
                    self.store.splice(0, self.store.n_items(), &objects);
                    let index = values
                        .iter()
                        .enumerate()
                        .map(|(i, c)| (c.id.clone(), i))
                        .collect();
                    *self.chat_index.borrow_mut() = index;
                }
                ChatDiff::Append(values) => {
                    let objects: Vec<ChatSummary> =
                        values.iter().cloned().map(ChatSummary::new).collect();
                    let at = self.store.n_items();
                    self.store.splice(at, 0, &objects);
                    let mut index = self.chat_index.borrow_mut();
                    for (offset, chat) in values.iter().enumerate() {
                        index.insert(chat.id.clone(), at as usize + offset);
                    }
                }
                ChatDiff::PushFront(value) => {
                    self.insert_chat(0, value);
                }
                ChatDiff::PushBack(value) => {
                    let at = self.store.n_items() as usize;
                    self.insert_chat(at, value);
                }
                ChatDiff::Insert { index, value } => {
                    if index <= self.store.n_items() as usize {
                        self.insert_chat(index, value);
                    }
                }
                ChatDiff::Set { index, value } => {
                    if index >= self.store.n_items() as usize {
                        continue;
                    }
                    let old = self
                        .store
                        .item(index as u32)
                        .and_then(|o| o.downcast::<ChatSummary>().ok())
                        .map(|c| c.data().id.clone());
                    self.store
                        .splice(index as u32, 1, &[ChatSummary::new(value.clone())]);
                    let mut map = self.chat_index.borrow_mut();
                    if let Some(old) = old {
                        map.remove(&old);
                    }
                    map.insert(value.id.clone(), index);
                }
                ChatDiff::PopFront => self.remove_chat(0),
                ChatDiff::PopBack => {
                    let n = self.store.n_items();
                    if n > 0 {
                        self.remove_chat((n - 1) as usize);
                    }
                }
                ChatDiff::Remove { index } => {
                    if index < self.store.n_items() as usize {
                        self.remove_chat(index);
                    }
                }
                ChatDiff::Truncate { length } => {
                    let n = self.store.n_items();
                    if (length as u32) < n {
                        self.store
                            .splice(length as u32, n - length as u32, &[] as &[ChatSummary]);
                        let mut map = self.chat_index.borrow_mut();
                        map.retain(|_, i| *i < length);
                    }
                }
                ChatDiff::Clear => {
                    self.store.remove_all();
                    self.chat_index.borrow_mut().clear();
                }
            }
        }
    }

    fn insert_chat(&self, index: usize, value: ChatData) {
        self.store
            .splice(index as u32, 0, &[ChatSummary::new(value.clone())]);
        let mut map = self.chat_index.borrow_mut();
        for idx in map.values_mut() {
            if *idx >= index {
                *idx += 1;
            }
        }
        map.insert(value.id.clone(), index);
    }

    fn remove_chat(&self, index: usize) {
        if index >= self.store.n_items() as usize {
            return;
        }
        let removed = self
            .store
            .item(index as u32)
            .and_then(|o| o.downcast::<ChatSummary>().ok())
            .map(|c| c.data().id.clone());
        self.store.splice(index as u32, 1, &[] as &[ChatSummary]);
        let mut map = self.chat_index.borrow_mut();
        if let Some(id) = removed {
            map.remove(&id);
        }
        for idx in map.values_mut() {
            if *idx > index {
                *idx -= 1;
            }
        }
    }

    /// Update rooms that are already in the model (classification, inbox flags,
    /// previews). One re-filter and at most one re-sort are done per batch.
    pub fn apply_chat_updates(&self, updates: Vec<ChatData>) {
        let mut sort_changed = false;
        {
            // Copy the index out: `changed` handlers (row rebinds, the live
            // adapter's own lookups) may re-enter `chat_index`, so never hold a
            // guard while `modify` emits.
            let index = self.chat_index.borrow().clone();
            for data in updates {
                let Some(&i) = index.get(&data.id) else {
                    continue;
                };
                let Some(chat) = self
                    .store
                    .item(i as u32)
                    .and_then(|o| o.downcast::<ChatSummary>().ok())
                else {
                    continue;
                };
                let (old_pin, old_ts) = {
                    let old = chat.data();
                    (old.pinned || old.favorite, old.ts)
                };
                if (data.pinned || data.favorite) != old_pin || data.ts != old_ts {
                    sort_changed = true;
                }
                chat.modify(|c| *c = data);
            }
        }
        // One coalesced re-filter/re-sort per burst (live sync can deliver 200+
        // Updated rows at once). Widgets are cloned so the idle callback never
        // needs an `AppState` borrow.
        let filter = self.filter.clone();
        let sort_model = self.sort_model.clone();
        let sorter = self.sorter.clone();
        let inbox = self.inbox.borrow().clone();
        glib::idle_add_local_once(move || {
            filter.changed(gtk::FilterChange::Different);
            if sort_changed {
                sort_model.set_sorter(None::<&gtk::CustomSorter>);
                sort_model.set_sorter(Some(&sorter));
                if let Some(inbox) = &inbox {
                    inbox.refresh_favorites();
                }
            }
        });
    }

    /// Look up a row by id (used when a diff or a status refers to a room that
    /// may have moved).
    pub fn chat_by_id(&self, id: &str) -> Option<ChatSummary> {
        let i = *self.chat_index.borrow().get(id)? as u32;
        self.store
            .item(i)
            .and_then(|o| o.downcast::<ChatSummary>().ok())
    }

    // -- filter state -------------------------------------------------------

    pub fn set_space(&self, space: Space) {
        self.space.set(space);
        self.criteria.borrow_mut().space = Some(space);
        self.refresh();
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.on_space_changed(space);
        }
        if let Some(sb) = &*self.spacebar.borrow() {
            sb.set_active(space, self.network.get());
        }
    }

    pub fn set_network(&self, network: Option<Network>) {
        // Clicking the active network again returns to the unified view.
        let next = if self.network.get() == network {
            None
        } else {
            network
        };
        self.network.set(next);
        self.criteria.borrow_mut().network = next;
        self.refresh();
        self.refresh_counts();
        if let Some(sb) = &*self.spacebar.borrow() {
            sb.set_active(self.space.get(), next);
        }
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.set_network_filter(next);
        }
    }

    pub fn set_kind(&self, kind: FilterKind) {
        self.kind.set(kind);
        self.criteria.borrow_mut().kind = Some(kind);
        self.refresh();
    }

    pub fn set_search(&self, text: &str) {
        self.criteria.borrow_mut().search = text.to_string();
        self.refresh();
    }

    pub fn refresh(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        self.refresh_counts();
        // A space/network/kind/search change that leaves the model empty emits
        // no items-changed signal, so the empty state is refreshed explicitly.
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.update_empty();
        }
    }

    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for i in 0..self.store.n_items() {
            let Some(chat) = self
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
            else {
                continue;
            };
            c.add(&chat.data());
        }
        c
    }

    pub fn refresh_counts(&self) {
        let counts = self.counts();
        if let Some(sb) = &*self.spacebar.borrow() {
            sb.update_counts(&counts);
        }
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.update_counts(&counts);
        }
        if let Some(compact) = &*self.compact.borrow() {
            compact.on_counts_refreshed(&counts);
        }
    }

    // -- chat actions -------------------------------------------------------

    pub fn open_chat(self: &Rc<Self>, chat: &ChatSummary) {
        {
            let data = chat.data();
            if let Some(current) = &*self.current_chat.borrow() {
                if current.data().id == data.id {
                    return;
                }
            }
        }
        *self.current_chat.borrow_mut() = Some(chat.clone());
        if let Some(chat_pane) = &*self.chat.borrow() {
            chat_pane.open(chat);
        }
        if let Some(compact) = &*self.compact.borrow() {
            compact.on_chat_opened(chat);
        }
        let id = chat.data().id.clone();
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.set_selected(Some(id.clone()));
        }
        // Beeper marks a chat read when you open it, but the read-only build must
        // not send receipts and should not pretend the server state changed.
        if self.backend.is_live() {
            return;
        }
        let weak = Rc::downgrade(self);
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(1600), move || {
            if let Some(state) = weak.upgrade() {
                let still_open = state
                    .current_chat
                    .borrow()
                    .as_ref()
                    .map(|c| c.data().id == id)
                    .unwrap_or(false);
                if still_open {
                    state.mark_read_by_id(&id, true);
                }
            }
        });
    }

    pub fn close_chat(&self) {
        *self.current_chat.borrow_mut() = None;
        if let Some(compact) = &*self.compact.borrow() {
            compact.on_chat_closed();
        }
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.set_selected(None);
        }
    }

    pub fn mark_read_by_id(&self, id: &str, read: bool) {
        for i in 0..self.store.n_items() {
            let Some(chat) = self
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
            else {
                continue;
            };
            let is_it = chat.data().id == id;
            if is_it {
                chat.modify(|c| {
                    if read {
                        c.unread = 0;
                        c.mention = false;
                    } else {
                        c.unread = c.unread.max(1);
                    }
                });
                break;
            }
        }
        self.refresh();
    }

    /// A snapshot of the open chat, taken without holding the `RefCell` guard.
    ///
    /// Widgets call this before drawing/refreshing from the open chat so that a
    /// handler the refresh triggers (a switch, a signal, an idle callback) can
    /// safely take `current_chat.borrow_mut()` again. Holding a `Ref` across a
    /// callback is what aborted the app in the Chat Info archive path.
    pub fn current_chat_snapshot(&self) -> Option<ChatSummary> {
        self.current_chat.borrow().clone()
    }

    // -- drafts -------------------------------------------------------------

    pub fn draft(&self, chat_id: &str) -> String {
        self.drafts
            .borrow()
            .get(chat_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Store a per-chat draft and mirror it into the inbox preview
    /// (`Draft: …`), Beeper-style. An empty draft restores the previous
    /// preview and clears the marker.
    pub fn set_draft(&self, chat_id: &str, text: &str) {
        let Some(chat) = self.chat_by_id(chat_id) else {
            return;
        };
        if text.trim().is_empty() {
            let had = self.drafts.borrow_mut().remove(chat_id).is_some();
            let (was_draft, preview_now) = {
                let d = chat.data();
                (d.draft, d.preview.clone())
            };
            if !had && !was_draft {
                return;
            }
            let previous = self.draft_prev_preview.borrow_mut().remove(chat_id);
            if let Some(previous) = previous {
                if preview_now != previous || was_draft {
                    chat.modify(|c| {
                        c.preview = previous;
                        c.draft = false;
                    });
                }
            } else if was_draft {
                chat.modify(|c| c.draft = false);
            }
            return;
        }

        let first = self
            .drafts
            .borrow_mut()
            .insert(chat_id.to_owned(), text.to_owned())
            .is_none();
        if first {
            // Snapshot the preview *without* holding the guard for later work.
            let preview = chat.data().preview.clone();
            self.draft_prev_preview
                .borrow_mut()
                .insert(chat_id.to_owned(), preview);
        }

        let preview = format!("Draft: {text}");
        let (same_preview, is_draft) = {
            let d = chat.data();
            (d.preview == preview, d.draft)
        };
        if same_preview && is_draft {
            return;
        }
        // Coalesce the inbox update: typing must not emit one model change per
        // keystroke (each `changed` emission re-binds a row and can re-enter
        // model code). The latest (chat, text) wins.
        *self.draft_pending.borrow_mut() = Some((chat, text.to_owned()));
        if self.draft_flush_pending.replace(true) {
            return;
        }
        let pending = self.draft_pending.clone();
        let armed = self.draft_flush_pending.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(140), move || {
            armed.set(false);
            let Some((chat, text)) = pending.borrow_mut().take() else {
                return;
            };
            if text.trim().is_empty() {
                return;
            }
            let preview = format!("Draft: {text}");
            let (same, is_draft) = {
                let d = chat.data();
                (d.preview == preview, d.draft)
            };
            if same && is_draft {
                return;
            }
            chat.modify(|c| {
                c.preview = preview;
                c.draft = true;
            });
        });
    }

    /// Drop a draft after sending/editing. The caller writes the new preview
    /// right after (a send) or keeps the old one (an edit); either way the
    /// `Draft:` marker must not survive.
    pub fn drop_draft(&self, chat_id: &str) {
        self.drafts.borrow_mut().remove(chat_id);
        let previous = self.draft_prev_preview.borrow_mut().remove(chat_id);
        let Some(chat) = self.chat_by_id(chat_id) else {
            return;
        };
        let was_draft = chat.data().draft;
        if !was_draft {
            return;
        }
        match previous {
            Some(previous) => chat.modify(|c| {
                c.preview = previous;
                c.draft = false;
            }),
            None => chat.modify(|c| c.draft = false),
        }
    }

    pub fn archive(&self, chat: &ChatSummary) {
        let id = chat.data().id.clone();
        let name = chat.data().name.clone();
        if chat.data().archived {
            return;
        }
        chat.modify(|c| c.archived = true);
        // The guard from the check above is gone before anything below can emit
        // signals or touch `current_chat` again.
        let is_open = self
            .current_chat_snapshot()
            .is_some_and(|c| c.data().id == id);
        if is_open {
            if let Some(chat_pane) = &*self.chat.borrow() {
                chat_pane.clear();
            }
            *self.current_chat.borrow_mut() = None;
            if let Some(compact) = &*self.compact.borrow() {
                compact.on_chat_closed();
            }
        }
        self.refresh();
        self.flash_toast(format!("Archived {name}"));
    }

    pub fn unarchive(&self, chat: &ChatSummary) {
        let name = chat.data().name.clone();
        if !chat.data().archived {
            return;
        }
        chat.modify(|c| {
            c.archived = false;
            c.unread = 0;
        });
        self.refresh();
        self.flash_toast(format!("Moved {name} to Inbox"));
    }

    /// Sending into an archived (or low-priority) chat is activity: Beeper
    /// moves the chat back to the Inbox. Used by the mock sender.
    pub fn note_activity(&self, chat: &ChatSummary) {
        let was_archived = chat.data().archived;
        let was_low = chat.data().low_priority;
        if !was_archived && !was_low {
            return;
        }
        chat.modify(|c| {
            c.archived = false;
            c.low_priority = false;
            c.unread = 0;
        });
        self.refresh();
        let name = chat.data().name.clone();
        self.flash_toast(format!("Moved {name} to Inbox"));
    }

    /// Archive or unarchive, whichever the chat's current state calls for. Used
    /// by the Inbox row hover action, Chat Info and `Ctrl+E`.
    pub fn toggle_archive(&self, chat: &ChatSummary) {
        // Read the flag into a local: both branches emit `changed`.
        let archived = chat.data().archived;
        if archived {
            self.unarchive(chat);
        } else {
            self.archive(chat);
        }
    }

    /// Re-evaluate and re-sort the inbox after a row changed its timestamp or
    /// unread state outside the live-diff path (e.g. a just-sent message).
    pub fn refresh_order(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        // Setting the same sorter is a no-op; clear it so recency changes move
        // the row (same trick as `apply_chat_updates`).
        self.sort_model.set_sorter(None::<&gtk::CustomSorter>);
        self.sort_model.set_sorter(Some(&self.sorter));
        self.refresh_counts();
    }

    /// Update the inbox tick for a chat we sent to.
    pub fn set_send_status(&self, id: &str, status: SendStatus) {
        if let Some(chat) = self.chat_by_id(id) {
            chat.modify(|c| c.send_status = status);
        }
        self.filter.changed(gtk::FilterChange::Different);
    }

    pub fn toggle_pin(&self, chat: &ChatSummary) {
        let pinned = !chat.data().pinned;
        chat.modify(|c| c.pinned = pinned);
        // Pins sort first, so the row must move immediately (a filter change
        // alone leaves the sort model stale).
        self.refresh_order();
        self.flash_toast(if pinned { "Pinned" } else { "Unpinned" });
    }

    /// `Ctrl+E`: toggle archive on the current chat (unarchiving it when it is
    /// already in the Archive space) and close it.
    pub fn archive_current(&self) {
        let Some(current) = self.current_chat_snapshot() else {
            return;
        };
        self.toggle_archive(&current);
    }

    pub fn toggle_mute(&self, chat: &ChatSummary) {
        let muted = !chat.data().muted;
        chat.modify(|c| c.muted = muted);
        self.refresh();
        self.flash_toast(if muted { "Muted" } else { "Unmuted" });
    }

    pub fn flash_toast(&self, text: impl Into<String>) {
        let text = text.into();
        if let Some(label) = &*self.toast.borrow() {
            label.set_label(&text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(chats: usize) -> Rc<AppState> {
        AppState::new(crate::backend::mock_backend(chats))
    }

    /// Badge arithmetic: a network badge is a breakdown of the active space
    /// badge, so the per-network counts can never add up to more than the space
    /// count (`320` next to `289` was the reported bug).
    #[test]
    fn counts_partition_spaces_and_networks_without_double_counting() {
        let mut counts = Counts::default();
        let mut wa = ChatData::new("a", "A", Network::WhatsApp);
        wa.unread = 3;
        counts.add(&wa);
        let mut wa_archived = ChatData::new("b", "B", Network::WhatsApp);
        wa_archived.unread = 1;
        wa_archived.archived = true;
        counts.add(&wa_archived);
        let mut signal_low = ChatData::new("c", "C", Network::Signal);
        signal_low.unread = 1;
        signal_low.low_priority = true;
        counts.add(&signal_low);
        // Unread chat on a network without a rail icon: counted in Inbox, not in
        // any network badge.
        let mut other = ChatData::new("d", "D", Network::Other);
        other.unread = 1;
        counts.add(&other);
        // Hidden chats never count anywhere.
        let mut hidden = ChatData::new("e", "E", Network::IMessage);
        hidden.unread = 5;
        hidden.hidden = true;
        counts.add(&hidden);
        // Read chats do not count either.
        counts.add(&ChatData::new("f", "F", Network::Discord));

        assert_eq!((counts.inbox, counts.archive, counts.low), (2, 1, 1));
        assert_eq!(counts.network_inbox.iter().sum::<u32>(), 1);
        assert_eq!(counts.network_archive.iter().sum::<u32>(), 1);
        assert_eq!(counts.network_low.iter().sum::<u32>(), 1);
        let totals = [
            (Space::Inbox, counts.inbox),
            (Space::Archive, counts.archive),
            (Space::LowPriority, counts.low),
        ];
        for (space, total) in totals {
            let nets: u32 = counts.network_for(space).iter().sum();
            assert!(
                nets <= total,
                "{space:?} network badges ({nets}) exceed the space badge ({total})"
            );
        }
    }

    fn chat_where(state: &AppState, pred: impl Fn(&ChatData) -> bool) -> ChatSummary {
        for i in 0..state.store.n_items() {
            if let Some(chat) = state
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
                && pred(&chat.data())
            {
                return chat;
            }
        }
        panic!("mock dataset has a matching chat")
    }

    /// Live-sync regression: a newer real message must move the row to the
    /// top of the unpinned block (and a bare ts update must trigger the
    /// deferred re-sort in `apply_chat_updates`).
    #[gtk::test]
    #[ignore = "needs a GTK display; run with --ignored under scripts/qa"]
    fn a_newer_message_moves_the_row_to_the_top() {
        let st = state(60);
        let chat = chat_where(&st, |c| !c.pinned && !c.favorite && !c.archived);
        let id = chat.data().id.clone();
        chat.modify(|c| c.ts = 1);
        st.refresh_order();

        let mut data = chat.data().clone();
        data.ts = crate::util::now_secs() + 10;
        st.apply_chat_updates(vec![data]);
        let ctx = glib::MainContext::default();
        while ctx.pending() {
            ctx.iteration(false);
        }

        let first_unpinned = (0..st.sort_model.n_items()).find_map(|i| {
            st.sort_model
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
                .filter(|c| !c.data().pinned && !c.data().favorite)
                .map(|c| c.data().id.clone())
        });
        assert_eq!(first_unpinned.as_deref(), Some(id.as_str()));
    }

    /// P1 regression: pinning must move the row to the pinned block and show
    /// the pin glyph without waiting for an unrelated rebind.
    #[gtk::test]
    #[ignore = "needs a GTK display; run with --ignored under scripts/qa"]
    fn pinning_moves_the_row_and_updates_the_glyph() {
        let st = state(60);
        let chat = chat_where(&st, |c| !c.pinned && !c.favorite && !c.archived);
        let id = chat.data().id.clone();
        assert!(!chat.data().pinned);

        st.toggle_pin(&chat);
        assert!(chat.data().pinned, "pin flag");
        // The sort model is what the list shows; the pinned chat must be in the
        // pinned block (before every non-pinned row).
        let first_unpinned = (0..st.sort_model.n_items()).find(|i| {
            st.sort_model
                .item(*i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
                .is_some_and(|c| !c.data().pinned && !c.data().favorite)
        });
        let position = (0..st.sort_model.n_items()).find(|i| {
            st.sort_model
                .item(*i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
                .is_some_and(|c| c.data().id == id)
        });
        assert!(position.is_some(), "chat stayed in the model");
        if let (Some(pos), Some(first_plain)) = (position, first_unpinned) {
            assert!(
                pos < first_plain,
                "pinned row at {pos} must sort before the first unpinned row {first_plain}"
            );
        }

        st.toggle_pin(&chat);
        assert!(!chat.data().pinned, "unpin");
    }

    /// P0-1 regression: archiving from a UI control must not re-enter
    /// `current_chat` while a guard is held, and archive must be reversible.
    #[gtk::test]
    #[ignore = "needs a GTK display; run with --ignored under scripts/qa"]
    fn archive_toggle_round_trips_and_closes_the_open_chat() {
        let st = state(60);
        let chat = chat_where(&st, |c| !c.archived);

        st.open_chat(&chat);
        assert!(st.current_chat_snapshot().is_some());

        // Archive from Chat Info / the row hover action.
        st.toggle_archive(&chat);
        assert!(chat.data().archived, "archive must stick");
        assert!(
            st.current_chat_snapshot().is_none(),
            "archiving the open chat closes it"
        );

        // The old implementation was one-way; the same toggle must unarchive.
        st.toggle_archive(&chat);
        assert!(
            !chat.data().archived,
            "second toggle moves it back to Inbox"
        );
        assert_eq!(chat.data().unread, 0, "returning to Inbox marks it read");
    }

    /// P0-2 regression: Ctrl+K can open an archived chat while Chat Info is
    /// open. Opening (and refreshing controls from a snapshot) must not call
    /// `archive()` on it nor close the pane.
    #[gtk::test]
    #[ignore = "needs a GTK display; run with --ignored under scripts/qa"]
    fn opening_an_archived_chat_keeps_it_open_and_archived() {
        let st = state(60);
        let archived = chat_where(&st, |c| c.archived);

        st.open_chat(&archived);
        let open = st.current_chat_snapshot().expect("chat stays open");
        assert_eq!(open.data().id, archived.data().id);
        assert!(archived.data().archived, "opening does not unarchive");

        // What Chat Info does on refresh: read the flags from a snapshot.
        let snapshot = st.current_chat_snapshot().unwrap();
        let was_archived = snapshot.data().archived;
        assert!(was_archived);
        assert!(
            st.current_chat_snapshot().is_some(),
            "syncing the panel must not close the chat"
        );
    }

    /// Live-sync regression: typing a draft and a burst of room updates must
    /// never hold a `ChatData` guard across `ChatSummary::modify` (the
    /// `RefCell already borrowed` abort the user hit on a live chat). This is
    /// the exact call shape of the composer's `on_draft` plus the live
    /// adapter's `apply_chat_updates` (237 `Updated` rows in one sync).
    #[gtk::test]
    #[ignore = "needs a GTK display; run with --ignored under scripts/qa"]
    fn drafts_and_batched_room_updates_do_not_reenter_chatdata() {
        let st = state(40);
        let chat = chat_where(&st, |c| !c.archived);
        let id = chat.data().id.clone();
        st.open_chat(&chat);

        // Every keystroke of a composer draft.
        for text in ["h", "he", "hel", "hell", "hello"] {
            st.set_draft(&id, text);
        }
        // Let the debounced preview flush run.
        let ctx = glib::MainContext::default();
        for _ in 0..20 {
            while ctx.pending() {
                ctx.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(chat.data().draft, "draft marker set");
        assert_eq!(chat.data().preview, "Draft: hello");

        // A live batch: many updates, mixed pins/timestamps and a re-sort while
        // the filter/sort models are attached.
        let mut updates = Vec::new();
        for i in 0..st.store.n_items() {
            let Some(c) = st
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
            else {
                continue;
            };
            let mut d = c.data().clone();
            d.ts += 1;
            d.unread = (d.unread + 1) % 3;
            updates.push(d);
        }
        st.apply_chat_updates(updates);
        while ctx.pending() {
            ctx.iteration(false);
        }
        // A draft still belongs to the chat after the batch.
        st.set_draft(&id, "");
        assert!(
            !chat.data().draft,
            "clearing the draft restores the preview"
        );
    }

    /// Archiving twice is a no-op rather than a second toast/close, and a
    /// snapshot clone never holds the `current_chat` borrow across a mutation
    /// (the exact shape that aborted the app).
    #[gtk::test]
    #[ignore = "needs a GTK display; run with --ignored under scripts/qa"]
    fn archive_is_idempotent_with_a_live_snapshot() {
        let st = state(40);
        let chat = chat_where(&st, |c| !c.archived);
        st.open_chat(&chat);
        let snapshot = st.current_chat_snapshot().expect("chat is open");

        st.archive(&chat);
        assert!(chat.data().archived);
        assert!(st.current_chat_snapshot().is_none());
        assert_eq!(snapshot.data().id, chat.data().id);

        // Archiving again must not panic or resurrect the chat.
        st.archive(&chat);
        assert!(chat.data().archived);
        assert!(st.current_chat_snapshot().is_none());

        // Unarchiving a chat that never left the Inbox is a no-op.
        let inbox_chat = chat_where(&st, |c| !c.archived);
        st.unarchive(&inbox_chat);
        assert!(!inbox_chat.data().archived);
    }
}
