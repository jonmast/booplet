//! The new-chat dialog's state (booplet-k6o): pick a network/account, search
//! the bridge's contacts, resolve a typed phone number or username, then open
//! the existing DM or (write builds only) create one.
//!
//! Like every other surface here it is plain state mutated by `AppMsg`: no
//! widget owns anything, and the view is a function of this struct. The pure
//! parts — which contacts match, which row Enter would pick, whether the row
//! needs a bridge lookup — are unit-tested without a window.
//!
//! The rules this module encodes come from `docs/research/k6o-new-chat.md`:
//! a contact that already has a DM is opened, never re-created; typed text that
//! matches nothing becomes a resolve row only when the bridge says it can
//! resolve; and a read-only build shows the contacts but refuses the create
//! with a reason.

use booplet_ui_model::model::{Account, Network};
use booplet_ui_model::new_chat::{
    Contact, ContactBook, ContactSource, Lookup, NO_WRITE_REASON, StartOutcome, digits,
};
use rune::TextEdit;

use crate::app::AppState;
use crate::keys::{ComposerKey, NewChatInputKey, NewChatNetworkKey, NewChatRowKey};
use rune::Tx;

/// How many rows the dialog draws. The bridge can return hundreds of contacts;
/// the field filters them, so a scrolling list is not needed for v1.
pub const MAX_ROWS: usize = 12;

#[derive(Debug, Clone)]
pub enum NewChatMsg {
    Open,
    Close,
    /// Pick a network chip: reload its account's contacts.
    PickNetwork(Network),
    /// The query changed: reset the highlight and drop a stale resolve.
    Changed,
    /// ↑/↓ over the visible rows.
    Move(i32),
    /// Enter: open the highlighted contact, or resolve the highlighted query.
    Accept,
    /// A backend answered (the live path); the mock answers synchronously.
    /// Boxed because the payload (a contact book) dwarfs the key messages.
    Event(Box<booplet_ui_model::new_chat::NewChatEvent>),
}

/// One row the dialog can draw and Enter can act on.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Contact(Contact),
    /// "Find <query> on <network>": the bridge resolve of typed text.
    Lookup(String),
}

impl Row {
    pub fn name(&self) -> &str {
        match self {
            Row::Contact(contact) => &contact.name,
            Row::Lookup(query) => query,
        }
    }

    pub fn contact(&self) -> Option<&Contact> {
        match self {
            Row::Contact(contact) => Some(contact),
            Row::Lookup(_) => None,
        }
    }
}

/// The dialog's state. `Default` is closed and empty.
pub struct NewChat {
    pub open: bool,
    /// The chosen network chip, when one is available.
    pub network: Option<Network>,
    pub account_id: Option<String>,
    pub query: TextEdit,
    /// The account's contact book, once known.
    pub book: Option<ContactBook>,
    /// A typed identifier the bridge resolved (or is resolving).
    pub resolved: Option<Contact>,
    /// Contacts are on their way from a live backend.
    pub loading: bool,
    /// A resolve request is in flight.
    pub looking: bool,
    /// The last reason something could not be done; shown under the list.
    pub error: Option<String>,
    /// A create request is in flight.
    pub starting: bool,
    pub active: usize,
}

impl Default for NewChat {
    fn default() -> Self {
        Self {
            open: false,
            network: None,
            account_id: None,
            query: TextEdit::new(""),
            book: None,
            resolved: None,
            loading: false,
            looking: false,
            error: None,
            starting: false,
            active: 0,
        }
    }
}

impl NewChat {
    /// The network chips: one per network with a set-up account, in the app's
    /// network order. A network with only an unconfigured account is not a
    /// place to start a chat.
    pub fn networks(accounts: &[Account]) -> Vec<Network> {
        let mut out: Vec<Network> = Vec::new();
        for account in accounts {
            let usable = !matches!(
                account.state,
                booplet_ui_model::model::AccountState::Unconfigured
                    | booplet_ui_model::model::AccountState::LoggedOut
            );
            if usable && !out.contains(&account.network) {
                out.push(account.network);
            }
        }
        out.sort_by_key(|n| Network::ALL.iter().position(|m| m == n).unwrap_or(9));
        out
    }

    /// The first account on `network` that can be used for a new chat.
    pub fn account_for(accounts: &[Account], network: Network) -> Option<&Account> {
        accounts.iter().find(|a| {
            a.network == network
                && !matches!(
                    a.state,
                    booplet_ui_model::model::AccountState::Unconfigured
                        | booplet_ui_model::model::AccountState::LoggedOut
                )
        })
    }

    /// Reset for a fresh open: choose the first network with an account.
    pub fn begin(&mut self, accounts: &[Account]) {
        self.open = true;
        self.query = TextEdit::new("");
        self.query.focused = true;
        self.book = None;
        self.resolved = None;
        self.loading = false;
        self.looking = false;
        self.starting = false;
        self.error = None;
        self.active = 0;
        self.network = Self::networks(accounts).first().copied();
        self.account_id = self
            .network
            .and_then(|network| Self::account_for(accounts, network))
            .map(Account::account_id);
        if self.account_id.is_none() {
            self.error = Some("No connected account to start a chat on".to_owned());
        }
    }

    /// Switch chips: a different network means a different contact book.
    pub fn pick(&mut self, accounts: &[Account], network: Network) {
        if self.network == Some(network) {
            return;
        }
        self.network = Some(network);
        self.account_id = Self::account_for(accounts, network).map(Account::account_id);
        self.book = None;
        self.resolved = None;
        self.loading = false;
        self.looking = false;
        self.error = None;
        self.active = 0;
    }

    pub fn close(&mut self) {
        *self = NewChat::default();
    }

    /// The rows the list draws: the book's matches, then a resolve row for
    /// typed text the bridge can look up.
    pub fn rows(&self) -> Vec<Row> {
        let query = self.query.text.trim();
        let mut rows: Vec<Row> = Vec::new();
        // A resolved contact is the best match for what was typed; keep it at
        // the top so Enter opens the person the user just looked up.
        if let Some(contact) = &self.resolved {
            rows.push(Row::Contact(contact.clone()));
        }
        if let Some(book) = &self.book {
            for contact in booplet_ui_model::new_chat::filter(&book.contacts, query) {
                if rows
                    .iter()
                    .any(|r| r.contact().is_some_and(|c| c.id == contact.id))
                {
                    continue;
                }
                rows.push(Row::Contact(contact.clone()));
            }
        }
        let lookup_row = self.lookup_row(query);
        if let Some(query) = lookup_row {
            rows.push(Row::Lookup(query));
        }
        rows.truncate(MAX_ROWS);
        rows
    }

    /// The resolve row, if the bridge can look typed text up and it does not
    /// already name a contact.
    ///
    /// bridgev2's `resolve_identifier` takes a phone number, an email or a
    /// network username, and a bridge decides which of those it accepts. A
    /// bridge that has a contact list also gets the row for a plain word: on
    /// Signal a username is a plain word, and the bridge's 404 is a better
    /// answer than the dialog pretending the person cannot be looked up.
    fn lookup_row(&self, query: &str) -> Option<String> {
        if query.is_empty() {
            return None;
        }
        let book = self.book.as_ref()?;
        if !book.caps.resolve {
            return None;
        }
        // A contact whose name or identifier *is* the query needs no lookup;
        // neither does one this dialog just resolved from that exact text.
        let wanted = query.to_lowercase();
        let wanted_digits = digits(query);
        let exact = self.resolved.iter().chain(book.contacts.iter()).any(|c| {
            c.name.to_lowercase() == wanted
                || c.identifiers.iter().any(|i| {
                    i.to_lowercase() == wanted
                        || (!wanted_digits.is_empty() && digits(i) == wanted_digits)
                })
        });
        if exact {
            return None;
        }
        Some(query.to_owned())
    }

    /// The row Enter would pick.
    pub fn selected(&self) -> Option<Row> {
        self.rows().get(self.active).cloned()
    }

    /// Clamp after the list changed.
    pub fn clamp(&mut self) {
        let n = self.rows().len();
        self.active = self.active.min(n.saturating_sub(1));
    }

    /// The account's note (why the list is empty), when there is one.
    pub fn note(&self) -> Option<String> {
        if let Some(error) = self.error.clone().filter(|e| !e.is_empty()) {
            return Some(error);
        }
        self.book.as_ref().and_then(ContactBook::reason)
    }

    /// Whether this build can create a DM; the caller pairs this with the
    /// backend's own gate.
    pub fn create_reason(&self, can_write: bool) -> Option<&'static str> {
        if can_write {
            None
        } else {
            Some(NO_WRITE_REASON)
        }
    }
}

impl AppState {
    // -- new chat dialog -----------------------------------------------------

    pub fn open_new_chat(&mut self, tx: &mut Tx) {
        self.new_chat.begin(&self.accounts);
        self.composer.focused = false;
        self.load_contacts(tx);
        tx.focus(NewChatInputKey::raw().as_str(), false);
    }

    pub fn close_new_chat(&mut self, tx: &mut Tx) {
        self.new_chat.close();
        self.composer.focused = true;
        tx.focus(ComposerKey::raw().as_str(), false);
    }

    /// Ask the backend for the chosen account's contacts, and apply a
    /// synchronous answer (the mock) now. A book this account answered with
    /// earlier is painted first (its avatar textures are still in the shared
    /// media cache), so reopening the dialog is instant while a live request
    /// refreshes it (booplet-ta9).
    fn load_contacts(&mut self, tx: &mut Tx) {
        let Some(account_id) = self.new_chat.account_id.clone() else {
            return;
        };
        if self.new_chat.book.is_none() {
            self.new_chat.book = self.new_chat_books.get(&account_id).cloned();
        }
        let backend = self.backend.clone();
        match backend.contacts(&account_id) {
            ContactSource::Ready(book) => self.new_chat_contacts(book),
            ContactSource::Loading => self.new_chat.loading = true,
            ContactSource::Unavailable(reason) => {
                self.new_chat.loading = false;
                self.new_chat.error = Some(reason);
            }
        }
        self.new_chat.clamp();
        self.plan_new_chat_avatars();
        let _ = tx;
    }

    fn new_chat_contacts(&mut self, book: ContactBook) {
        self.new_chat.loading = false;
        self.new_chat_books
            .insert(book.account_id.clone(), book.clone());
        if self.new_chat.account_id.as_deref() == Some(book.account_id.as_str()) {
            self.new_chat.book = Some(book);
        }
    }

    /// Resolve the typed text (the resolve row, or Enter on it).
    fn new_chat_lookup(&mut self, query: String) {
        let Some(account_id) = self.new_chat.account_id.clone() else {
            return;
        };
        if self.new_chat.looking {
            return;
        }
        let backend = self.backend.clone();
        match backend.resolve_contact(&account_id, &query) {
            Lookup::Pending => {
                self.new_chat.looking = true;
                self.new_chat.error = None;
            }
            Lookup::Found(contact) => {
                self.new_chat.looking = false;
                self.new_chat.resolved = Some(contact);
                self.new_chat.active = 0;
            }
            Lookup::NotFound(reason) => {
                self.new_chat.looking = false;
                self.new_chat.error = Some(reason);
            }
            Lookup::Unavailable(reason) => {
                self.new_chat.looking = false;
                self.new_chat.error = Some(reason);
            }
        }
    }

    /// Open the DM for a contact: the existing room, or a new one through the
    /// bridge when this build may write.
    fn new_chat_accept(&mut self, contact: Contact, tx: &mut Tx) {
        if self.new_chat.starting {
            return;
        }
        if let Some(chat_id) = contact.existing_dm() {
            let chat_id = chat_id.to_owned();
            self.open_new_dm(contact, chat_id, false, tx);
            return;
        }
        if !self.can_start_chat() {
            self.new_chat.error = Some(NO_WRITE_REASON.to_owned());
            return;
        }
        let backend = self.backend.clone();
        match backend.start_chat(&contact) {
            Some(StartOutcome::Opened { chat_id, created }) => {
                self.open_new_dm(contact, chat_id, created, tx);
            }
            Some(StartOutcome::Pending) => {
                self.new_chat.starting = true;
                self.new_chat.error = None;
            }
            None => {
                self.new_chat.error =
                    Some("This build cannot start a new chat on that network".to_owned());
            }
        }
    }

    /// Close the dialog, make sure the room has a row, and open it with the
    /// composer focused.
    fn open_new_dm(&mut self, contact: Contact, chat_id: String, created: bool, tx: &mut Tx) {
        if self.chats.iter().all(|c| c.id != chat_id) {
            let mut chat =
                booplet_ui_model::model::Chat::empty(&chat_id, &contact.name, contact.network);
            chat.is_dm = true;
            chat.members = 2;
            self.chats.push(chat);
            self.fresh_rows.insert(chat_id.clone());
        }
        self.new_chat.close();
        self.composer.focused = true;
        self.select(&chat_id, tx);
        tx.focus(ComposerKey::raw().as_str(), false);
        if created {
            self.toast(format!("Started a chat with {}", contact.name));
        }
    }

    /// Whether this build may create a DM (the mock, and a live-write build).
    pub fn can_start_chat(&self) -> bool {
        if self.backend.is_live() {
            cfg!(feature = "live-write") && self.backend.can_start_chat()
        } else {
            self.backend.can_start_chat()
        }
    }

    pub fn new_chat_msg(&mut self, msg: NewChatMsg, tx: &mut Tx) {
        use NewChatMsg::*;
        match msg {
            Open => self.open_new_chat(tx),
            Close => {
                if self.new_chat.open {
                    self.close_new_chat(tx);
                }
            }
            PickNetwork(network) => {
                self.new_chat.pick(&self.accounts, network);
                self.load_contacts(tx);
            }
            Changed => {
                self.new_chat.active = 0;
                self.new_chat.resolved = None;
                self.new_chat.error = None;
                self.plan_new_chat_avatars();
            }
            Move(step) => {
                let n = self.new_chat.rows().len();
                if n == 0 {
                    self.new_chat.active = 0;
                    return;
                }
                let next = self.new_chat.active as i32 + step;
                self.new_chat.active = next.clamp(0, n as i32 - 1) as usize;
            }
            Accept => match self.new_chat.selected() {
                Some(Row::Contact(contact)) => self.new_chat_accept(contact, tx),
                Some(Row::Lookup(query)) => self.new_chat_lookup(query),
                None => {
                    let query = self.new_chat.query.text.trim().to_owned();
                    if !query.is_empty() {
                        self.new_chat_lookup(query);
                    }
                }
            },
            Event(event) => self.new_chat_event(*event, tx),
        }
    }

    fn new_chat_event(&mut self, event: booplet_ui_model::new_chat::NewChatEvent, tx: &mut Tx) {
        use booplet_ui_model::new_chat::NewChatEvent;
        match event {
            NewChatEvent::Contacts(book) => {
                self.new_chat_contacts(book);
                self.new_chat.clamp();
                self.plan_new_chat_avatars();
            }
            NewChatEvent::Resolved {
                account_id,
                query,
                contact,
                error,
            } => {
                if self.new_chat.account_id.as_deref() != Some(account_id.as_str()) {
                    return;
                }
                if self.new_chat.query.text.trim() != query.trim() {
                    // The reader typed past the lookup; ignore the late answer.
                    return;
                }
                self.new_chat.looking = false;
                match (contact, error) {
                    (Some(contact), _) => {
                        self.new_chat.resolved = Some(contact);
                        self.new_chat.error = None;
                        self.new_chat.active = 0;
                    }
                    (None, reason) => {
                        self.new_chat.error =
                            Some(reason.unwrap_or_else(|| {
                                "No one on this network matches that".to_owned()
                            }));
                    }
                }
                self.new_chat.clamp();
                self.plan_new_chat_avatars();
            }
            NewChatEvent::Started {
                contact,
                chat_id,
                created,
            } => {
                self.new_chat.starting = false;
                self.open_new_dm(contact, chat_id, created, tx);
            }
            NewChatEvent::Failed {
                account_id,
                message,
            } => {
                if self.new_chat.account_id.as_deref() == Some(account_id.as_str()) {
                    self.new_chat.starting = false;
                    self.new_chat.error = Some(message);
                }
            }
        }
    }

    /// A network chip's key is stable per network, so the test can press it.
    pub fn new_chat_network_key(network: Network) -> String {
        NewChatNetworkKey::new(network.id()).to_string()
    }

    /// The key of one row, for a click.
    pub fn new_chat_row_key(row: &Row) -> String {
        match row {
            Row::Contact(contact) => NewChatRowKey::new(&contact.id).to_string(),
            Row::Lookup(_) => NewChatRowKey::new("lookup").to_string(),
        }
    }
}

// The dialog's tests drive the mock's contact books, so they exist only where
// the mock does (the `live` build has no fixtures and no `with_mock`).
#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;
    use crate::app::AppMsg;
    use booplet_ui_model::new_chat::{ContactCaps, ContactSource};

    fn state_with_contacts() -> AppState {
        let mut state = AppState::with_mock(12);
        let mut tx = Tx::default();
        state.open_new_chat(&mut tx);
        state
    }

    #[test]
    fn opening_picks_the_first_usable_network_and_keeps_read_only_builds_honest() {
        let mut state = AppState::with_mock(12);
        let mut tx = Tx::default();
        state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
        assert!(state.new_chat.open);
        assert_eq!(state.new_chat.network, Some(state.accounts[0].network));
        assert!(state.new_chat.rows().iter().any(|r| r.contact().is_some()));
        assert!(
            state.can_start_chat(),
            "the mock can start a DM: that is what makes the dialog testable"
        );
    }

    #[test]
    fn typing_filters_and_a_phone_number_becomes_a_resolve_row() {
        let mut state = state_with_contacts();
        let mut tx = Tx::default();
        state.new_chat.query = TextEdit::new("zzzz");
        state.update(AppMsg::NewChat(NewChatMsg::Changed), &mut tx);
        let rows = state.new_chat.rows();
        assert!(
            rows.iter().all(|r| matches!(r, Row::Lookup(_))),
            "no contact matches zzzz, so only the lookup row remains: {rows:?}"
        );

        // A typed number is looked up, and the mock resolves it.
        state.new_chat.query = TextEdit::new("+1 415 555 0199");
        state.update(AppMsg::NewChat(NewChatMsg::Changed), &mut tx);
        assert!(matches!(state.new_chat.selected(), Some(Row::Lookup(_))));
        state.update(AppMsg::NewChat(NewChatMsg::Accept), &mut tx);
        let resolved = state.new_chat.resolved.clone().expect("resolved");
        assert!(resolved.identifiers.iter().any(|i| i.contains("555")));
        assert!(
            state
                .new_chat
                .rows()
                .first()
                .is_some_and(|r| r.contact().is_some_and(|c| c.name == resolved.name))
        );
    }

    #[test]
    fn enter_moves_through_the_list_and_escape_closes_without_a_write() {
        let mut state = state_with_contacts();
        let mut tx = Tx::default();
        state.update(AppMsg::NewChat(NewChatMsg::Move(3)), &mut tx);
        let active = state.new_chat.active;
        assert!(active > 0);
        state.update(AppMsg::NewChat(NewChatMsg::Move(-1)), &mut tx);
        assert_eq!(state.new_chat.active, active - 1);
        state.update(AppMsg::NewChat(NewChatMsg::Move(-99)), &mut tx);
        assert_eq!(state.new_chat.active, 0, "clamped at the top");

        state.update(AppMsg::NewChat(NewChatMsg::Close), &mut tx);
        assert!(!state.new_chat.open);
        assert!(state.composer.focused, "focus returns to the composer");
    }

    #[test]
    fn a_contact_with_a_dm_opens_it_and_creates_nothing() {
        let mut state = state_with_contacts();
        let mut tx = Tx::default();
        let existing = state
            .new_chat
            .rows()
            .into_iter()
            .filter_map(|r| r.contact().cloned())
            .find(|c| c.existing_dm().is_some())
            .expect("the fixture's DMs are contacts");
        let chat_id = existing.existing_dm().expect("dm").to_owned();
        let before = state.chats.len();
        state.new_chat.active = state
            .new_chat
            .rows()
            .iter()
            .position(|r| r.contact().is_some_and(|c| c.id == existing.id))
            .unwrap_or(0);
        state.update(AppMsg::NewChat(NewChatMsg::Accept), &mut tx);
        assert_eq!(state.selected, chat_id, "the existing DM is opened");
        assert_eq!(state.chats.len(), before, "no row was invented");
        assert!(!state.new_chat.open);
    }

    #[test]
    fn a_new_contact_opens_a_placeholder_row_in_the_mock() {
        let mut state = state_with_contacts();
        let mut tx = Tx::default();
        let rows = state.new_chat.rows();
        let new = rows
            .iter()
            .filter_map(|r| r.contact().cloned())
            .find(|c| c.existing_dm().is_none())
            .expect("the fixture has people without a DM");
        state.new_chat.active = rows
            .iter()
            .position(|r| r.contact().is_some_and(|c| c.id == new.id))
            .unwrap_or(0);
        let before = state.chats.len();
        state.update(AppMsg::NewChat(NewChatMsg::Accept), &mut tx);
        assert!(!state.new_chat.open);
        assert_eq!(state.chats.len(), before + 1, "the new DM has a row");
        assert_eq!(
            state.chats.last().map(|c| c.name.as_str()),
            Some(new.name.as_str())
        );
        assert!(state.chats.last().is_some_and(|c| c.is_dm));
        assert_eq!(
            state.selected,
            state.chats.last().map(|c| c.id.clone()).unwrap_or_default()
        );
    }

    #[test]
    fn a_bridge_without_a_contact_list_still_offers_a_phone_lookup() {
        let mut state = state_with_contacts();
        let mut tx = Tx::default();
        state.new_chat.book = Some(ContactBook {
            account_id: state.new_chat.account_id.clone().unwrap_or_default(),
            network: Network::Sms,
            contacts: Vec::new(),
            caps: ContactCaps {
                contact_list: false,
                resolve: true,
                any_phone: true,
                search: false,
                create_dm: true,
            },
            note: None,
        });
        state.new_chat.query = TextEdit::new("+1 415 555 0199");
        state.update(AppMsg::NewChat(NewChatMsg::Changed), &mut tx);
        assert!(
            matches!(state.new_chat.selected(), Some(Row::Lookup(_))),
            "Google Messages DMs any number"
        );
        assert!(state.new_chat.note().is_none(), "resolve-only is not a gap");
    }

    #[test]
    fn a_backend_with_no_provisioning_shows_the_reason_instead_of_a_dead_list() {
        let mut state = state_with_contacts();
        let mut tx = Tx::default();
        state.update(
            AppMsg::NewChat(NewChatMsg::Event(Box::new(
                booplet_ui_model::new_chat::NewChatEvent::Contacts(ContactBook {
                    account_id: state.new_chat.account_id.clone().unwrap_or_default(),
                    network: Network::WhatsApp,
                    contacts: Vec::new(),
                    caps: ContactCaps::default(),
                    note: Some("No bridge contact API for WhatsApp".into()),
                }),
            ))),
            &mut tx,
        );
        assert_eq!(
            state.new_chat.note().as_deref(),
            Some("No bridge contact API for WhatsApp")
        );
        assert!(state.new_chat.rows().is_empty());
        // Unused in this fake: keep the import honest.
        let _ = ContactSource::Loading;
    }
}
