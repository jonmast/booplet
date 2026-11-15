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
keyed!(
    /// One row action (archive, pin, mute, mark unread); the id is
    /// `<chat-id>-<action>`.
    RowActionKey,
    "row-action-"
);
keyed!(
    /// One inbox filter chip; the id is the filter's stable name.
    InboxChipKey,
    "inbox-chip-"
);
keyed!(
    /// One rail space (inbox, archive); the id is the space name.
    RailSpaceKey,
    "rail-space-"
);
keyed!(
    /// One rail network filter; the id is `Network::id()`.
    RailNetKey,
    "rail-net-"
);
keyed!(
    /// The inbox's empty state.
    InboxEmptyKey,
    "inbox-empty"
);
keyed!(
    /// A changing count or tick glyph inside a row (the number is part of the id
    /// so a new value mounts with its pop).
    UnreadCountKey,
    "unread-count-"
);
keyed!(
    /// The composer as a whole (reply/edit bar + input row). The emoji picker is anchored to
    /// its top edge, so it stays above the whole composer, bar included.
    ComposerBoxKey,
    "composer-box"
);
keyed!(
    /// The composer's emoji button: the picker scales out of this corner.
    EmojiButtonKey,
    "composer-emoji"
);
keyed!(
    /// The emoji picker panel (anchored above the composer, never a centred popover).
    PickerKey,
    "picker"
);
keyed!(
    /// One picker cell; the id is the cell index in the current grid.
    PickerCellKey,
    "picker-cell-"
);
keyed!(
    /// One category tab; the id is the index into `emoji::GROUPS`.
    PickerTabKey,
    "picker-tab-"
);
keyed!(
    /// One skin-tone swatch; the id is the index into `emoji::TONES`.
    PickerToneKey,
    "picker-tone-"
);
keyed!(
    /// The `:shortcode:` completion popup, placed above the caret.
    CompletionKey,
    "emoji-completion"
);
keyed!(
    /// One completion row; the id is the row index.
    CompletionRowKey,
    "emoji-completion-row-"
);
keyed!(
    /// The reply/edit bar above the composer's input row.
    ModeBarKey,
    "composer-mode"
);
keyed!(
    /// The composer's attach button (the attachments menu's anchor).
    AttachButtonKey,
    "composer-attach"
);
keyed!(
    /// The attachments menu above the attach button.
    AttachMenuKey,
    "attach-menu"
);
keyed!(
    /// One attachment kind in the menu; the id is the kind's index.
    AttachOptionKey,
    "attach-option-"
);
keyed!(
    /// The staged attachment chip above the input row.
    StagedChipKey,
    "composer-staged"
);
keyed!(
    /// The draft's character count, shown for a long message.
    ComposerCountKey,
    "composer-count"
);
keyed!(
    /// The accounts surface's own close button.
    AccountsCloseKey,
    "accounts-close"
);
keyed!(
    /// The accounts surface (a layer above the app shell).
    AccountsKey,
    "accounts"
);
keyed!(
    /// The accounts surface's modal card.
    AccountsCardKey,
    "accounts-card"
);
keyed!(
    /// One account row; the id is the account's bridge/login id.
    AccountRowKey,
    "account-row-"
);
keyed!(
    /// One account row's state chip; the id is the same as the row's.
    AccountChipKey,
    "account-chip-"
);
keyed!(
    /// One account row's per-state action button.
    AccountActionKey,
    "account-action-"
);
keyed!(
    /// One account row's settings gear.
    AccountGearKey,
    "account-gear-"
);
keyed!(
    /// "Add account" at the foot of the accounts list.
    AccountAddKey,
    "account-add"
);
keyed!(
    /// The add-account / sign-in sheet (a layer above the accounts surface).
    WizardKey,
    "wizard"
);
keyed!(
    /// The wizard card.
    WizardCardKey,
    "wizard-card"
);
keyed!(
    /// The wizard body for one screen of the flow; the id is the sequence
    /// number, so a step change mounts a new key and the step slides.
    WizardStepKey,
    "wizard-step-"
);
keyed!(
    /// The wizard header's back chevron.
    WizardBackKey,
    "wizard-back"
);
keyed!(
    /// The wizard header's close button.
    WizardCloseKey,
    "wizard-close"
);
keyed!(
    /// A wizard network row; the id is the network key.
    WizardNetworkKey,
    "wizard-network-"
);
keyed!(
    /// A wizard flow-choice card; the id is the flow id.
    WizardFlowKey,
    "wizard-flow-"
);
keyed!(
    /// A wizard form field; the id is the bridge field id.
    WizardFieldKey,
    "wizard-field-"
);
keyed!(
    /// A wizard step's primary button (Continue / Done).
    WizardPrimaryKey,
    "wizard-primary"
);
keyed!(
    /// A wizard step's cancel button.
    WizardCancelKey,
    "wizard-cancel"
);
keyed!(
    /// The QR / pairing-code waiting panel.
    WizardWaitKey,
    "wizard-wait"
);
keyed!(
    /// The bounded "waiting for your phone" pulse dot.
    WizardPulseKey,
    "wizard-pulse"
);
keyed!(
    /// The timeline's scrollbar gutter (the drag target).
    ScrollTrackKey,
    "timeline-track"
);
keyed!(
    /// The scrollbar's thumb (bound to a live rect, so it never re-runs the view).
    ScrollThumbKey,
    "timeline-thumb"
);
keyed!(
    /// A reply quote in a bubble; the id is the *replying* message's id.
    ReplyQuoteKey,
    "reply-"
);
keyed!(
    /// A link-preview card; the id is the message id.
    LinkCardKey,
    "link-"
);
keyed!(
    /// A reaction pill; the id is `{message id}-{emoji}`.
    ReactionPillKey,
    "reaction-"
);
keyed!(
    /// The reaction overflow chip (`+N`); the id is the message id.
    ReactionMoreKey,
    "reaction-more-"
);
keyed!(
    /// A message's delivery ticks; the id is the message id.
    TicksKey,
    "ticks-"
);
keyed!(
    /// A media tile (photo, video poster, gallery cell); the id is
    /// `{message id}-{tile index}`.
    MediaKey,
    "media-"
);
keyed!(
    /// A voice note's waveform; the id is the message id.
    VoiceWaveKey,
    "wave-"
);
keyed!(
    /// A message's hover action bar; the id is the message id.
    MsgActionsKey,
    "msg-actions-"
);
keyed!(
    /// One button of a message's hover bar; the id is `{message id}-{action}`
    /// (`react`, `reply`, `edit`, `delete`).
    MsgActionKey,
    "msg-action-"
);

keyed!(
    /// The keyboard shortcut sheet (a layer above the shell).
    HelpKey,
    "help"
);
keyed!(
    /// The shortcut sheet's close button.
    HelpCloseKey,
    "help-close"
);
keyed!(
    /// One shortcut row; the id is `<group>-<index>`.
    HelpRowKey,
    "help-row-"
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
