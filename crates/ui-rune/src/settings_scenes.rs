//! Settings scenes: one still per section, plus the states a screenshot has to
//! prove — a light palette on a dark window, the compact density, an armed
//! delete, and the recovered-store banner.
//!
//! They are state-only (`AppState::quiet`), so a golden never depends on a
//! timer. The motion scripts walk the same surfaces through real taps.

use crate::app::{AppMsg, AppState};
use crate::settings::{Appearance, Density, Notice, Section, SettingsMsg};

fn open(s: &mut AppState, section: Section) {
    s.quiet(AppMsg::Settings(SettingsMsg::Open));
    s.quiet(AppMsg::Settings(SettingsMsg::Section(section)));
}

pub fn appearance(s: &mut AppState) {
    open(s, Section::Appearance);
}

pub fn notifications(s: &mut AppState) {
    open(s, Section::Notifications);
}

pub fn accounts(s: &mut AppState) {
    open(s, Section::Accounts);
}

pub fn privacy(s: &mut AppState) {
    open(s, Section::Privacy);
}

pub fn about(s: &mut AppState) {
    open(s, Section::About);
}

/// The Appearance pane in a purple accent, so the swatch ring and the accent
/// tint are visible in a still instead of only the shipped blue.
pub fn accent(s: &mut AppState) {
    open(s, Section::Appearance);
    s.quiet(AppMsg::Settings(SettingsMsg::Accent(2)));
}

/// The light palette, chosen while the window itself reports dark: a `System`
/// default would be dark here, so the still proves the override.
pub fn light(s: &mut AppState) {
    open(s, Section::Appearance);
    s.quiet(AppMsg::Settings(SettingsMsg::Appearance(Appearance::Light)));
}

/// Compact density on the notifications pane, where the difference is a row
/// height rather than a control.
pub fn compact(s: &mut AppState) {
    open(s, Section::Notifications);
    s.quiet(AppMsg::Settings(SettingsMsg::Density(Density::Compact)));
}

/// The inline remove confirm, armed on the first account.
pub fn delete(s: &mut AppState) {
    open(s, Section::Accounts);
    let id = s
        .accounts
        .first()
        .map(crate::view::accounts::row_id)
        .unwrap_or_default();
    s.quiet(AppMsg::Settings(SettingsMsg::AskDelete(id)));
}

/// A store that had to be recovered: the banner, on the pane the user lands on.
pub fn notice(s: &mut AppState) {
    open(s, Section::Appearance);
    s.settings.notice = Some(Notice::Reset);
}

/// Settings opened over a compact window: the chip nav instead of the sidebar.
pub fn narrow(s: &mut AppState) {
    open(s, Section::Accounts);
}
