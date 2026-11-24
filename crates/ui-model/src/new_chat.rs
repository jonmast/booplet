//! "New chat": the plain data the dialog and the backend boundary share.
//!
//! Starting a DM is a bridge operation (a portal, not a Matrix
//! `create_room`), so the backend answers three questions: which contacts does
//! this account have, what does this typed phone/username resolve to, and (in
//! a write build) open the DM. The wire protocol and per-network differences
//! are in `docs/research/k6o-new-chat.md`.
//!
//! This module is UI-agnostic and pure: the filtering, the "open the existing
//! DM" rule and the reasons a build cannot create are here, unit-tested
//! without a window or a network.

use serde::{Deserialize, Serialize};

use crate::model::{Avatar, Network};
use crate::seed::hash64;

/// One person on a network, as the dialog shows them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    /// The network's own id (JID, phone number, remote handle).
    pub id: String,
    pub name: String,
    /// The account (bridge login) this contact belongs to.
    pub account_id: String,
    pub network: Network,
    /// Phone numbers, emails and usernames the bridge knows.
    pub identifiers: Vec<String>,
    /// The DM room, when one already exists. Selecting such a contact opens
    /// it and writes nothing.
    pub dm_chat_id: Option<String>,
    /// Palette seed for the procedural avatar.
    pub seed: u64,
    /// The bridge's picture for this person (`avatar_url`), fetched through the
    /// same media pipeline as every other avatar. `None` keeps the initials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Avatar>,
}

impl Contact {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        account_id: impl Into<String>,
        network: Network,
    ) -> Self {
        let name = name.into();
        Self {
            seed: hash64(&name),
            id: id.into(),
            name,
            account_id: account_id.into(),
            network,
            identifiers: Vec::new(),
            dm_chat_id: None,
            avatar: None,
        }
    }

    pub fn with_identifiers(mut self, identifiers: &[&str]) -> Self {
        self.identifiers = identifiers.iter().map(|s| (*s).to_owned()).collect();
        self
    }

    pub fn with_dm(mut self, chat_id: impl Into<String>) -> Self {
        self.dm_chat_id = Some(chat_id.into());
        self
    }

    pub fn with_avatar(mut self, avatar: Avatar) -> Self {
        self.avatar = Some(avatar);
        self
    }

    /// The existing DM's id, if any.
    pub fn existing_dm(&self) -> Option<&str> {
        self.dm_chat_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
    }

    /// Everything a query may match: the name, the identifiers, the ghost id.
    pub fn haystack(&self) -> String {
        let mut out = self.name.to_lowercase();
        for extra in self.identifiers.iter().chain(std::iter::once(&self.id)) {
            out.push(' ');
            out.push_str(&extra.to_lowercase());
        }
        out
    }
}

impl From<booplet_core::contacts::ProvisionedContact> for Contact {
    fn from(contact: booplet_core::contacts::ProvisionedContact) -> Self {
        // The account/network are filled in by the caller, which knows which
        // login answered.
        let name = contact.display_name();
        let dm = contact.existing_dm().map(str::to_owned);
        let avatar = contact.avatar_mxc().map(Avatar::plain);
        let mut out = Contact::new(contact.id, name, String::new(), Network::Other);
        out.identifiers = contact.identifiers;
        out.dm_chat_id = dm;
        out.avatar = avatar;
        out
    }
}

/// What one bridge login can do, from `/v3/capabilities`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactCaps {
    pub contact_list: bool,
    /// A phone/email/username can be resolved into a contact.
    pub resolve: bool,
    /// The network DMs any phone number without a lookup (Google Messages).
    pub any_phone: bool,
    pub search: bool,
    /// The bridge can create the DM (the read-only build still refuses).
    pub create_dm: bool,
}

impl From<booplet_core::contacts::Caps> for ContactCaps {
    fn from(caps: booplet_core::contacts::Caps) -> Self {
        let r = caps.resolve_identifier;
        ContactCaps {
            contact_list: r.contact_list,
            resolve: r.can_resolve(),
            any_phone: r.any_phone,
            search: r.search,
            create_dm: r.create_dm,
        }
    }
}

/// One account's contacts, plus what the bridge says it supports.
///
/// `note` carries a reason the list is empty or partial (a bridge without a
/// contact list, a disabled provisioning base) so the dialog can say why
/// instead of looking broken.
#[derive(Debug, Clone, PartialEq)]
pub struct ContactBook {
    pub account_id: String,
    pub network: Network,
    pub contacts: Vec<Contact>,
    pub caps: ContactCaps,
    pub note: Option<String>,
}

impl ContactBook {
    pub fn new(account_id: impl Into<String>, network: Network) -> Self {
        Self {
            account_id: account_id.into(),
            network,
            contacts: Vec::new(),
            caps: ContactCaps::default(),
            note: None,
        }
    }

    /// The best account-level note: an explicit one, else the capability gap.
    pub fn reason(&self) -> Option<String> {
        if let Some(note) = self.note.clone().filter(|n| !n.is_empty()) {
            return Some(note);
        }
        if self.contacts.is_empty() && !self.caps.contact_list && !self.caps.resolve {
            return Some(format!(
                "{} has no contact list on this bridge",
                self.network.label()
            ));
        }
        None
    }
}

/// Why the dialog cannot create a DM in this build.
pub const NO_WRITE_REASON: &str =
    "This build is read-only: it can open an existing chat but cannot start a new one.";

/// Why the dialog has no bridge to ask.
pub const NO_BRIDGE_REASON: &str = "No bridge contact API is configured for this network.";

/// Ask the backend for contacts: what it knows now, or that it is loading.
#[derive(Debug, Clone)]
pub enum ContactSource {
    Ready(ContactBook),
    /// A live backend is fetching; the answer arrives as
    /// [`crate::backend::BackendEvent::NewChat`].
    Loading,
    /// This backend/account has no provisioning API at all.
    Unavailable(String),
}

/// Turning typed text into a contact.
#[derive(Debug, Clone)]
pub enum Lookup {
    /// A live backend started the request.
    Pending,
    Found(Contact),
    NotFound(String),
    Unavailable(String),
}

/// What selecting a contact did.
#[derive(Debug, Clone)]
pub enum StartOutcome {
    /// The DM is openable now: an existing room, or one this build created.
    Opened { chat_id: String, created: bool },
    /// A write build asked the bridge; the room id arrives as an event.
    Pending,
}

/// Everything a backend reports back to the dialog.
#[derive(Debug, Clone)]
pub enum NewChatEvent {
    Contacts(ContactBook),
    Resolved {
        account_id: String,
        query: String,
        contact: Option<Contact>,
        error: Option<String>,
    },
    Started {
        contact: Contact,
        chat_id: String,
        created: bool,
    },
    Failed {
        account_id: String,
        message: String,
    },
}

/// Score one contact against a query, or `None` when it does not match.
///
/// A substring hit on the name or an identifier is what a contact search means
/// ("555" should find "+1 415 555 0123"), so that wins; the app's subsequence
/// matcher then orders the rest. An empty query matches everything.
pub fn score(query: &str, contact: &Contact) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    if contact.haystack().contains(&q) {
        // Earlier matches and shorter names first, like the switcher.
        let at = contact.haystack().find(&q).unwrap_or(0) as i32;
        return Some(100 - at - (contact.name.chars().count() as i32) / 2);
    }
    crate::fuzzy::fuzzy(&q, &contact.name)
}

/// The contacts matching `query`, best first.
pub fn filter<'a>(contacts: &'a [Contact], query: &str) -> Vec<&'a Contact> {
    let mut scored: Vec<(i32, usize)> = contacts
        .iter()
        .enumerate()
        .filter_map(|(i, c)| score(query, c).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .filter_map(|(_, i)| contacts.get(i))
        .collect()
}

/// Digits-only form of a typed phone number, so "+1 (415) 555-0123" and
/// "14155550123" compare equal.
pub fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// Whether a typed string looks like a phone number (and not a username).
pub fn looks_like_phone(text: &str) -> bool {
    let t = text.trim();
    let digit_count = t.chars().filter(char::is_ascii_digit).count();
    digit_count >= 5
        && t.chars()
            .all(|c| c.is_ascii_digit() || " +()-./".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jane() -> Contact {
        Contact::new(
            "1@s.whatsapp.net",
            "Jane Doe",
            "whatsapp",
            Network::WhatsApp,
        )
        .with_identifiers(&["+1 415 555 0123"])
    }

    #[test]
    fn a_phone_fragment_finds_the_identifier_not_just_the_name() {
        let all = vec![
            jane(),
            Contact::new(
                "2@s.whatsapp.net",
                "Sam Smith",
                "whatsapp",
                Network::WhatsApp,
            ),
        ];
        let hits = filter(&all, "555 0123");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Jane Doe");
        assert_eq!(
            filter(&all, "sam").first().map(|c| c.name.as_str()),
            Some("Sam Smith")
        );
        assert!(filter(&all, "zzz").is_empty());
        assert_eq!(filter(&all, "").len(), 2, "an empty query lists everyone");
    }

    #[test]
    fn an_existing_dm_is_the_only_state_that_matters_for_opening_one() {
        let mut contact = jane();
        assert_eq!(contact.existing_dm(), None);
        contact.dm_chat_id = Some("  ".into());
        assert_eq!(contact.existing_dm(), None, "a blank id is no DM");
        contact.dm_chat_id = Some("!dm:beeper.com".into());
        assert_eq!(contact.existing_dm(), Some("!dm:beeper.com"));
    }

    #[test]
    fn a_bridge_without_a_contact_list_explains_itself() {
        let mut book = ContactBook::new("gmessages", Network::Sms);
        book.caps = ContactCaps {
            any_phone: true,
            create_dm: true,
            ..ContactCaps::default()
        };
        assert!(
            book.reason().is_some(),
            "no list and no lookup needs a reason"
        );

        book.caps.resolve = true;
        assert!(
            book.reason().is_none(),
            "a resolve-only network needs no excuse"
        );

        book.note = Some("Provisioning is not configured".into());
        assert_eq!(
            book.reason().as_deref(),
            Some("Provisioning is not configured")
        );
    }

    #[test]
    fn capability_flags_come_from_bridgev2_verbatim() {
        let wire: booplet_core::contacts::Caps = serde_json::from_str(
            r#"{"resolve_identifier":{"create_dm":true,"any_phone":true,
                "contact_list":false,"lookup_phone":false}}"#,
        )
        .expect("parses");
        let caps = ContactCaps::from(wire);
        assert!(caps.any_phone && caps.create_dm);
        assert!(caps.resolve, "any_phone is a way to resolve");
        assert!(!caps.contact_list && !caps.search);
    }

    #[test]
    fn a_wire_contact_keeps_its_existing_dm_and_identifiers() {
        let wire: booplet_core::contacts::ProvisionedContact = serde_json::from_str(
            r#"{"id":"1@s.whatsapp.net","name":"Jane Doe","identifiers":["+1415"],
                "mxid":"@whatsapp_1:beeper.com","dm_room_mxid":"!dm:beeper.com"}"#,
        )
        .expect("parses");
        let contact = Contact::from(wire);
        assert_eq!(contact.name, "Jane Doe");
        assert_eq!(contact.existing_dm(), Some("!dm:beeper.com"));
        assert_eq!(contact.identifiers, vec!["+1415".to_owned()]);
        assert_eq!(contact.seed, hash64("Jane Doe"));
        assert_eq!(contact.avatar, None, "no avatar_url keeps the initials");
    }

    #[test]
    fn a_bridge_avatar_rides_the_contact_into_the_media_pipeline() {
        let wire: booplet_core::contacts::ProvisionedContact = serde_json::from_str(
            r#"{"id":"1@s.whatsapp.net","name":"Jane Doe",
                "avatar_url":"mxc://beeper.com/jane"}"#,
        )
        .expect("parses");
        let contact = Contact::from(wire);
        let avatar = contact.avatar.expect("the bridge's picture");
        assert_eq!(avatar.mxc, "mxc://beeper.com/jane");
        assert!(!avatar.is_empty());
        // The media spec is the app's one avatar request shape (a square crop).
        assert!(avatar.spec().avatar);

        let no_avatar: booplet_core::contacts::ProvisionedContact =
            serde_json::from_str(r#"{"id":"2@s.whatsapp.net","name":"Sam"}"#).expect("parses");
        assert_eq!(Contact::from(no_avatar).avatar, None);
    }

    #[test]
    fn phone_detection_separates_a_number_from_a_username() {
        assert!(looks_like_phone("+1 (415) 555-0123"));
        assert!(looks_like_phone("14155550123"));
        assert!(!looks_like_phone("@jane"));
        assert!(!looks_like_phone("jane"));
        assert_eq!(digits("+1 (415) 555-0123"), "14155550123");
    }
}
