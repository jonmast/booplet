//! The live half of the new-chat dialog (booplet-k6o): contacts, identifier
//! resolution and the target the gated `create_dm` write uses.
//!
//! Everything here is a **read**: `/v3/capabilities`, `/v3/contacts` and
//! `/v3/resolve_identifier`. The create call is a write and lives in
//! [`crate::live_write`] (`scripts/check-readonly.sh` enforces that split).
//!
//! The provisioning host is per bridge and not discoverable from a Matrix
//! session (docs/research/k6o-new-chat.md §4), so it is configuration:
//! `BEEPER_PROVISION_BASE_<BRIDGE>` or a shared `BEEPER_PROVISION_BASE`. With
//! neither set, the dialog says so instead of showing a dead search field.

use booplet_core::contacts::{ContactsClient, ProvisioningTarget};

use crate::model::Account;
use crate::new_chat::{Contact, ContactBook};

/// The provisioning target for one account, or the sentence the dialog shows.
///
/// `user_id` is the signed-in Matrix user (`?user_id=`), which bridgev2's
/// Matrix-token auth checks the session token against.
pub(crate) fn target(account: &Account, user_id: &str) -> Result<ProvisioningTarget, String> {
    let account_id = account.account_id();
    let (_bridge, login) = Account::split_account_id(&account_id);
    let base = booplet_core::contacts::configured_base(&account.bridge_id).ok_or_else(|| {
        format!(
            "No bridge contact API for {}. Set BEEPER_PROVISION_BASE (or {} ) to the bridge's provisioning URL.",
            account.network.label(),
            booplet_core::contacts::provision_base_key(&account.bridge_id)
        )
    })?;
    if user_id.trim().is_empty() {
        return Err("The session has no user id yet".to_owned());
    }
    Ok(ProvisioningTarget::new(
        base,
        user_id,
        login
            .map(str::to_owned)
            .or_else(|| account.login_id.clone()),
    ))
}

/// One bridge contact as the dialog's [`Contact`].
pub(crate) fn contact_from(
    account: &Account,
    contact: booplet_core::contacts::ProvisionedContact,
) -> Contact {
    let mut out = Contact::from(contact);
    out.account_id = account.account_id();
    out.network = account.network;
    out
}

/// Fetch capabilities and (when the bridge has one) the contact list.
pub(crate) async fn load_book(client: &ContactsClient, account: &Account) -> ContactBook {
    let mut book = ContactBook::new(account.account_id(), account.network);
    match client.capabilities().await {
        Ok(caps) => book.caps = caps.into(),
        Err(error) => {
            book.note = Some(error.reason());
            return book;
        }
    }
    if !book.caps.contact_list {
        // `ContactBook::reason` explains the gap (resolve-only, or nothing).
        return book;
    }
    match client.contacts().await {
        Ok(contacts) => {
            book.contacts = contacts
                .into_iter()
                .map(|contact| contact_from(account, contact))
                .collect();
            book.contacts.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then(a.id.cmp(&b.id))
            });
        }
        Err(error) => book.note = Some(error.reason()),
    }
    book
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountState, Network};

    fn account(bridge: &str, login: Option<&str>, network: Network) -> Account {
        Account {
            network,
            display_name: network.label().to_owned(),
            state: AccountState::Connected,
            bridge_id: bridge.to_owned(),
            login_id: login.map(str::to_owned),
            username: None,
            message: None,
        }
    }

    #[test]
    fn an_unconfigured_bridge_is_a_sentence_with_the_variable_name() {
        // The dev/test environment does not set these; if it ever does, this
        // assertion is about the branch, not the value.
        if booplet_core::contacts::configured_base("k6o-unset-bridge").is_some() {
            return;
        }
        let err = target(
            &account("k6o-unset-bridge", None, Network::WhatsApp),
            "@me:beeper.com",
        )
        .expect_err("unconfigured");
        assert!(err.contains("BEEPER_PROVISION_BASE"), "{err}");
        assert!(
            err.contains("BEEPER_PROVISION_BASE_K6O_UNSET_BRIDGE"),
            "{err}"
        );
    }

    #[test]
    fn the_account_id_carries_the_login_to_the_bridge_bindings() {
        let a = account("slackgo", Some("T1-U1"), Network::Other);
        assert_eq!(a.account_id(), "slackgo/T1-U1");
        assert_eq!(
            Account::split_account_id("slackgo/T1-U1"),
            ("slackgo", Some("T1-U1"))
        );
        assert_eq!(Account::split_account_id("whatsapp"), ("whatsapp", None));
    }
}
