//! The add-account flows, as data. Mock-only: this module is not compiled in a
//! `live` build (network linking happens in Beeper itself).
//!
//! bridgev2 describes a login as a small step machine: pick a flow, then answer
//! `user_input` / `cookies` steps and show `display_and_wait` ones until
//! `complete`. `beeper_lite_core::provision` implements that machine for the
//! real client, but its mock is wall-clock driven and advances a QR step after
//! two two-second polls — which makes a snapshot or a test depend on when it
//! ran (the GTK probe's P3-5: the QR screen self-completed before anyone could
//! look at it).
//!
//! The port keeps the same shapes and the same copy, but the scripts are plain
//! data here: no network, no clock, no tokens. The wizard's state machine in
//! [`crate::wizard`] walks them, and `--snap`/tests get a deterministic step
//! every time. Live provisioning stays behind the same gate as the rest of the
//! read-only port; nothing in this module can start a login.

/// The field vocabulary is shared with the (real) sign-in sheet, so it lives in
/// [`crate::wizard_fields`] and is re-exported here for the flow code.
pub use crate::wizard_fields::{FieldKind, FieldSpec, validate};

#[derive(Clone, Copy, Debug)]
pub struct CookieSpec {
    pub id: &'static str,
    pub label: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    Qr,
    /// A short code the user types on the phone. Mock data, clearly synthetic.
    Code(&'static str),
    /// Nothing to show but "waiting" (the bridge is contacting the network).
    Nothing,
}

#[derive(Clone, Copy, Debug)]
pub enum StepSpec {
    Form {
        id: &'static str,
        title: &'static str,
        instructions: &'static str,
        fields: &'static [FieldSpec],
    },
    Wait {
        id: &'static str,
        title: &'static str,
        instructions: &'static str,
        display: Display,
    },
    Cookies {
        id: &'static str,
        url: &'static str,
        fields: &'static [CookieSpec],
    },
    Complete {
        id: &'static str,
    },
}

impl StepSpec {
    pub fn id(self) -> &'static str {
        match self {
            StepSpec::Form { id, .. }
            | StepSpec::Wait { id, .. }
            | StepSpec::Cookies { id, .. }
            | StepSpec::Complete { id } => id,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            StepSpec::Form { title, .. } | StepSpec::Wait { title, .. } => title,
            StepSpec::Cookies { .. } => "Browser session",
            StepSpec::Complete { .. } => "Connected",
        }
    }

    pub fn instructions(self) -> &'static str {
        match self {
            StepSpec::Form { instructions, .. } | StepSpec::Wait { instructions, .. } => {
                instructions
            }
            StepSpec::Cookies { .. } => {
                "This build has no embedded browser. Paste the cookies from the session you \
                 already signed in with."
            }
            StepSpec::Complete { .. } => "Your chats arrive as the bridge imports them.",
        }
    }
}

/// One way to link a network.
#[derive(Clone, Copy, Debug)]
pub struct FlowSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct NetworkSpec {
    pub key: &'static str,
    pub label: &'static str,
    /// One line for the chooser row.
    pub blurb: &'static str,
}

/// The chooser order, the same as the GTK wizard's.
pub const NETWORKS: [NetworkSpec; 7] = [
    NetworkSpec {
        key: "whatsapp",
        label: "WhatsApp",
        blurb: "Scan a code, or link with your phone number",
    },
    NetworkSpec {
        key: "signal",
        label: "Signal",
        blurb: "Link this desktop as a Signal device",
    },
    NetworkSpec {
        key: "gmessages",
        label: "Google Messages",
        blurb: "Pair Google Messages from your Android phone",
    },
    NetworkSpec {
        key: "imessage",
        label: "iMessage",
        blurb: "Sign in with your Apple ID and a 2FA code",
    },
    NetworkSpec {
        key: "telegram",
        label: "Telegram",
        blurb: "Sign in with your phone number",
    },
    NetworkSpec {
        key: "discord",
        label: "Discord",
        blurb: "Scan a code from the Discord app",
    },
    NetworkSpec {
        key: "slack",
        label: "Slack",
        blurb: "Paste a browser session",
    },
];

pub fn network(key: &str) -> Option<&'static NetworkSpec> {
    NETWORKS.iter().find(|n| n.key == key)
}

pub fn label(key: &str) -> &'static str {
    network(key).map(|n| n.label).unwrap_or("Network")
}

/// The flows a network offers. WhatsApp has two — the flow chooser the GTK
/// probe found dead on Back (P2-4) — everything else has its one implicit
/// `default` flow, named for what it does.
pub fn flows(key: &str) -> &'static [FlowSpec] {
    match key {
        "whatsapp" => &[
            FlowSpec {
                id: "qr",
                name: "Scan a code",
                description: "Link WhatsApp by scanning a code with your phone's camera.",
            },
            FlowSpec {
                id: "pairing",
                name: "Use your phone number",
                description: "Enter your number, then type the code shown here on your phone.",
            },
        ],
        "signal" => &[FlowSpec {
            id: "default",
            name: "Link this device",
            description: "Link this desktop as one of your Signal devices.",
        }],
        "gmessages" => &[FlowSpec {
            id: "default",
            name: "Pair with your phone",
            description: "Pair Google Messages from the Android phone that has your number.",
        }],
        "imessage" => &[FlowSpec {
            id: "default",
            name: "Sign in with Apple ID",
            description: "Use the Apple ID iMessage is signed in with.",
        }],
        "telegram" => &[FlowSpec {
            id: "default",
            name: "Sign in with your phone number",
            description: "Telegram confirms the login on a device you already use.",
        }],
        "discord" => &[FlowSpec {
            id: "default",
            name: "Scan a code",
            description: "Scan from the Discord app on your phone.",
        }],
        "slack" => &[FlowSpec {
            id: "default",
            name: "Use a browser session",
            description: "Paste the cookies from a Slack session you already signed in with.",
        }],
        _ => &[],
    }
}

// -- the scripts ------------------------------------------------------------

const APPLE_ID: &[FieldSpec] = &[
    FieldSpec {
        id: "apple_id",
        label: "Apple ID",
        placeholder: "you@example.com",
        kind: FieldKind::Email,
        hint: "",
    },
    FieldSpec {
        id: "password",
        label: "Password",
        placeholder: "Your Apple ID password",
        kind: FieldKind::Password,
        hint: "Sent to Apple directly; this build never stores it.",
    },
];

const CODE_6: &[FieldSpec] = &[FieldSpec {
    id: "code",
    label: "Verification code",
    placeholder: "6 digits",
    kind: FieldKind::Code,
    hint: "Digits only · from your phone or authenticator",
}];

const PHONE: &[FieldSpec] = &[FieldSpec {
    id: "phone",
    label: "Phone number",
    placeholder: "+1 415 555 0100",
    kind: FieldKind::Phone,
    hint: "Include the country code",
}];

const SLACK_WORKSPACE: &[FieldSpec] = &[
    FieldSpec {
        id: "workspace",
        label: "Workspace",
        placeholder: "your-team.slack.com",
        kind: FieldKind::Text,
        hint: "",
    },
    FieldSpec {
        id: "email",
        label: "Email",
        placeholder: "you@example.com",
        kind: FieldKind::Email,
        hint: "",
    },
];

const SLACK_COOKIES: &[CookieSpec] = &[
    CookieSpec {
        id: "d",
        label: "d",
    },
    CookieSpec {
        id: "d-s",
        label: "d-s",
    },
];

const WHATSAPP_QR: &[StepSpec] = &[
    StepSpec::Wait {
        id: "fi.mau.whatsapp.qr",
        title: "Scan the code",
        instructions: "Open WhatsApp on your phone → Linked devices → Link a device.",
        display: Display::Qr,
    },
    StepSpec::Form {
        id: "fi.mau.whatsapp.2fa",
        title: "Two-step verification",
        instructions: "Two-step verification is on for this number.",
        fields: CODE_6,
    },
    StepSpec::Complete {
        id: "fi.mau.whatsapp.complete",
    },
];

const WHATSAPP_PAIRING: &[StepSpec] = &[
    StepSpec::Form {
        id: "fi.mau.whatsapp.phone",
        title: "Your phone number",
        instructions: "WhatsApp will ask your phone to confirm this link.",
        fields: PHONE,
    },
    StepSpec::Wait {
        id: "fi.mau.whatsapp.pairing",
        title: "Type this on your phone",
        instructions: "On your phone: WhatsApp → Linked devices → Link with phone number, then type \
             this code.",
        display: Display::Code("DEMO-7H3K"),
    },
    StepSpec::Complete {
        id: "fi.mau.whatsapp.complete",
    },
];

const SIGNAL: &[StepSpec] = &[
    StepSpec::Wait {
        id: "fi.mau.signal.qr",
        title: "Scan the code",
        instructions: "On your phone: Signal → Settings → Linked devices → Link new device.",
        display: Display::Qr,
    },
    StepSpec::Complete {
        id: "fi.mau.signal.complete",
    },
];

const GMESSAGES: &[StepSpec] = &[
    StepSpec::Wait {
        id: "fi.mau.gmessages.qr",
        title: "Scan the code",
        instructions: "On your Android phone: Google Messages → Device pairing.",
        display: Display::Qr,
    },
    StepSpec::Complete {
        id: "fi.mau.gmessages.complete",
    },
];

const IMESSAGE: &[StepSpec] = &[
    StepSpec::Form {
        id: "fi.mau.imessage.apple_id",
        title: "Sign in with your Apple ID",
        instructions: "Use the Apple ID that iMessage is signed in with on your phone.",
        fields: APPLE_ID,
    },
    StepSpec::Form {
        id: "fi.mau.imessage.2fa",
        title: "Two-factor code",
        instructions: "Apple sent a code to your other devices.",
        fields: CODE_6,
    },
    StepSpec::Complete {
        id: "fi.mau.imessage.complete",
    },
];

const TELEGRAM: &[StepSpec] = &[
    StepSpec::Form {
        id: "fi.mau.telegram.phone",
        title: "Your phone number",
        instructions: "Telegram sends the login code to this number.",
        fields: PHONE,
    },
    StepSpec::Wait {
        id: "fi.mau.telegram.code",
        title: "Check your Telegram app",
        instructions: "Approve the login on the device where Telegram is already signed in.",
        display: Display::Nothing,
    },
    StepSpec::Complete {
        id: "fi.mau.telegram.complete",
    },
];

const DISCORD: &[StepSpec] = &[
    StepSpec::Wait {
        id: "fi.mau.discord.qr",
        title: "Scan the code",
        instructions: "Open Discord on your phone → Settings → Scan QR code.",
        display: Display::Qr,
    },
    StepSpec::Complete {
        id: "fi.mau.discord.complete",
    },
];

const SLACK: &[StepSpec] = &[
    StepSpec::Form {
        id: "fi.mau.slack.workspace",
        title: "Your Slack workspace",
        instructions: "Which workspace is this login for?",
        fields: SLACK_WORKSPACE,
    },
    StepSpec::Cookies {
        id: "fi.mau.slack.cookies",
        url: "https://app.slack.com/client",
        fields: SLACK_COOKIES,
    },
    StepSpec::Complete {
        id: "fi.mau.slack.complete",
    },
];

/// The script for one network/flow pair. Empty means "no such flow", which the
/// wizard reports as a friendly error rather than starting anything.
pub fn script(network: &str, flow: &str) -> &'static [StepSpec] {
    match (network, flow) {
        ("whatsapp", "pairing") => WHATSAPP_PAIRING,
        ("whatsapp", _) => WHATSAPP_QR,
        ("signal", _) => SIGNAL,
        ("gmessages", _) => GMESSAGES,
        ("imessage", _) => IMESSAGE,
        ("telegram", _) => TELEGRAM,
        ("discord", _) => DISCORD,
        ("slack", _) => SLACK,
        _ => &[],
    }
}

// -- validation -------------------------------------------------------------
//
// `validate` lives in `crate::wizard_fields` (shared with the live sign-in
// sheet) and is re-exported at the top of this module.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_network_has_a_script_and_a_flow() {
        for net in NETWORKS {
            let flows = flows(net.key);
            let flow = flows.first().map(|f| f.id).unwrap_or("default");
            let script = script(net.key, flow);
            assert!(!script.is_empty(), "{} has no script", net.key);
            assert!(
                matches!(script.last(), Some(StepSpec::Complete { .. })),
                "{} does not end complete",
                net.key
            );
        }
    }

    #[test]
    fn whatsapp_offers_two_flows_and_both_complete() {
        let flows = flows("whatsapp");
        assert_eq!(flows.len(), 2);
        for flow in flows {
            let script = script("whatsapp", flow.id);
            assert!(matches!(script.last(), Some(StepSpec::Complete { .. })));
        }
        assert!(matches!(script("whatsapp", "qr")[0], StepSpec::Wait { .. }));
        assert!(matches!(
            script("whatsapp", "pairing")[0],
            StepSpec::Form { .. }
        ));
    }
}
