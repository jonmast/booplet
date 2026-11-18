//! The sign-in field vocabulary: kinds, specs and the friendly validator.
//!
//! Split out of [`crate::wizard_flows`] because the sign-in sheet is real in a
//! `live` build while the network-linking scripts are mock-only. Both modes need
//! the same field kinds and the same field-attached error copy; `wizard_flows`
//! re-exports these names, so its callers did not move.

/// What the user types into one field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldKind {
    Text,
    Email,
    Password,
    Phone,
    /// A one-time code from the phone or authenticator. Rendered masked and
    /// never echoed: the view shows bullets, and the value never leaves state.
    Code,
    Cookie,
}

impl FieldKind {
    pub fn is_secret(self) -> bool {
        matches!(
            self,
            FieldKind::Password | FieldKind::Code | FieldKind::Cookie
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FieldSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub kind: FieldKind,
    /// An always-visible hint under the field ("Digits only · 6 numbers").
    pub hint: &'static str,
}

/// A friendly, field-attached validation result. The GTK probe's P2-3 filed
/// `provisioning protocol error: field Apple ID is required` as the bug; these
/// strings never mention the protocol, never echo the value and never name a
/// cookie's contents.
pub fn validate(field: &FieldSpec, value: &str) -> Result<(), String> {
    let value = value.trim();
    match field.kind {
        FieldKind::Text => {
            if value.is_empty() {
                return Err(format!("Enter {}.", field.label.to_lowercase()));
            }
        }
        FieldKind::Email => {
            if value.is_empty() {
                return Err("Enter your email address.".into());
            }
            // Deliberately loose: one @ with something on both sides and a dot
            // in the domain. Bridges accept more than a strict RFC parser.
            let mut parts = value.split('@');
            let (local, domain) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let shaped = !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !value.contains(char::is_whitespace)
                && parts.next().is_none();
            if !shaped {
                return Err("That doesn't look like an email address — check for a typo.".into());
            }
        }
        FieldKind::Password => {
            if value.is_empty() {
                return Err("Enter your password.".into());
            }
        }
        FieldKind::Phone => {
            let digits = value.chars().filter(|c| c.is_ascii_digit()).count();
            if digits < 7 {
                return Err("Enter your phone number, including the country code.".into());
            }
            if digits > 15 {
                return Err("That number is too long — check the country code.".into());
            }
        }
        FieldKind::Code => {
            if value.is_empty() {
                return Err("Enter the 6-digit code from your phone.".into());
            }
            let digits = value.chars().filter(|c| c.is_ascii_digit()).count();
            if digits != 6 || digits != value.len() {
                return Err("The code is 6 digits — numbers only.".into());
            }
        }
        FieldKind::Cookie => {
            if value.is_empty() {
                return Err(format!(
                    "Paste the {} cookie to continue.",
                    field.label.to_lowercase()
                ));
            }
            if value.chars().any(char::is_whitespace) {
                return Err("A cookie value has no spaces — check the paste.".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMAIL: FieldSpec = FieldSpec {
        id: "email",
        label: "Email",
        placeholder: "you@example.com",
        kind: FieldKind::Email,
        hint: "",
    };
    const CODE: FieldSpec = FieldSpec {
        id: "code",
        label: "6-digit code",
        placeholder: "6 digits",
        kind: FieldKind::Code,
        hint: "",
    };
    const PHONE: FieldSpec = FieldSpec {
        id: "phone",
        label: "Phone number",
        placeholder: "",
        kind: FieldKind::Phone,
        hint: "",
    };

    #[test]
    fn validation_is_friendly_and_never_mentions_the_protocol() {
        assert_eq!(
            validate(&EMAIL, "").unwrap_err(),
            "Enter your email address."
        );
        assert!(validate(&EMAIL, "not-an-email").is_err());
        assert!(validate(&EMAIL, "you@example.com").is_ok());
        // The GTK bug: "provisioning protocol error: field Apple ID is required".
        for bad in ["", "nope", "a@b", "a b@c.d"] {
            let msg = validate(&EMAIL, bad).unwrap_err();
            assert!(!msg.contains("protocol"), "{msg}");
            assert!(!msg.contains("field"), "{msg}");
            assert!(
                !msg.contains(bad) || bad.is_empty(),
                "{msg} echoes the value"
            );
        }
        assert!(validate(&CODE, "12345").is_err());
        assert!(validate(&CODE, "1234567").is_err());
        assert!(validate(&CODE, "12a456").is_err());
        assert!(validate(&CODE, "123456").is_ok());
        assert!(validate(&PHONE, "555").is_err());
        assert!(validate(&PHONE, "+1 415 555 0100").is_ok());
    }

    #[test]
    fn secret_fields_are_marked_secret() {
        assert!(FieldKind::Password.is_secret());
        assert!(FieldKind::Code.is_secret());
        assert!(FieldKind::Cookie.is_secret());
        assert!(!FieldKind::Email.is_secret());
        assert!(!FieldKind::Phone.is_secret());
    }
}
