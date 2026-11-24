#![cfg(not(feature = "live"))]

//! booplet-k6o — the new-chat dialog on the real Rune runtime.
//!
//! The pure state has its own unit tests (`new_chat::tests`); these are the
//! in-process checks the package is accepted on: the `+` button mounts the
//! dialog, typing filters the bridge contacts, the arrows move the highlight,
//! Enter opens an existing DM (and creates no row for it), Escape closes one
//! layer and returns focus to the composer, and a read-only backend shows the
//! contact but refuses the create with a reason.

use booplet_rune::keys::{
    NewChatAvatarKey, NewChatCardKey, NewChatInputKey, NewChatKey, NewChatNetworkKey, NewChatRowKey,
};
use booplet_rune::new_chat::NewChatMsg;
use booplet_rune::view;
use booplet_rune::view::new_chat::ROW_AVATAR_PT;
use booplet_rune::{AppMsg, AppState};
use booplet_ui_model::backend::{Backend, MediaRequest};
use booplet_ui_model::mock::MockBackend;
use booplet_ui_model::model::{Account, AccountState, Avatar, Chat, MediaSpec, Msg, Network};
use booplet_ui_model::new_chat::{Contact, ContactBook, ContactCaps, ContactSource};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit, Tx};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut state = state;
    state.attach_waker(Arc::new(|| {}));
    let mut rt = Runtime::new(state, view, (1200.0, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn key(rt: &mut Runtime<AppState>, k: Key) {
    rt.key(KeyEvent {
        key: k,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    rt.state.new_chat.query = TextEdit::new(text);
    rt.state.new_chat.query.focused = true;
    let mut tx = Tx::default();
    rt.state
        .update(AppMsg::NewChat(NewChatMsg::Changed), &mut tx);
    rt.frame(1.0 / 60.0);
}

fn texts(rt: &Runtime<AppState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.text).collect()
}

fn present(rt: &Runtime<AppState>, key: &str) -> bool {
    rt.presented(key).is_some()
}

#[test]
fn the_plus_button_opens_the_dialog_and_escape_returns_to_the_composer() {
    let mut rt = runtime(AppState::with_mock(12));
    let plus = booplet_rune::keys::InboxNewChatKey::raw()
        .as_str()
        .to_owned();
    let r = rt.presented(&plus).expect("the + button").0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    assert!(rt.state.new_chat.open, "the + opened the dialog");
    assert!(present(&rt, NewChatKey::raw().as_str()));
    assert!(present(&rt, NewChatCardKey::raw().as_str()));
    assert!(present(&rt, NewChatInputKey::raw().as_str()));
    assert!(!rt.state.composer.focused, "the dialog owns the keyboard");
    // Every network with a set-up mock account has a chip.
    for network in Network::ALL {
        let key = NewChatNetworkKey::new(network.id()).to_string();
        assert!(present(&rt, &key), "network chip {key} missing");
    }
    assert!(
        texts(&rt).iter().any(|t| t.contains("contacts")),
        "the footer counts the bridge's contacts"
    );

    key(&mut rt, Key::Escape);
    assert!(!rt.state.new_chat.open, "Escape closes the layer");
    assert!(rt.state.composer.focused, "focus returns to the composer");
    // The overlay fades out over a few frames before it unmounts.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!present(&rt, NewChatKey::raw().as_str()));
}

#[test]
fn typing_filters_the_bridge_contacts_and_arrows_move_the_highlight() {
    let mut rt = runtime(AppState::with_mock(12));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);

    let all = rt.state.new_chat.rows().len();
    assert!(all > 2, "the mock has contacts, got {all}");

    // A name fragment narrows the list to matches.
    let first_name = rt
        .state
        .new_chat
        .rows()
        .first()
        .and_then(|r| r.contact().map(|c| c.name.clone()))
        .expect("a contact");
    type_text(&mut rt, &first_name[..first_name.len().min(4)]);
    let filtered = rt.state.new_chat.rows();
    assert!(!filtered.is_empty());
    assert!(filtered.len() <= all, "filtering never grows the list");
    assert!(filtered.iter().all(|r| {
        match r.contact() {
            Some(c) => c
                .name
                .to_lowercase()
                .contains(&first_name[..first_name.len().min(4)].to_lowercase()),
            None => true,
        }
    }));

    // ↓ moves the highlight (after the filter, from the top).
    let before = rt.state.new_chat.active;
    key(&mut rt, Key::Down);
    assert_eq!(
        rt.state.new_chat.active,
        (before + 1).min(filtered.len() - 1)
    );
    key(&mut rt, Key::Up);
    assert_eq!(rt.state.new_chat.active, before);
}

#[test]
fn enter_opens_an_existing_dm_without_creating_anything() {
    let mut rt = runtime(AppState::with_mock(12));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);

    let rows = rt.state.new_chat.rows();
    let (at, contact) = rows
        .iter()
        .enumerate()
        .find_map(|(i, r)| {
            r.contact()
                .filter(|c| c.existing_dm().is_some())
                .map(|c| (i, c.clone()))
        })
        .expect("the mock's DMs are contacts");
    let chat_id = contact.existing_dm().expect("dm").to_owned();
    rt.state.new_chat.active = at;
    let before = rt.state.chats.len();

    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected, chat_id, "the existing room is open");
    assert_eq!(rt.state.chats.len(), before, "no row was invented");
    assert!(!rt.state.new_chat.open);
    assert!(rt.state.composer.focused);
}

#[test]
fn a_read_only_backend_shows_the_contact_but_refuses_the_create() {
    let backend: Rc<dyn Backend> = Rc::new(MockBackend::read_only());
    let mut rt = runtime(AppState::with_backend_for_test(backend, None));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);

    assert!(
        !rt.state.can_start_chat(),
        "a read-only backend may not create"
    );
    let rows = rt.state.new_chat.rows();
    assert!(!rows.is_empty(), "contacts are still listed");
    let at = rows
        .iter()
        .position(|r| r.contact().is_some_and(|c| c.existing_dm().is_none()))
        .expect("a contact without a DM");
    rt.state.new_chat.active = at;
    let before = rt.state.chats.len();

    let mut tx = Tx::default();
    rt.state
        .update(AppMsg::NewChat(NewChatMsg::Accept), &mut tx);
    assert!(rt.state.new_chat.open, "the dialog stays up");
    assert_eq!(rt.state.chats.len(), before, "nothing was created");
    assert!(
        rt.state
            .new_chat
            .note()
            .is_some_and(|n| n.contains("read-only")),
        "the reason is shown, got {:?}",
        rt.state.new_chat.note()
    );
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).iter().any(|t| t.contains("read-only")),
        "the reason is drawn under the list"
    );
}

#[test]
fn the_network_chip_switches_the_contact_book() {
    let mut rt = runtime(AppState::with_mock(12));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);
    let first = rt.state.new_chat.network.expect("a network");

    let other = Network::ALL
        .into_iter()
        .find(|n| {
            *n != first
                && rt.state.accounts.iter().any(|a| {
                    a.network == *n
                        && a.state != booplet_ui_model::model::AccountState::Unconfigured
                })
        })
        .expect("a second network");
    let key = NewChatNetworkKey::new(other.id()).to_string();
    let r = rt.presented(&key).expect("the chip").0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.new_chat.network, Some(other));
    assert!(
        rt.state
            .new_chat
            .book
            .as_ref()
            .is_some_and(|b| b.contacts.iter().any(|c| c.network == other)),
        "the book switched with the chip"
    );
}

// ---------------------------------------------------------------------------
// Bridge contact avatars (booplet-ta9)
// ---------------------------------------------------------------------------

/// A scripted live backend whose contact book mixes a bridge picture, an
/// undelivered picture and no picture at all. It records the media requests the
/// dialog makes; deliveries are driven by the test.
struct ContactBackend {
    accounts: Vec<Account>,
    book: ContactBook,
    /// `contacts()` calls so far; the second one can answer `Loading` to prove
    /// the dialog paints its cached book instead of an empty list.
    calls: Cell<usize>,
    loading_after_first: bool,
    recorded: Arc<Mutex<Vec<MediaRequest>>>,
}

impl Backend for ContactBackend {
    fn label(&self) -> &str {
        "scripted live"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn chats(&self) -> Vec<Chat> {
        vec![Chat::empty("chat-1", "Alice", Network::WhatsApp)]
    }

    fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
        Vec::new()
    }

    fn accounts(&self) -> Vec<Account> {
        self.accounts.clone()
    }

    fn contacts(&self, account_id: &str) -> ContactSource {
        self.calls.set(self.calls.get() + 1);
        if self.loading_after_first && self.calls.get() > 1 {
            return ContactSource::Loading;
        }
        let mut book = self.book.clone();
        book.account_id = account_id.to_owned();
        ContactSource::Ready(book)
    }

    fn request_media(&self, request: MediaRequest) {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(request);
    }
}

fn account() -> Account {
    Account {
        network: Network::WhatsApp,
        display_name: "WhatsApp".into(),
        state: AccountState::Connected,
        bridge_id: "whatsapp".into(),
        login_id: None,
        username: None,
        message: None,
    }
}

fn contact(id: &str, name: &str, avatar: Option<&str>) -> Contact {
    let contact = Contact::new(id, name, "whatsapp", Network::WhatsApp);
    match avatar {
        Some(mxc) => contact.with_avatar(Avatar::plain(mxc)),
        None => contact,
    }
}

fn contact_book() -> ContactBook {
    let mut book = ContactBook::new("whatsapp", Network::WhatsApp);
    book.caps = ContactCaps {
        contact_list: true,
        resolve: false,
        any_phone: false,
        search: false,
        create_dm: true,
    };
    book.contacts = vec![
        contact("c1", "Alice", Some("mxc://beeper.com/alice")),
        contact("c2", "Bob", Some("mxc://beeper.com/bob")),
        contact("c3", "Carol", None),
    ];
    book
}

fn contact_runtime(
    loading_after_first: bool,
) -> (Runtime<AppState>, Arc<Mutex<Vec<MediaRequest>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let backend: Rc<dyn Backend> = Rc::new(ContactBackend {
        accounts: vec![account()],
        book: contact_book(),
        calls: Cell::new(0),
        loading_after_first,
        recorded: Arc::clone(&recorded),
    });
    let mut state = AppState::with_backend_for_test(backend, None);
    state.attach_waker(Arc::new(|| {}));
    let mut rt = Runtime::new(state, view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    (rt, recorded)
}

fn open_dialog(rt: &mut Runtime<AppState>) {
    rt.update(|s, tx| s.update(AppMsg::NewChat(NewChatMsg::Open), tx));
    rt.frame(1.0 / 60.0);
}

fn requests(recorded: &Arc<Mutex<Vec<MediaRequest>>>) -> Vec<MediaRequest> {
    recorded.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn avatar_key(mxc: &str) -> String {
    MediaSpec::avatar(mxc).cache_key(booplet_rune::media_live::avatar_px(
        ROW_AVATAR_PT,
        booplet_rune::media_live::REQUEST_SCALE,
    ))
}

fn deliver(rt: &mut Runtime<AppState>, key: &str) {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/attach-photo.png");
    let bytes: Arc<[u8]> = Arc::from(std::fs::read(path).expect("the fixture PNG"));
    rt.update(|s, tx| {
        s.update(
            AppMsg::MediaLoaded {
                key: key.to_owned(),
                bytes,
            },
            tx,
        )
    });
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn bridge_contact_avatars_are_requested_once_and_painted() {
    let (mut rt, recorded) = contact_runtime(false);
    open_dialog(&mut rt);

    // Only the two contacts with a bridge picture are fetched: the third keeps
    // the initials disc, so no request is made for it.
    let first = requests(&recorded);
    assert_eq!(first.len(), 2, "one request per contact with an avatar");
    assert_eq!(first[0].key, avatar_key("mxc://beeper.com/alice"));
    assert_eq!(first[1].key, avatar_key("mxc://beeper.com/bob"));
    assert!(
        first
            .iter()
            .all(|r| r.spec.avatar && r.key.starts_with("avatar:")),
        "every contact picture is a square avatar fetch"
    );
    assert_eq!(
        first[0].px,
        booplet_rune::media_live::avatar_px(ROW_AVATAR_PT, booplet_rune::media_live::REQUEST_SCALE)
    );

    // Nothing paints before the bytes arrive: every row is still initials.
    for id in ["c1", "c2", "c3"] {
        assert!(present(&rt, NewChatRowKey::new(id).as_str()), "row {id}");
        assert!(
            !present(&rt, NewChatAvatarKey::new(id).as_str()),
            "no photo for {id} before its blob"
        );
    }

    deliver(&mut rt, &first[0].key);
    assert!(
        present(&rt, NewChatAvatarKey::new("c1").as_str()),
        "Alice's bridge picture mounts over her initials"
    );
    assert!(
        !present(&rt, NewChatAvatarKey::new("c2").as_str()),
        "Bob's picture has not arrived"
    );
    assert!(
        !present(&rt, NewChatAvatarKey::new("c3").as_str()),
        "Carol has no bridge picture and keeps the initials"
    );

    deliver(&mut rt, &first[1].key);
    assert!(
        present(&rt, NewChatAvatarKey::new("c2").as_str()),
        "Bob's picture mounts too"
    );
}

#[test]
fn a_cached_contact_avatar_is_not_requested_again_on_reopen() {
    let (mut rt, recorded) = contact_runtime(true);
    open_dialog(&mut rt);
    let first = requests(&recorded);
    assert_eq!(first.len(), 2);
    for request in &first {
        deliver(&mut rt, &request.key);
    }
    let delivered = requests(&recorded).len();

    // Close and reopen. The backend answers the second `contacts()` with
    // `Loading`, so the list can only be painted from the dialog's cached book;
    // the decoded textures are still resident, so no second media request goes
    // out.
    key(&mut rt, Key::Escape);
    assert!(!rt.state.new_chat.open);
    open_dialog(&mut rt);

    assert!(
        rt.state
            .new_chat
            .book
            .as_ref()
            .is_some_and(|b| b.contacts.len() == 3),
        "the cached contact book paints while the bridge refreshes"
    );
    assert!(
        rt.state.new_chat.loading,
        "the fresh answer is still in flight"
    );
    assert_eq!(
        rt.state.new_chat.rows().len(),
        3,
        "the reopen shows the contacts immediately"
    );
    assert_eq!(
        requests(&recorded).len(),
        delivered,
        "resident avatars are not fetched a second time"
    );
    assert!(
        present(&rt, NewChatAvatarKey::new("c1").as_str())
            && present(&rt, NewChatAvatarKey::new("c2").as_str()),
        "the cached pictures paint on the reopen"
    );
}

#[test]
fn the_mock_contact_book_mixes_bridge_avatars_and_initials() {
    // The fixture half of booplet-ta9: some contacts carry an avatar URI and
    // some do not, so both the picture path and the initials fallback are
    // reachable. booplet-80y gives the mock a small media path: the avatar URI
    // is answered with a generated fixture PNG through the normal Media event,
    // so the picture mounts and the initials stay the exception.
    let mut rt = runtime(AppState::with_mock(12));
    open_dialog(&mut rt);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let contacts: Vec<Contact> = rt
        .state
        .new_chat
        .rows()
        .iter()
        .filter_map(|r| r.contact().cloned())
        .collect();
    assert!(
        contacts.iter().any(|c| c.avatar.is_some()),
        "a fixture contact has a bridge picture"
    );
    assert!(
        contacts.iter().any(|c| c.avatar.is_none()),
        "and one keeps the initials"
    );
    let mut pictured = 0;
    for contact in contacts {
        assert!(
            present(&rt, NewChatRowKey::new(&contact.id).as_str()),
            "the row mounts for {}",
            contact.name
        );
        let painted = present(&rt, NewChatAvatarKey::new(&contact.id).as_str());
        if contact.avatar.is_some() {
            assert!(
                painted,
                "the mock serves {}'s generated picture",
                contact.name
            );
            pictured += 1;
        } else {
            assert!(
                !painted,
                "{} has no picture and keeps the initials disc",
                contact.name
            );
        }
    }
    assert!(pictured > 0, "at least one fixture picture was painted");
}
