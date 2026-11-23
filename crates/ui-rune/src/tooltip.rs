//! Tooltips for icon-only action controls.
//!
//! Rune already owns the hard half ([`El::help`]): a tooltip shown after the
//! pointer rests on the element, next to it and flipped/clamped inside the
//! window, hidden by a press, a scroll, a key or leaving, painted over the view
//! without ever taking focus or input, and scheduled on the frame clock (a
//! `wake_at` while it waits, then nothing at rest). This module is the app's one
//! way to ask for one, so every call site names its action once:
//!
//! * [`Tip::tip`] sets the element's accessible name **and** its tooltip to the
//!   same text. Keyboard and assistive-technology labels ([booplet-x0u]) read the
//!   name; a pointer reads the tooltip. They cannot drift.
//! * [`Tip::tip_with`] keeps a longer description for the tooltip when the
//!   accessible name is deliberately shorter.
//! * [`Tip::tip_blocked`] adds the reason a disabled control cannot act, the
//!   text `booplet-bt5` already puts in the element label.
//!
//! Do not call `El::help` directly in view code: the shared label and the
//! themed look live here. The delay is [`HOVER_DELAY`] (Rune's default is the
//! same half second); [`install`] also makes the tooltip use the app palette.
//!
//! The tooltip is deliberately not a widget: there is no tooltip state in
//! [`AppState`] and no `AppMsg` for it. Rune's runtime owns the timer, placement
//! and dismissal, so a tooltip costs no redraws beyond its own open and close.

use rune::{Cx, El, HelpLook, TextStyle};

use crate::app::AppState;
use crate::theme::Skin;

/// Seconds the pointer rests on a control before its tooltip appears.
pub const HOVER_DELAY: f64 = 0.5;

/// Seconds after one tooltip hides in which the next shows at once, so moving
/// along a row of icon buttons does not re-wait on every one.
pub const SKIP_DELAY: f64 = 0.35;

/// [`Tip::tip`] and friends: one label for the accessible name and the tooltip.
pub trait Tip: Sized {
    /// Name this control and show the same text in its tooltip.
    ///
    /// Use it on icon-only controls; a control whose visible text already says
    /// what it does needs no tooltip.
    fn tip(self, label: impl Into<String>) -> Self;

    /// Keep a short accessible name and a longer tooltip description.
    fn tip_with(self, label: impl Into<String>, help: impl Into<String>) -> Self;

    /// Name an action, appending the reason it is disabled when there is one.
    fn tip_blocked(self, label: &str, reason: Option<&str>) -> Self;

    /// Mark this as an action control (role `button`) so keyboard focus can
    /// reach it: under `Cx::web_focus` a pressable element is a Tab stop only
    /// when its role is a real control, and an icon button built from `el()`
    /// defaults to `group`. Space and Return press it, and the focus ring is
    /// the one `view::view` sets from the palette.
    fn button(self) -> Self;
}

impl Tip for El {
    fn tip(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        self.set_label(label.clone());
        self.set_help(label);
        self
    }

    fn tip_with(mut self, label: impl Into<String>, help: impl Into<String>) -> Self {
        self.set_label(label);
        self.set_help(help);
        self
    }

    fn tip_blocked(mut self, label: &str, reason: Option<&str>) -> Self {
        let text = blocked_label(label, reason);
        self.set_label(text.clone());
        self.set_help(text);
        self
    }

    fn button(mut self) -> Self {
        self.set_role("button");
        self
    }
}

/// The one rule for a disabled control's text: its action, an em dash, the
/// reason. The element label and the tooltip both use this.
pub fn blocked_label(label: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{label} — {reason}"),
        None => label.to_string(),
    }
}

/// Set the app's tooltip look for this frame. [`crate::view::view`] calls it
/// before building the tree; the palette follows the current theme.
pub fn install(cx: &mut Cx<AppState>, sk: &Skin) {
    cx.help_look(
        HelpLook::system(sk.dark)
            .fill(sk.card)
            .ink(sk.text)
            .ring(1.0, sk.border)
            .radius(6.0)
            .padding(8.0, 5.0)
            .font(TextStyle::new(12.0, 450.0).lh(16.0))
            .gap(6.0)
            .margin(6.0)
            .delay(HOVER_DELAY)
            .skip_delay(SKIP_DELAY)
            .fade(0.08, 0.06, 0.96),
    );
}

#[cfg(test)]
mod tests {
    use super::blocked_label;

    #[test]
    fn a_disabled_label_carries_its_reason() {
        assert_eq!(blocked_label("Reply", None), "Reply");
        assert_eq!(
            blocked_label("Reply", Some("Replies are not supported in this chat")),
            "Reply — Replies are not supported in this chat"
        );
    }
}
