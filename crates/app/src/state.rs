//! Shared application state: filters, spaces, current selection, and the actions
//! the widgets trigger. Keeps widgets dumb and the backend boundary clean.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gio;
use gtk::prelude::*;

use crate::backend::Backend;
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
    pub network: [u32; 6],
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
        let sort_model = gtk::SortListModel::new(Some(filter_model), Some(sorter));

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
        })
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
            let d = chat.data();
            if d.unread == 0 {
                continue;
            }
            if !d.archived && !d.low_priority {
                c.inbox += 1;
                if let Some(idx) = Network::ALL.iter().position(|n| *n == d.network) {
                    c.network[idx] += 1;
                }
            } else if d.archived {
                c.archive += 1;
            } else {
                c.low += 1;
            }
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
        let id = chat.data().id.clone();
        if let Some(inbox) = &*self.inbox.borrow() {
            inbox.set_selected(Some(id.clone()));
        }
        // Beeper marks a chat read when you open it; we delay it a beat so the
        // "New messages" divider is visible first.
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
            if chat.data().id == id {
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

    pub fn archive(&self, chat: &ChatSummary) {
        let id = chat.data().id.clone();
        let name = chat.data().name.clone();
        chat.modify(|c| c.archived = true);
        let is_open = self
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| c.data().id == id)
            .unwrap_or(false);
        if is_open {
            if let Some(chat_pane) = &*self.chat.borrow() {
                chat_pane.clear();
            }
            *self.current_chat.borrow_mut() = None;
        }
        self.refresh();
        self.flash_toast(format!("Archived {name}"));
    }

    pub fn unarchive(&self, chat: &ChatSummary) {
        chat.modify(|c| {
            c.archived = false;
            c.unread = 0;
        });
        self.refresh();
    }

    pub fn toggle_pin(&self, chat: &ChatSummary) {
        let pinned = !chat.data().pinned;
        chat.modify(|c| c.pinned = pinned);
        self.refresh();
        self.flash_toast(if pinned { "Pinned" } else { "Unpinned" });
    }

    /// Ctrl+E: archive the current chat and open the next one in the list.
    pub fn archive_current(&self) {
        let Some(current) = self.current_chat.borrow().clone() else {
            return;
        };
        self.archive(&current);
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
