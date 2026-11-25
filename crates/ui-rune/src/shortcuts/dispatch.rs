//! Resolve a key event to an [`Action`] and apply it (booplet-8zm).
//!
//! The action table is [`ROWS`] with the user's [`Keymap`] overlaid. Applying an
//! action mutates `AppState` only through [`AppMsg`] (or a `Tx` scroll/quit
//! request), so the table itself has no side effects.

use rune::{KeyEvent, KeyPlatform, Tx};

use super::layers::{applies, blocking_layer};
use super::*;
use crate::app::{AppMsg, AppState};

/// The action `e` asks for in `s`, resolved with `platform`'s modifier conventions
/// (the running platform in the app; both in the tests).
///
/// `None` means the app leaves the key alone — the message field's own chords, and
/// Escape with nothing open.
pub fn action_for_on(e: &KeyEvent, s: &AppState, platform: KeyPlatform) -> Option<Action> {
    // The table, with the user's remaps overlaid: a remapped chord is the only
    // one that row listens for (booplet-x0u.6).
    for row in ROWS {
        if !applies(row.when, s) {
            continue;
        }
        // While a layer owns the keyboard, ⌘↑/⌘↓ must not switch the chat behind it.
        if blocking_layer(s)
            && matches!(
                row.action,
                Action::Cycle(_)
                    | Action::Recent(_)
                    | Action::Unread(_)
                    | Action::ChatAt(_)
                    | Action::ArchiveCurrent
                    | Action::ArchiveAllRead
                    | Action::JumpUnread
                    | Action::MarkUnreadCurrent
                    | Action::SelectMessage(_)
                    | Action::MessageActions
                    | Action::ReplyLast
                    | Action::CopySelected
                    | Action::OpenSelectedMedia
                    | Action::SaveSelected
                    | Action::OpenSelectedLink
                    | Action::ToggleArchiveSpace
                    | Action::FocusInbox
                    | Action::CompactBack
            )
        {
            continue;
        }
        if s.settings
            .shortcuts
            .keys(row)
            .is_some_and(|keys| keys.matches_on(e, platform))
        {
            return Some(row.action);
        }
    }
    None
}

/// [`action_for_on`] for the running platform.
pub fn action_for(e: &KeyEvent, s: &AppState) -> Option<Action> {
    action_for_on(e, s, KeyPlatform::current())
}

/// Claim a key event for the app. `false` leaves it to the focused editor (or to
/// Rune's own navigation), which is what keeps Ctrl+Z and Shift+Enter the field's.
pub fn dispatch(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    match action_for(e, s) {
        Some(action) => apply(s, action, tx),
        None => false,
    }
}

/// The seam for a text field: chords the app must win even while the editor has
/// focus. Rune routes a focused field's keys to the editor before `on_key`, and a
/// multi-line editor takes ⌘↑/⌘↓ (line start/end) and ⌥↑/⌥↓ (line up/down) for
/// itself. `composer::input_key` calls this first and returns its answer, so the
/// table — not the editor — decides those chords. It is [`dispatch`] because the
/// field's own rows ([`When::Field`]) already resolve to `None`: Ctrl+Z/A/C/V,
/// Shift+Enter, Tab and typing return `false` and stay in the draft.
pub fn on_input_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    dispatch(s, e, tx)
}

/// Apply an action. Returns whether it did anything (Escape with nothing to close,
/// or a jump past the end of the list, changes nothing and returns false so the key
/// stays unclaimed).
pub fn apply(s: &mut AppState, action: Action, tx: &mut Tx) -> bool {
    match action {
        Action::Switch => {
            if s.switcher_open {
                s.update(AppMsg::CloseSwitcher, tx);
            } else {
                s.update(AppMsg::OpenSwitcher, tx);
            }
            true
        }
        Action::FindInChat => {
            // ⌘F always means "the bar in this conversation", even when the
            // global layer is up: that layer's own "This chat" is the inverse.
            s.update(
                AppMsg::Search(crate::search_state::SearchMsg::FindInChat),
                tx,
            );
            true
        }
        Action::GlobalSearch => {
            s.update(AppMsg::Search(crate::search_state::SearchMsg::Open), tx);
            true
        }
        Action::Help => {
            let open = !s.help;
            s.update(AppMsg::Help(open), tx);
            true
        }
        Action::Cycle(step) => {
            s.update(AppMsg::Cycle(step), tx);
            true
        }
        Action::Recent(step) => {
            s.update(AppMsg::CycleRecent(step), tx);
            true
        }
        Action::Unread(step) => {
            s.update(AppMsg::CycleUnread(step), tx);
            true
        }
        Action::ChatAt(n) => {
            let id = s.visible_ids().get(n.saturating_sub(1)).cloned();
            match id {
                Some(id) => {
                    s.update(AppMsg::Select(id), tx);
                    true
                }
                // Fewer chats than that number: the key says nothing.
                None => false,
            }
        }
        Action::ArchiveCurrent => {
            if s.selected_chat().is_none() {
                return false;
            }
            s.update(AppMsg::ArchiveCurrent, tx);
            true
        }
        Action::ArchiveAllRead => {
            s.update(AppMsg::ArchiveAllRead, tx);
            true
        }
        Action::JumpUnread => {
            s.update(AppMsg::JumpUnread, tx);
            true
        }
        Action::MarkUnreadCurrent => {
            if s.selected_chat().is_none() {
                return false;
            }
            s.update(AppMsg::MarkUnreadCurrent, tx);
            true
        }
        Action::ToggleArchiveSpace => {
            s.update(AppMsg::ToggleArchiveSpace, tx);
            true
        }
        Action::FocusInbox => {
            s.update(AppMsg::FocusInbox, tx);
            true
        }
        Action::CompactBack => {
            if !s.compact_back_available() {
                return false;
            }
            s.update(AppMsg::CompactBack, tx);
            true
        }
        Action::ToggleTheme => {
            use crate::settings::Appearance;
            let next = if s.settings.appearance == Appearance::Dark {
                Appearance::Light
            } else {
                Appearance::Dark
            };
            s.update(
                AppMsg::Settings(crate::settings::SettingsMsg::Appearance(next)),
                tx,
            );
            true
        }
        Action::Settings => {
            // The settings surface owns the account list now; P4's accounts
            // surface is its Accounts section (one screen deeper). Ctrl+, goes
            // here and nowhere else, so the binding and the help row agree.
            s.update(AppMsg::Settings(crate::settings::SettingsMsg::Open), tx);
            true
        }
        Action::CloseWindow => {
            tx.close_window();
            true
        }
        Action::Quit => {
            tx.quit();
            true
        }
        Action::SwitcherMove(step) => {
            s.update(AppMsg::SwitcherMove(step), tx);
            true
        }
        Action::SwitcherAccept => {
            s.update(AppMsg::SwitcherAccept, tx);
            true
        }
        Action::NewChatMove(step) => {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Move(step)), tx);
            true
        }
        Action::NewChatAccept => {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Accept), tx);
            true
        }
        Action::ForwardMove(step) => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::Move(step)), tx);
            true
        }
        Action::ForwardAccept => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::Accept), tx);
            true
        }
        Action::ForwardAcceptAll => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::AcceptAll), tx);
            true
        }
        Action::CloseLayer => close_layer(s, tx),
        Action::MessageMenu => {
            let id = s
                .actions_msg
                .clone()
                .or_else(|| s.timeline.last().map(|m| m.id.clone()));
            match id {
                Some(id) => {
                    s.update(AppMsg::MessageMenu(Some(id)), tx);
                    true
                }
                None => false,
            }
        }
        Action::SelectMessage(step) => {
            s.update(AppMsg::SelectMessage(step), tx);
            true
        }
        Action::MessageActions => {
            s.update(AppMsg::MessageActions, tx);
            true
        }
        Action::ReplyLast => {
            s.update(AppMsg::ReplyLast, tx);
            true
        }
        Action::CopySelected => {
            s.update(AppMsg::CopySelected, tx);
            true
        }
        Action::OpenSelectedMedia => {
            s.update(AppMsg::OpenSelectedMedia, tx);
            true
        }
        Action::SaveSelected => {
            s.update(AppMsg::SaveSelected, tx);
            true
        }
        Action::OpenSelectedLink => {
            s.update(AppMsg::OpenSelectedLink, tx);
            true
        }
        Action::Newer => {
            // Only a live context window has a forward page; everywhere else
            // the key says nothing and stays unclaimed.
            if s.context_hit.is_none() {
                return false;
            }
            s.update(AppMsg::LoadNewer, tx);
            true
        }
        Action::PageUp => {
            tx.scroll_page(crate::keys::TimelineKey::new(&s.selected).as_str(), -1);
            true
        }
        Action::PageDown => {
            tx.scroll_page(crate::keys::TimelineKey::new(&s.selected).as_str(), 1);
            true
        }
        Action::Top => {
            tx.scroll_to_y(crate::keys::TimelineKey::new(&s.selected).as_str(), 0.0);
            true
        }
        Action::Bottom => {
            tx.scroll_to_bottom(crate::keys::TimelineKey::new(&s.selected).as_str());
            true
        }
        Action::Field => false,
    }
}

/// Escape, one layer per press, topmost first. [`layers`] is the order; this
/// function is the only place that knows what closing each one means. Each arm
/// mutates state the view mounts, so a press can never close two things — the
/// GTK probe's P1-1/P2-2 bug was Escape reaching the window behind the wizard.
fn close_layer(s: &mut AppState, tx: &mut Tx) -> bool {
    match top_layer(s) {
        None => false,
        Some(Layer::CompactChat) => {
            s.update(AppMsg::CompactBack, tx);
            true
        }
        Some(Layer::Context) => {
            s.update(AppMsg::BackToLatest, tx);
            true
        }
        Some(Layer::ComposerMode) => {
            s.update(AppMsg::CancelMode, tx);
            true
        }
        Some(Layer::Completion) => {
            s.update(AppMsg::CompletionClose, tx);
            true
        }
        Some(Layer::Mention) => {
            s.update(AppMsg::MentionClose, tx);
            true
        }
        Some(Layer::AttachMenu) => {
            // The message the field itself uses, so the menu dismisses one way.
            s.update(AppMsg::ToggleAttach, tx);
            true
        }
        Some(Layer::Picker) => {
            s.update(AppMsg::PickerClose, tx);
            true
        }
        Some(Layer::MessageMenu) => {
            s.update(AppMsg::MessageMenu(None), tx);
            true
        }
        Some(Layer::RowMenu) => {
            s.update(AppMsg::RowMenu(None), tx);
            true
        }
        Some(Layer::ReactionPicker) => {
            s.update(AppMsg::ReactionPicker(None), tx);
            true
        }
        Some(Layer::Reactors) => {
            s.update(AppMsg::CloseReactors, tx);
            true
        }
        Some(Layer::Find) | Some(Layer::GlobalSearch) => {
            s.update(AppMsg::Search(crate::search_state::SearchMsg::Close), tx);
            true
        }
        Some(Layer::Info) => {
            s.update(AppMsg::Info(crate::info_panel::InfoMsg::Close), tx);
            true
        }
        Some(Layer::Switcher) => {
            s.update(AppMsg::CloseSwitcher, tx);
            true
        }
        Some(Layer::NewChat) => {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Close), tx);
            true
        }
        Some(Layer::Forward) => {
            s.update(AppMsg::Forward(crate::forward::ForwardMsg::Close), tx);
            true
        }
        Some(Layer::Lightbox) => {
            s.update(AppMsg::CloseLightbox, tx);
            true
        }
        Some(Layer::Settings) => {
            // `SettingsMsg::Close` also clears an armed delete, which a bare
            // `open = false` would leave behind for the next visit.
            s.update(AppMsg::Settings(crate::settings::SettingsMsg::Close), tx);
            true
        }
        Some(Layer::Wizard) => {
            s.update(AppMsg::Wizard(crate::wizard::WizardMsg::Escape), tx);
            true
        }
        Some(Layer::Source) => {
            s.update(AppMsg::ShowSource(None), tx);
            true
        }
        Some(Layer::Help) => {
            s.update(AppMsg::Help(false), tx);
            true
        }
    }
}
