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
    /// The compact layout's page host (`inbox` or `chat`); the page's key
    /// changes when the reader moves between them, so the new one enters and the
    /// old one exits through the page transition.
    CompactPageKey,
    "compact-page-"
);
keyed!(
    /// The compact chat header's back button.
    CompactBackKey,
    "compact-back"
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
    /// The conversation's "viewing an old message" banner (a live context
    /// window opened from a search hit).
    ContextBannerKey,
    "context-banner"
);
keyed!(
    /// The context banner's "Back to latest" button.
    BackToLatestKey,
    "context-back"
);
keyed!(
    /// The context banner's "Newer messages" button (booplet-38b): page the
    /// focused window toward the live tail.
    ContextNewerKey,
    "context-newer"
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
    /// The Ctrl+K card itself (the layout test measures it against the window).
    SwitcherCardKey,
    "switcher-card"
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
    /// The new-chat dialog's backdrop (booplet-k6o).
    NewChatKey,
    "new-chat"
);
keyed!(
    /// The new-chat dialog's card.
    NewChatCardKey,
    "new-chat-card"
);
keyed!(
    /// The new-chat dialog's search field.
    NewChatInputKey,
    "new-chat-input"
);
keyed!(
    /// A new-chat contact row; the id is the contact id (or `lookup`).
    NewChatRowKey,
    "new-chat-row-"
);
keyed!(
    /// A new-chat network chip; the id is the network id.
    NewChatNetworkKey,
    "new-chat-net-"
);
keyed!(
    /// A new-chat contact's fetched bridge picture; the id is the contact id.
    /// Mounted only when the texture has decoded, so its presence is the
    /// difference between a photo and the initials fallback (booplet-ta9).
    NewChatAvatarKey,
    "new-chat-avatar-"
);
keyed!(
    /// The forward picker's backdrop (booplet-njt).
    ForwardPickerKey,
    "forward"
);
keyed!(
    /// The forward picker's card.
    ForwardPickerCardKey,
    "forward-card"
);
keyed!(
    /// The forward picker's chat-name filter.
    ForwardInputKey,
    "forward-input"
);
keyed!(
    /// A forward target row; the id is the chat id.
    ForwardRowKey,
    "forward-row-"
);
keyed!(
    /// A forward target's check box; the id is the chat id.
    ForwardCheckKey,
    "forward-check-"
);
keyed!(
    /// The forward picker's "Send to N" button (booplet-njt.1).
    ForwardSendKey,
    "forward-send"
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
    /// The live texture inside a bubble. It mounts when the bytes arrive (the
    /// placeholder it replaces has no key), so the picture fades in rather than
    /// popping over an already-laid-out row.
    BubbleImageKey,
    "bubble-photo-"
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
    /// The inbox row's context menu (Menu / Shift+F10 on a row or the list).
    RowMenuKey,
    "row-menu"
);
keyed!(
    /// One item of the inbox row's context menu; the id is
    /// `<chat-id>-<item>` (`open`, `archive`, `pin`, `mute`, `unread`).
    RowMenuItemKey,
    "row-menu-item-"
);
keyed!(
    /// The inbox header's search row (the keyboard and pointer path into the
    /// quick switcher, beside the header's three icon buttons).
    SearchOrJumpKey,
    "inbox-search-row"
);
keyed!(
    /// The composer's send button: a Tab stop, so a keyboard user can send
    /// without the field's Return.
    SendButtonKey,
    "composer-send"
);
keyed!(
    /// The inbox header's search control (the rail's search went here when the
    /// rail was removed).
    InboxSearchKey,
    "inbox-search"
);
keyed!(
    /// The inbox header's new-chat control.
    InboxNewChatKey,
    "inbox-new-chat"
);
keyed!(
    /// The inbox header's settings gear (the rail's gear went here).
    InboxSettingsKey,
    "inbox-settings"
);
keyed!(
    /// The inbox header's unread badge: the unread total for the current filter
    /// (the rail's Inbox/Archive badge totals, contextualised).
    InboxUnreadKey,
    "inbox-unread"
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
    /// The emoji picker's outside-click scrim (closes the picker).
    PickerScrimKey,
    "picker-scrim"
);
keyed!(
    /// The ring around the picker's active cell.
    PickerRingKey,
    "picker-ring"
);
keyed!(
    /// The attachments menu's outside-click scrim (closes the menu).
    AttachScrimKey,
    "attach-scrim"
);
keyed!(
    /// One completion row; the id is the row index.
    CompletionRowKey,
    "emoji-completion-row-"
);
keyed!(
    /// The `@` mention popup, placed above the caret.
    MentionKey,
    "mention-completion"
);
keyed!(
    /// One mention row; the id is the row index.
    MentionRowKey,
    "mention-completion-row-"
);
keyed!(
    /// One inbox row's fetched room photo; the id is the chat id.
    ChatAvatarKey,
    "chat-avatar-"
);
keyed!(
    /// The open chat's fetched room photo in the chat header; the id is the
    /// chat id. It shares the inbox's texture key but is a distinct element.
    ChatHeaderAvatarKey,
    "chat-avatar-"
);
keyed!(
    /// The conversation header's search control (Ctrl+K from anywhere).
    ChatSearchKey,
    "chat-search"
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
    /// The composer's "Drop to attach" hint while a file is over it.
    ComposerDropHintKey,
    "composer-drop-hint"
);
keyed!(
    /// The staged attachment's 44×32 thumbnail (picked image or kind glyph).
    StagedThumbKey,
    "staged-thumb"
);
keyed!(
    /// The staged attachment's kind and size line.
    StagedSizeKey,
    "staged-size"
);
keyed!(
    /// A sending attachment's determinate upload ring.
    UploadRingKey,
    "upload-ring"
);
keyed!(
    /// One dot of the upload ring; the id is the dot index.
    UploadRingDotKey,
    "upload-ring-dot-"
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
    /// The clock in a bubble's trailing meta; the id is the message id. It has no
    /// entrance of its own: a clock changes on the minute, not on a tick.
    MetaTimeKey,
    "meta-time-"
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

// -- P5: settings -----------------------------------------------------------

keyed!(
    /// The settings surface (a layer above the shell, below the accounts surface).
    SettingsKey,
    "settings"
);
keyed!(
    /// The settings card.
    SettingsCardKey,
    "settings-card"
);
keyed!(
    /// The settings surface's close button.
    SettingsCloseKey,
    "settings-close"
);
keyed!(
    /// One section in the nav; the id is `Section::id()`.
    SettingsNavKey,
    "settings-nav-"
);
keyed!(
    /// One pane of the surface; the id is `Section::id()`, so a section change is
    /// a real mount/unmount and the pane can slide.
    SettingsPaneKey,
    "settings-pane-"
);
keyed!(
    /// One option of a segmented choice; the id is `<choice>-<value>`.
    SettingsChoiceKey,
    "settings-choice-"
);
keyed!(
    /// One accent swatch; the id is the slot index.
    SettingsAccentKey,
    "settings-accent-"
);
keyed!(
    /// One switch row; the id is `Pref::id()` or `<account id>/<switch>`.
    SettingsToggleKey,
    "settings-toggle-"
);
keyed!(
    /// One account row in the Accounts section; the id is the account row id.
    SettingsAccountRowKey,
    "settings-account-"
);
keyed!(
    /// One account row's remove button; the id is the account row id.
    SettingsDeleteKey,
    "settings-delete-"
);
keyed!(
    /// The inline confirm's Remove button; the id is the account row id.
    SettingsConfirmKey,
    "settings-confirm-"
);
keyed!(
    /// The inline confirm's Cancel button; the id is the account row id.
    SettingsCancelDeleteKey,
    "settings-cancel-delete-"
);
keyed!(
    /// "Manage accounts…" in the Accounts section (opens P4's surface).
    SettingsManageKey,
    "settings-manage"
);
keyed!(
    /// "Reset settings" in the About pane.
    SettingsResetKey,
    "settings-reset"
);
keyed!(
    /// The About pane's update button: "Check now" or "Restart to update"
    /// (docs/research/auto-update.md). Mounted only where the build updates.
    SettingsUpdateKey,
    "settings-update"
);
keyed!(
    /// The inbox header's "Restart to update" pill, shown while a downloaded
    /// build waits.
    InboxUpdateKey,
    "inbox-update"
);
keyed!(
    /// One shortcut row's Change ("press a new chord") button; the id is the
    /// row's `ShortcutId` string (booplet-x0u.6).
    SettingsShortcutChangeKey,
    "settings-shortcut-change-"
);
keyed!(
    /// One shortcut row's Reset button; the id is the row's `ShortcutId` string.
    SettingsShortcutResetKey,
    "settings-shortcut-reset-"
);
keyed!(
    /// "Reset all shortcuts" in the Shortcuts pane.
    SettingsResetShortcutsKey,
    "settings-reset-shortcuts"
);
keyed!(
    /// One shortcut row on the Shortcuts pane; the id is the row's string.
    SettingsShortcutRowKey,
    "settings-shortcut-row-"
);
keyed!(
    /// The banner a recovered/migrated store raises.
    SettingsNoticeKey,
    "settings-notice"
);
keyed!(
    /// The banner's dismiss button.
    SettingsNoticeDismissKey,
    "settings-notice-dismiss"
);
keyed!(
    /// The footer's Done button.
    SettingsDoneKey,
    "settings-done"
);
keyed!(
    /// The appearance pane's live preview row.
    SettingsPreviewKey,
    "settings-preview"
);

keyed!(
    /// The chat info surface (docked at the trailing edge when wide, a sheet
    /// over the whole window when narrow).
    InfoPanelKey,
    "info"
);
keyed!(
    /// The chat info surface's close button.
    InfoCloseKey,
    "info-close"
);
keyed!(
    /// The small round "info" control over the conversation's top trailing
    /// corner: the surface's way in without a chord.
    InfoToggleKey,
    "info-toggle"
);
keyed!(
    /// The chat info surface's "find in conversation" action (the find bar has
    /// no chord of its own yet; P7 owns Ctrl+F).
    InfoFindKey,
    "info-find"
);
keyed!(
    /// The info panel's mute toggle.
    InfoMuteKey,
    "info-mute"
);
keyed!(
    /// The info panel's pin toggle.
    InfoPinKey,
    "info-pin"
);
keyed!(
    /// The info panel's archive/unarchive action.
    InfoArchiveKey,
    "info-archive"
);
keyed!(
    /// The info panel's leave-room action.
    InfoLeaveKey,
    "info-leave"
);
keyed!(
    /// The info panel's "reload history" action (booplet-wm1): clears this
    /// chat's local event cache and reseeds it. Local-only.
    InfoReloadKey,
    "info-reload"
);
keyed!(
    /// One participant row in the info panel; the id is the person's user id.
    InfoPersonKey,
    "info-person-"
);
keyed!(
    /// The info panel's virtualised participant list (a long roster).
    InfoPeopleKey,
    "info-people"
);
keyed!(
    /// One shared-media tile in the info panel; the id is the message id.
    InfoMediaKey,
    "info-media-"
);
keyed!(
    /// The shared-media grid's "Load more" row (one more bounded history pass).
    InfoMediaMoreKey,
    "info-media-more"
);
keyed!(
    /// The info panel's read-only badge (live builds).
    InfoBadgeKey,
    "info-badge"
);
keyed!(
    /// The in-chat find bar card.
    FindBarKey,
    "find"
);
keyed!(
    /// The find bar's query field.
    FindInputKey,
    "find-input"
);
keyed!(
    /// The find bar's "3 of 12" readout.
    FindCountKey,
    "find-count"
);
keyed!(
    /// The find bar's previous-hit button.
    FindPrevKey,
    "find-prev"
);
keyed!(
    /// The find bar's next-hit button.
    FindNextKey,
    "find-next"
);
keyed!(
    /// The find bar's close button.
    FindCloseKey,
    "find-close"
);
keyed!(
    /// The find bar's empty state ("No matches in this conversation").
    FindEmptyKey,
    "find-empty"
);
keyed!(
    /// The find bar's "search all chats" button (switches to the global layer).
    FindAllKey,
    "find-all"
);
keyed!(
    /// One hit row in the find bar; the id is the message id, so a hit keeps its
    /// element when a page of history is prepended.
    FindHitKey,
    "find-hit-"
);
keyed!(
    /// The find bar's "+ N more in this conversation" line (the matches the card
    /// does not list).
    FindMoreKey,
    "find-more"
);
keyed!(
    /// The find bar's progress line for the full-history walk.
    FindProgressKey,
    "find-progress"
);
keyed!(
    /// The find bar's Stop button for a running full-history walk.
    FindStopKey,
    "find-stop"
);
keyed!(
    /// The painted mark over the first range of the *current* hit. Rune's
    /// `TextHighlight` can carry a key, which puts it in the element list: that is
    /// how `tests/search.rs` proves a highlight is drawn, and where.
    FindMarkKey,
    "find-mark"
);
keyed!(
    /// The global search layer.
    SearchKey,
    "search"
);
keyed!(
    /// The global search query field.
    SearchInputKey,
    "search-input"
);
keyed!(
    /// One global result row; the id is `chat-<chat id>` or `msg-<message id>`.
    SearchRowKey,
    "search-row-"
);
keyed!(
    /// One scope chip (All / Chats / Messages); the id is the scope's name.
    SearchScopeKey,
    "search-scope-"
);
keyed!(
    /// One filter chip (network / DMs / groups / time); the id names the filter.
    SearchFilterKey,
    "search-filter-"
);
keyed!(
    /// The global search layer's close button.
    SearchCloseKey,
    "search-close"
);
keyed!(
    /// The global search layer's empty state.
    SearchEmptyKey,
    "search-empty"
);

// -- P6: the media viewer, voice notes and video ------------------------------

keyed!(
    /// The lightbox's close control.
    MediaCloseKey,
    "media-close"
);
keyed!(
    /// The lightbox's title line ("Photo · 2 of 5").
    MediaTitleKey,
    "media-title"
);
keyed!(
    /// The lightbox's picture stage: the area the picture centres in and the drag
    /// target for panning.
    MediaStageKey,
    "media-stage"
);
keyed!(
    /// The lightbox's previous-item arrow.
    MediaPrevKey,
    "media-prev"
);
keyed!(
    /// The lightbox's next-item arrow.
    MediaNextKey,
    "media-next"
);
keyed!(
    /// The lightbox's zoom-out control.
    MediaZoomOutKey,
    "media-zoom-out"
);
keyed!(
    /// The lightbox's zoom-in control.
    MediaZoomInKey,
    "media-zoom-in"
);
keyed!(
    /// The lightbox's zoom readout; pressing it returns to fit.
    MediaFitKey,
    "media-fit"
);
keyed!(
    /// The lightbox's save-to-Downloads control.
    MediaSaveKey,
    "media-save"
);
keyed!(
    /// The zoom readout inside the fit button ("Fit", "150%").
    MediaZoomLabelKey,
    "media-zoom-label"
);
keyed!(
    /// The video fallback card's own save button.
    MediaPanelSaveKey,
    "media-panel-save"
);
keyed!(
    /// The video transport's play/pause control.
    MediaVideoPlayKey,
    "media-video-play"
);
keyed!(
    /// The video panel's "Open in player" handoff.
    MediaOpenKey,
    "media-open"
);
keyed!(
    /// The video transport's seek bar.
    MediaSeekKey,
    "media-seek"
);
keyed!(
    /// The gallery filmstrip under the picture.
    MediaFilmKey,
    "media-film"
);
keyed!(
    /// One filmstrip thumbnail; the id is the message id.
    MediaThumbKey,
    "media-thumb-"
);
keyed!(
    /// The real texture inside a filmstrip thumbnail, keyed like its cell. It
    /// mounts when the pixels arrive so the strip fades from the blurhash.
    MediaThumbImageKey,
    "film-photo-"
);
keyed!(
    /// A voice note's play/pause control; the id is the message id.
    VoicePlayKey,
    "voice-play-"
);
keyed!(
    /// A voice note's position label; the id is the message id.
    VoiceTimeKey,
    "voice-time-"
);
keyed!(
    /// One message bubble (the drawn rounded body, not its row); the id is the
    /// message id. The context menu and reaction picker anchor to it.
    MessageBubbleKey,
    "bubble-"
);
keyed!(
    /// A message's context menu (right-click, long-press, the Menu key).
    MessageMenuKey,
    "message-menu"
);
keyed!(
    /// One context-menu item; the id is `<message id>-<action>`.
    MessageMenuItemKey,
    "message-menu-item-"
);
keyed!(
    /// The click-away scrim behind a message's context menu.
    MessageMenuScrimKey,
    "message-menu-scrim"
);
keyed!(
    /// The click-away scrim behind the reaction picker.
    ReactionPickerScrimKey,
    "reaction-picker-scrim"
);
keyed!(
    /// The reaction picker anchored to a bubble.
    ReactionPickerKey,
    "reaction-picker"
);
keyed!(
    /// One reaction-picker emoji; the id is `<message id>-<emoji>`.
    ReactionPickerCellKey,
    "reaction-picker-cell-"
);
keyed!(
    /// The "who reacted" popover above a reaction chip.
    ReactorsKey,
    "reactors"
);
keyed!(
    /// One person in the "who reacted" list.
    ReactorRowKey,
    "reactor-row-"
);
keyed!(
    /// The message source sheet.
    SourceSheetKey,
    "source-sheet"
);
keyed!(
    /// The source sheet's JSON body.
    SourceTextKey,
    "source-text"
);
keyed!(
    /// The source sheet's close button.
    SourceCloseKey,
    "source-close"
);
keyed!(
    /// The received typing indicator under the timeline.
    TypingKey,
    "typing-indicator"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_prefixed_and_stable() {
        assert_eq!(SidebarKey::raw().as_str(), "sidebar");
        assert_eq!(ChatRowKey::new("chat-0001").as_str(), "chat-row-chat-0001");
        assert_eq!(String::from(ComposerKey::raw()), "composer");
        assert_eq!(CompactPageKey::new("chat").as_str(), "compact-page-chat");
        assert_eq!(CompactBackKey::raw().as_str(), "compact-back");
    }
}
