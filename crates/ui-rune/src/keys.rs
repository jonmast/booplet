//! Typed element keys.
//!
//! Rune resolves `key()`, `Cx::layout()`, `Tx::scroll_to_bottom()`,
//! `Tx::scroll_into_view()` and `El::matched()` by string, and a typo is a
//! silent no-op (`id_index()` returns 0 instead of panicking). Every key the
//! view creates goes through one of these newtypes, so a rename is a compile
//! error at each use site. `tests/keys.rs` walks the keys the view creates and
//! asserts each one is present.

use std::fmt;

macro_rules! keyed {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn new(id: impl AsRef<str>) -> Self {
                Self(format!("{}{}", $prefix, id.as_ref()))
            }
            pub fn raw() -> Self {
                Self($prefix.to_string())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::raw()
            }
        }

        impl From<$name> for String {
            fn from(k: $name) -> String {
                k.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

keyed!(
    /// The root column (`Cx::layout("root")`).
    RootKey,
    "root"
);
keyed!(
    /// The inbox rail.
    RailKey,
    "rail"
);
keyed!(
    /// The chat sidebar (`presence` slides it in and out).
    SidebarKey,
    "sidebar"
);
keyed!(
    /// The inbox scroll viewport.
    ChatListKey,
    "chat-list"
);
keyed!(
    /// The growth stack inside the inbox viewport.
    ChatRowsKey,
    "chat-rows"
);
keyed!(
    /// One inbox row; the id is the chat id.
    ChatRowKey,
    "chat-row-"
);
keyed!(
    /// The open chat's timeline viewport.
    TimelineKey,
    "timeline"
);
keyed!(
    /// The growth stack inside the timeline viewport.
    TimelineRowsKey,
    "timeline-rows"
);
keyed!(
    /// One timeline row; the id is the message id.
    MessageRowKey,
    "msg-"
);
keyed!(
    /// One selectable message body; the id is the message id.
    MessageBodyKey,
    "body-"
);
keyed!(
    /// The conversation column.
    ConversationKey,
    "conversation"
);
keyed!(
    /// The composer field.
    ComposerKey,
    "composer"
);
keyed!(
    /// The Ctrl+K overlay.
    SwitcherKey,
    "switcher"
);
keyed!(
    /// The Ctrl+K query field.
    SwitcherInputKey,
    "switcher-input"
);
keyed!(
    /// A Ctrl+K result row; the id is the chat id.
    SwitcherRowKey,
    "switcher-row-"
);
keyed!(
    /// The "jump to latest" pill.
    LatestKey,
    "latest"
);
keyed!(
    /// The "older messages" loading chip at the top of the timeline.
    OlderKey,
    "older"
);
keyed!(
    /// A photo in a bubble, and its `matched` counterpart in the lightbox.
    MatchedPhotoKey,
    "photo-"
);
keyed!(
    /// The lightbox overlay.
    LightboxKey,
    "lightbox"
);
keyed!(
    /// The emoji lab scene's container.
    LabKey,
    "lab"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_prefixed_and_stable() {
        assert_eq!(SidebarKey::raw().as_str(), "sidebar");
        assert_eq!(ChatRowKey::new("chat-0001").as_str(), "chat-row-chat-0001");
        assert_eq!(String::from(ComposerKey::raw()), "composer");
    }
}
