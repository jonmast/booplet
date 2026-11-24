//! Bridge contact lists and identifier resolution: the read half of
//! "start a chat".
//!
//! Beeper DMs are bridge portals, so the person you want to talk to is
//! identified by the bridge, not by Matrix. bridgev2 exposes that over its
//! provisioning API (docs/research/k6o-new-chat.md §2):
//!
//! ```text
//! GET  /_matrix/provision/v3/capabilities
//! GET  /_matrix/provision/v3/contacts
//! GET  /_matrix/provision/v3/resolve_identifier/{identifier}
//! POST /_matrix/provision/v3/{create_dm,create_group}   <- writes, not here
//! ```
//!
//! Everything in this module is read-only: capabilities, the contact list and
//! resolving a phone number/username into a contact. The `create_dm` POST is a
//! write (it creates a Matrix room and can send a message request on the remote
//! network) and lives in `booplet-ui-model`'s gated `live_write` module, which
//! builds its request through [`ProvisioningTarget`] so the URL, auth and login
//! selection cannot drift between the read and the write.
//!
//! The provisioning host is per bridge and is not discoverable from a Matrix
//! session (matrix.beeper.com answers 404 for `/_matrix/provision`; see the
//! research note). It is therefore configuration: `BEEPER_PROVISION_BASE`, or
//! `BEEPER_PROVISION_BASE_<BRIDGE>` for one network.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The provisioning prefix bridgev2 mounts by default
/// (`provisioning.prefix` in the bridge config).
pub const DEFAULT_PREFIX: &str = "/_matrix/provision";

/// Resolving an identifier is a remote lookup; a cold bridge can take a while.
pub const TIMEOUT: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolveCaps {
    #[serde(default)]
    pub create_dm: bool,
    #[serde(default)]
    pub lookup_phone: bool,
    #[serde(default)]
    pub lookup_email: bool,
    #[serde(default)]
    pub lookup_username: bool,
    /// Some networks (Google Messages) DM any phone number without a lookup.
    #[serde(default)]
    pub any_phone: bool,
    #[serde(default)]
    pub contact_list: bool,
    #[serde(default)]
    pub search: bool,
}

impl ResolveCaps {
    /// Whether typed text can be resolved at all.
    pub fn can_resolve(&self) -> bool {
        self.lookup_phone || self.lookup_email || self.lookup_username || self.any_phone
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caps {
    #[serde(default)]
    pub resolve_identifier: ResolveCaps,
}

/// One contact, exactly as `/v3/contacts` and `/v3/resolve_identifier` return
/// it (`RespResolveIdentifier` in mautrix-go's `provisionutil`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionedContact {
    /// The network's user id (a JID, a phone number, …).
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar_url: String,
    /// Phone numbers, emails and usernames the bridge knows for the person.
    #[serde(default)]
    pub identifiers: Vec<String>,
    /// The ghost (`@whatsapp_123:beeper.com`), when the bridge has one.
    #[serde(default)]
    pub mxid: String,
    /// The DM room, when one already exists. The common case: open it and do
    /// not ask the bridge to create anything.
    #[serde(default, rename = "dm_room_mxid")]
    pub dm_room_id: String,
}

impl ProvisionedContact {
    /// The avatar URI, when the bridge sent one this client can fetch.
    ///
    /// bridgev2 fills `avatar_url` from the ghost's `AvatarMXC`
    /// (`provisionutil/listcontacts.go`), so it is an `mxc://` URI. A bridge
    /// that answers with an `http(s)://` URL (the field is a
    /// `ContentURIString`) has no mxc for the media layer to fetch, and this
    /// client does not run a second, plain-HTTP downloader: such a contact
    /// keeps the initials avatar.
    pub fn avatar_mxc(&self) -> Option<&str> {
        let url = self.avatar_url.trim();
        url.starts_with("mxc://").then_some(url)
    }

    /// A name to show: the bridge's, else the ghost's localpart, else the id.
    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_owned();
        }
        if let Some(local) = self.mxid.split(':').next() {
            let local = local.trim_start_matches('@');
            if !local.is_empty() && local != self.mxid {
                return local.to_owned();
            }
        }
        if self.id.trim().is_empty() {
            "Unknown contact".to_owned()
        } else {
            self.id.clone()
        }
    }

    /// The existing DM, if the bridge already has one.
    pub fn existing_dm(&self) -> Option<&str> {
        let room = self.dm_room_id.trim();
        (!room.is_empty()).then_some(room)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ContactsResponse {
    #[serde(default)]
    contacts: Vec<ProvisionedContact>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<ProvisionedContact>,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum ContactsError {
    /// The bridge answered but this network cannot do it (bridgev2 returns
    /// `M_UNRECOGNIZED` for an unimplemented interface). Carries the bridge's
    /// sentence, which is fit to show.
    #[error("{0}")]
    Unsupported(String),
    /// The identifier does not exist on the network (`M_NOT_FOUND`).
    #[error("No one on this network matches that")]
    NotFound,
    /// The login is missing or logged out (`FI.MAU.NOT_LOGGED_IN`).
    #[error("This account is not connected")]
    NotLoggedIn,
    /// Any other HTTP answer, with the bridge's own message when it sent one.
    #[error("{message}")]
    Status {
        status: u16,
        code: String,
        message: String,
    },
    #[error("could not reach the bridge: {0}")]
    Http(String),
    #[error("the bridge sent an unexpected answer: {0}")]
    Protocol(String),
}

impl ContactsError {
    /// A sentence for the dialog.
    pub fn reason(&self) -> String {
        self.to_string()
    }

    fn from_status(status: u16, body: &str) -> Self {
        let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        let code = value
            .get("errcode")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        let message = value
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        match (status, code.as_str()) {
            (404, _) | (_, "M_NOT_FOUND") => ContactsError::NotFound,
            (400 | 403, "FI.MAU.NOT_LOGGED_IN") => ContactsError::NotLoggedIn,
            (_, "M_UNRECOGNIZED") => ContactsError::Unsupported(if message.is_empty() {
                "this bridge does not support that".to_owned()
            } else {
                message
            }),
            _ => ContactsError::Status {
                status,
                code,
                message: if message.is_empty() {
                    format!("the bridge answered HTTP {status}")
                } else {
                    message
                },
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Target: where one bridge's provisioning API lives
// ---------------------------------------------------------------------------

/// The address of one bridge login's provisioning API.
///
/// `base` is the bridge's provisioning root including the prefix, e.g.
/// `http://127.0.0.1:29331/_matrix/provision`. Every request carries
/// `?user_id=` (bridgev2's Matrix-token auth checks the token against it) and
/// `?login_id=` when the bridge has more than one login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisioningTarget {
    pub base: String,
    pub user_id: String,
    pub login_id: Option<String>,
}

impl ProvisioningTarget {
    pub fn new(
        base: impl Into<String>,
        user_id: impl Into<String>,
        login_id: Option<String>,
    ) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_owned(),
            user_id: user_id.into(),
            login_id: login_id.filter(|id| !id.trim().is_empty()),
        }
    }

    /// One request against the bridge. `path` is relative to the base
    /// (`v3/contacts`). The caller adds the bearer token: the read path has it
    /// from the session, and the gated write path takes it from the same place.
    pub fn request(
        &self,
        http: &reqwest::Client,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::RequestBuilder {
        let mut url = format!(
            "{}/{}?user_id={}",
            self.base,
            path.trim_start_matches('/'),
            percent_encode_path(self.user_id.trim())
        );
        if let Some(login) = self.login_id.as_deref() {
            url.push_str("&login_id=");
            url.push_str(&percent_encode_path(login.trim()));
        }
        http.request(method, url)
    }
}

/// The configured provisioning root for a bridge id, if any.
///
/// `BEEPER_PROVISION_BASE_<BRIDGE>` (bridge id upper-cased, non-alphanumeric
/// runs to `_`, e.g. `BEEPER_PROVISION_BASE_WHATSAPP`) wins over the shared
/// `BEEPER_PROVISION_BASE`. Both name the bridge's provisioning root,
/// including `/_matrix/provision`.
pub fn configured_base(bridge_id: &str) -> Option<String> {
    std::env::var(provision_base_key(bridge_id))
        .ok()
        .or_else(|| std::env::var("BEEPER_PROVISION_BASE").ok())
        .map(|base| base.trim().trim_end_matches('/').to_owned())
        .filter(|base| !base.is_empty())
}

/// The environment variable that overrides one bridge's provisioning root.
pub fn provision_base_key(bridge_id: &str) -> String {
    format!(
        "BEEPER_PROVISION_BASE_{}",
        bridge_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect::<String>()
    )
}

// ---------------------------------------------------------------------------
// The read client
// ---------------------------------------------------------------------------

/// Read-only bridgev2 provisioning client. Neither this type nor this module
/// can create anything: there is no `create_dm`/`create_group` here, and
/// `scripts/check-readonly.sh` refuses those spellings outside the write
/// module.
#[derive(Debug, Clone)]
pub struct ContactsClient {
    target: ProvisioningTarget,
    http: reqwest::Client,
}

impl ContactsClient {
    /// `token` is the session's Matrix access token; the bridge must run with
    /// `provisioning.allow_matrix_auth` for bridgev2 to accept it.
    pub fn new(
        target: ProvisioningTarget,
        token: impl Into<String>,
    ) -> Result<Self, ContactsError> {
        let mut headers = reqwest::header::HeaderMap::new();
        let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.into()))
            .map_err(|_| ContactsError::Protocol("invalid access token".into()))?;
        value.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, value);
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent(format!("booplet/{}", env!("CARGO_PKG_VERSION")))
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| ContactsError::Http(e.to_string()))?;
        Ok(Self { target, http })
    }

    pub fn target(&self) -> &ProvisioningTarget {
        &self.target
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ContactsError> {
        let res = self
            .target
            .request(&self.http, reqwest::Method::GET, path)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| ContactsError::Http(e.to_string()))?;
        let status = res.status();
        let body = res
            .text()
            .await
            .map_err(|e| ContactsError::Http(e.to_string()))?;
        if !status.is_success() {
            return Err(ContactsError::from_status(status.as_u16(), &body));
        }
        serde_json::from_str(&body).map_err(|e| ContactsError::Protocol(e.to_string()))
    }

    /// What the bridge's network supports: contacts list, identifier lookups,
    /// DM creation, name search.
    pub async fn capabilities(&self) -> Result<Caps, ContactsError> {
        self.get("v3/capabilities").await
    }

    /// The user's address book on this network.
    pub async fn contacts(&self) -> Result<Vec<ProvisionedContact>, ContactsError> {
        let response: ContactsResponse = self.get("v3/contacts").await?;
        Ok(response.contacts)
    }

    /// Remote user search by name, when `Caps::search` says so.
    pub async fn search(&self, query: &str) -> Result<Vec<ProvisionedContact>, ContactsError> {
        let res = self
            .target
            .request(&self.http, reqwest::Method::POST, "v3/search_users")
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "query": query }))
            .send()
            .await
            .map_err(|e| ContactsError::Http(e.to_string()))?;
        let status = res.status();
        let body = res
            .text()
            .await
            .map_err(|e| ContactsError::Http(e.to_string()))?;
        if !status.is_success() {
            return Err(ContactsError::from_status(status.as_u16(), &body));
        }
        let response: SearchResponse =
            serde_json::from_str(&body).map_err(|e| ContactsError::Protocol(e.to_string()))?;
        Ok(response.results)
    }

    /// Turn a phone number, email, username or ghost id into a contact.
    ///
    /// `Ok(None)` is not expected from bridgev2 (it answers 404 instead), but
    /// an empty body is treated as "not found" rather than an error.
    pub async fn resolve(
        &self,
        identifier: &str,
    ) -> Result<Option<ProvisionedContact>, ContactsError> {
        let encoded = percent_encode_path(identifier.trim());
        let contact: ProvisionedContact = self
            .get(&format!("v3/resolve_identifier/{encoded}"))
            .await?;
        if contact.id.trim().is_empty() && contact.mxid.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(contact))
    }
}

/// Percent-encode one path segment (a phone number's `+`, a `@user:server`
/// ghost's colon). `url` is not a dependency here, so this is the RFC 3986
/// unreserved set and nothing else.
pub fn percent_encode_path(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contact_response_parses_as_bridgev2_writes_it() {
        let body = r#"{"contacts":[
          {"id":"1234567890@s.whatsapp.net","name":"Jane Doe",
           "avatar_url":"mxc://beeper.com/abc","identifiers":["+14155550123"],
           "mxid":"@whatsapp_1234567890:beeper.com",
           "dm_room_mxid":"!dm:beeper.com"},
          {"id":"+14155550199","mxid":"@whatsapp_199:beeper.com"}]}"#;
        let response: ContactsResponse = serde_json::from_str(body).expect("parses");
        assert_eq!(response.contacts.len(), 2);
        let jane = &response.contacts[0];
        assert_eq!(jane.display_name(), "Jane Doe");
        assert_eq!(jane.existing_dm(), Some("!dm:beeper.com"));
        let unnamed = &response.contacts[1];
        assert_eq!(unnamed.display_name(), "whatsapp_199");
        assert_eq!(unnamed.existing_dm(), None, "no DM yet");
    }

    #[test]
    fn a_contact_avatar_is_the_mxc_the_bridge_sent() {
        let body = r#"{"contacts":[
          {"id":"1@s.whatsapp.net","name":"Jane","avatar_url":"mxc://beeper.com/jane"},
          {"id":"2@s.whatsapp.net","name":"Sam"},
          {"id":"3@s.whatsapp.net","name":"Web","avatar_url":"https://example.com/a.png"},
          {"id":"4@s.whatsapp.net","name":"Blank","avatar_url":"  "}]}"#;
        let response: ContactsResponse = serde_json::from_str(body).expect("parses");
        assert_eq!(
            response.contacts[0].avatar_mxc(),
            Some("mxc://beeper.com/jane")
        );
        assert_eq!(response.contacts[1].avatar_mxc(), None, "no avatar_url");
        assert_eq!(
            response.contacts[2].avatar_mxc(),
            None,
            "a plain URL is not an mxc this client can fetch"
        );
        assert_eq!(response.contacts[3].avatar_mxc(), None, "blank");
    }

    #[test]
    fn capabilities_parse_the_flags_the_connectors_send() {
        // mautrix/gmessages: DM any number, no lookup, no contact list.
        let caps: Caps = serde_json::from_str(
            r#"{"resolve_identifier":{"create_dm":true,"lookup_phone":false,
                "any_phone":true,"contact_list":false},"group_creation":{}}"#,
        )
        .expect("parses");
        assert!(caps.resolve_identifier.create_dm);
        assert!(caps.resolve_identifier.any_phone);
        assert!(caps.resolve_identifier.can_resolve());
        assert!(!caps.resolve_identifier.contact_list);
        // A bridge that answers `{}` supports nothing.
        let empty: Caps = serde_json::from_str("{}").expect("parses");
        assert!(!empty.resolve_identifier.can_resolve());
        assert!(!empty.resolve_identifier.create_dm);
    }

    #[test]
    fn status_bodies_map_to_the_reasons_the_dialog_shows() {
        let not_found = ContactsError::from_status(
            404,
            r#"{"errcode":"M_NOT_FOUND","error":"Identifier not found"}"#,
        );
        assert_eq!(not_found, ContactsError::NotFound);

        let unsupported = ContactsError::from_status(
            400,
            r#"{"errcode":"M_UNRECOGNIZED","error":"This bridge does not support listing contacts"}"#,
        );
        assert_eq!(
            unsupported,
            ContactsError::Unsupported("This bridge does not support listing contacts".to_owned())
        );

        let logged_out = ContactsError::from_status(
            403,
            r#"{"errcode":"FI.MAU.NOT_LOGGED_IN","error":"Not logged in"}"#,
        );
        assert_eq!(logged_out, ContactsError::NotLoggedIn);

        let other = ContactsError::from_status(500, "boom");
        assert!(matches!(other, ContactsError::Status { status: 500, .. }));
    }

    #[test]
    fn a_path_segment_is_encoded_so_a_phone_number_survives() {
        assert_eq!(
            percent_encode_path("+1 415 555 0123"),
            "%2B1%20415%20555%200123"
        );
        assert_eq!(
            percent_encode_path("@whatsapp_1:beeper.com"),
            "%40whatsapp_1%3Abeeper.com"
        );
        assert_eq!(percent_encode_path("jane.doe_1"), "jane.doe_1");
    }

    #[test]
    fn the_target_puts_user_and_login_in_the_query() {
        let target = ProvisioningTarget::new(
            "http://127.0.0.1:9/_matrix/provision/",
            "@me:beeper.com",
            Some("4".into()),
        );
        assert_eq!(target.base, "http://127.0.0.1:9/_matrix/provision");
        let http = reqwest::Client::new();
        let request = target
            .request(&http, reqwest::Method::GET, "v3/contacts")
            .build()
            .expect("request builds");
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(
            request.url().as_str(),
            "http://127.0.0.1:9/_matrix/provision/v3/contacts?user_id=%40me%3Abeeper.com&login_id=4"
        );
    }

    #[test]
    fn the_env_lookup_names_the_bridge_specific_variable() {
        assert_eq!(
            provision_base_key("whatsapp"),
            "BEEPER_PROVISION_BASE_WHATSAPP"
        );
        assert_eq!(
            provision_base_key("local-whatsapp"),
            "BEEPER_PROVISION_BASE_LOCAL_WHATSAPP"
        );
        assert_eq!(
            provision_base_key("slackgo.TEAM-USER"),
            "BEEPER_PROVISION_BASE_SLACKGO_TEAM_USER"
        );
    }
}
