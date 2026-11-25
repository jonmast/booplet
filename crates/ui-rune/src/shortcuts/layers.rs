//! The Escape layer stack (booplet-8zm).
//!
//! [`layers`] lists every open layer bottom to top; [`top_layer`] alone decides
//! what Escape closes, so one press pops exactly one layer.

use super::*;
use crate::app::AppState;

/// One dismissible layer, in paint order: the last entry of [`layers`] is the
/// topmost, so Escape pops exactly that one. The order mirrors the order the
/// root view mounts its overlays ([`crate::view::view`]); a new overlay belongs in
/// both places, or the key would close something the eye cannot see.
///
/// P6's lightbox is a layer of its own ([`Layer::Lightbox`]): the overlay's own
/// key handler closes it while it has focus, and this table is the fallback that
/// makes Escape work from anywhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// The compact layout's chat page covering the inbox (Alt+Left/Escape go
    /// back). Bottom of the stack: a sheet or the composer's reply bar closes
    /// first, exactly as it would over the wide shell.
    CompactChat,
    /// A live search context window (booplet-38b): the SDK's `/context` view
    /// around a months-old hit, read-only. Escape returns to the live tail
    /// ([`crate::app::AppMsg::BackToLatest`]), and like the compact chat page it
    /// is the conversation rather than an overlay, so it does not swallow the
    /// app's global chords.
    Context,
    /// Reply/edit mode (the composer's bar).
    ComposerMode,
    /// The `:shortcode:` completion popup.
    Completion,
    /// The `@` mention popup.
    Mention,
    /// The attachments menu.
    AttachMenu,
    /// The emoji picker.
    Picker,
    /// A message's context menu.
    MessageMenu,
    /// An inbox row's context menu (booplet-x0u).
    RowMenu,
    /// The reaction picker above a bubble.
    ReactionPicker,
    /// The "who reacted" list above a chip.
    Reactors,
    /// The in-chat find bar (P11).
    Find,
    /// The chat info panel or sheet (P11).
    Info,
    /// The global search layer (P11).
    GlobalSearch,
    /// The quick switcher.
    Switcher,
    /// The new-chat dialog (booplet-k6o).
    NewChat,
    /// The forward picker (booplet-njt).
    Forward,
    /// The lightbox (P6).
    Lightbox,
    /// The settings surface (P5).
    Settings,
    /// The accounts surface and its add-account sheet (P4).
    Wizard,
    /// The message source sheet, above every surface it can be opened from.
    Source,
    /// The keyboard shortcut sheet, which mounts above everything else.
    Help,
}

impl Layer {
    /// The layer's name, for tests and trace readers.
    pub fn name(self) -> &'static str {
        match self {
            Layer::CompactChat => "compact chat",
            Layer::Context => "search context window",
            Layer::ComposerMode => "reply/edit",
            Layer::Completion => "shortcode completion",
            Layer::Mention => "mention picker",
            Layer::AttachMenu => "attachments menu",
            Layer::Picker => "emoji picker",
            Layer::MessageMenu => "message menu",
            Layer::RowMenu => "chat menu",
            Layer::ReactionPicker => "reaction picker",
            Layer::Reactors => "who reacted",
            Layer::Find => "find bar",
            Layer::Info => "chat info",
            Layer::GlobalSearch => "global search",
            Layer::Switcher => "switcher",
            Layer::NewChat => "new chat",
            Layer::Forward => "forward",
            Layer::Lightbox => "lightbox",
            Layer::Settings => "settings",
            Layer::Wizard => "accounts/wizard",
            Layer::Source => "message source",
            Layer::Help => "shortcut sheet",
        }
    }
}

/// Every open layer, bottom to top: the stack the root view paints and Escape
/// pops. Exposed so a package that adds an overlay can assert its place in the
/// order (P6's lightbox is `Layer::Lightbox`) instead of growing a second list.
pub fn layers(s: &AppState) -> Vec<Layer> {
    let mut open = Vec::new();
    // Bottom to top, matching `view::view`'s mount order.
    if s.compact_back_available() {
        open.push(Layer::CompactChat);
    }
    // A live context window is the conversation itself, above the compact page
    // (Escape returns to the live tail first, then leaves the compact chat).
    if s.context_hit.is_some() {
        open.push(Layer::Context);
    }
    if s.mode.is_some() {
        open.push(Layer::ComposerMode);
    }
    if s.completion.open {
        open.push(Layer::Completion);
    }
    if s.mention.open {
        open.push(Layer::Mention);
    }
    if s.attach_menu {
        open.push(Layer::AttachMenu);
    }
    if s.picker.open {
        open.push(Layer::Picker);
    }
    if s.menus.message.is_some() {
        open.push(Layer::MessageMenu);
    }
    // A menu whose row left the list is not a layer: Escape must not stop on
    // something the view cannot mount.
    if s.row_menu
        .as_deref()
        .is_some_and(|id| s.chats.iter().any(|c| c.id == id))
    {
        open.push(Layer::RowMenu);
    }
    if s.menus.picker.is_some() {
        open.push(Layer::ReactionPicker);
    }
    if s.menus.reactors.is_some() {
        open.push(Layer::Reactors);
    }
    if s.search.find {
        open.push(Layer::Find);
    }
    if s.info_open {
        open.push(Layer::Info);
    }
    if s.search.open {
        open.push(Layer::GlobalSearch);
    }
    if s.switcher_open {
        open.push(Layer::Switcher);
    }
    if s.new_chat.open {
        open.push(Layer::NewChat);
    }
    if s.forward.open {
        open.push(Layer::Forward);
    }
    if s.lightbox.is_some() {
        open.push(Layer::Lightbox);
    }
    if s.settings.open {
        open.push(Layer::Settings);
    }
    if s.wizard.any_layer() {
        open.push(Layer::Wizard);
    }
    if s.menus.source.is_some() {
        open.push(Layer::Source);
    }
    if s.help {
        open.push(Layer::Help);
    }
    open
}

/// The topmost open layer, if any.
pub fn top_layer(s: &AppState) -> Option<Layer> {
    layers(s).last().copied()
}

/// Whether a layer is open: anything that owns Escape and the arrows.
pub fn layer_open(s: &AppState) -> bool {
    top_layer(s).is_some()
}

pub(super) fn applies(when: When, s: &AppState) -> bool {
    match when {
        When::Anywhere => true,
        When::Switcher => s.switcher_open,
        When::NewChat => s.new_chat.open,
        When::Forward => s.forward.open,
        When::Layer => layer_open(s),
        When::Timeline => !s.composer.focused && !blocking_layer(s),
        When::Field => false,
    }
}

/// Whether a layer above the compact page owns the keyboard. The compact chat
/// page is itself a layer (Escape/Alt+Left pop it), but it must not swallow the
/// app's global chords: archive, cycle and focus all work while reading a chat.
/// A live context window is the same kind of layer — the conversation, not a
/// modal — so its chords keep working too.
pub(super) fn blocking_layer(s: &AppState) -> bool {
    top_layer(s).is_some_and(|layer| !matches!(layer, Layer::CompactChat | Layer::Context))
}
