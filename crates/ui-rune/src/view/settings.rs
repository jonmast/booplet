//! The settings surface: appearance, notifications, accounts, privacy, about.
//!
//! It is one layer above the shell (`s.settings.open`), mounted *below* the
//! accounts surface: the Accounts section's "Manage accounts…" opens P4's full
//! surface on top, so Escape closes the topmost layer first and the tests drive
//! the same layering the wizard does.
//!
//! Three things are deliberate:
//!
//! * **Theme and accent changes crossfade.** The whole palette is read from
//!   [`Skin::themed`] every frame, and the app answers a theme message with
//!   `Tx::color_motion(settings::THEME_SPRING)`. `tests/settings.rs` proves the
//!   window is still animating for a third of a second while no rect moves, so
//!   this is a colour dissolve, not a snap.
//! * **Nothing about the window is stored.** The layout is the width, always;
//!   the appearance controls here only choose a palette.
//! * **Account deletion and per-account notification switches are mock-only.**
//!   The live account list is the server's bridge state; the read-only build
//!   refuses with a toast instead of pretending.

use booplet_ui_model::model::{Account, Network};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, oklch, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    SettingsAccentKey, SettingsAccountRowKey, SettingsCancelDeleteKey, SettingsCardKey,
    SettingsChoiceKey, SettingsCloseKey, SettingsConfirmKey, SettingsDeleteKey, SettingsDoneKey,
    SettingsKey, SettingsManageKey, SettingsNavKey, SettingsNoticeDismissKey, SettingsNoticeKey,
    SettingsPaneKey, SettingsPreviewKey, SettingsResetKey, SettingsResetShortcutsKey,
    SettingsShortcutChangeKey, SettingsShortcutResetKey, SettingsShortcutRowKey, SettingsToggleKey,
    SettingsUpdateKey,
};
use crate::motion;
use crate::settings::{
    ACCENTS, AccountSwitch, Appearance, Density, Notice, Pref, Section, SettingsMsg, accent_name,
};
use crate::shortcuts::{Group, ShortcutId, When};
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::view::accounts::{
    accent_button, dot, icon_button, icon_close, network_label, quiet_button, row_id, tone,
};
use crate::view::widgets::avatar;

const CARD_MIN_W: f32 = 340.0;
const CARD_MAX_W: f32 = 800.0;
const NAV_W: f32 = 168.0;
/// Below this card width the nav becomes a chip strip above the pane.
const SPLIT_AT: f32 = 640.0;

/// The whole layer: a dimmed backdrop and the settings card.
pub fn layer(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let cw = (w - 40.0).clamp(CARD_MIN_W.min(w - 24.0), CARD_MAX_W);
    let ch = (h - 56.0).clamp(360.0, 740.0).min(h - 24.0);
    el().key(SettingsKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.46 } else { 0.22 }))
        .backdrop_blur(8.0)
        .center()
        .transition(motion::overlay_fade())
        .modal_tx(true, |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Settings(SettingsMsg::Close), tx)
        })
        .child(card(s, sk, cw, ch))
}

fn card(s: &AppState, sk: &Skin, cw: f32, ch: f32) -> El {
    col()
        .key(SettingsCardKey::raw())
        .w(cw)
        .max_w(cw)
        .h(ch)
        .max_h(ch)
        .min_h(0.0)
        .radius(16.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(24.0, 64.0, Color::BLACK.alpha(0.5))
        .transition(motion::switcher_card())
        .child(header(s, sk, cw))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(body(s, sk, cw))
        .child(footer(s, sk))
}

fn header(s: &AppState, sk: &Skin, cw: f32) -> El {
    let summary = format!(
        "{} · {} accent · {}",
        s.settings.appearance.label(),
        accent_name(s.settings.accent),
        s.settings.density.label()
    );
    let store = match (s.settings.store_path(), s.settings.notice.as_ref()) {
        (_, Some(Notice::Newer { .. })) => "Not saved (newer file)",
        (Some(_), _) => "Saved on this device",
        (None, _) => "This session only",
    };
    let mut title = col()
        .gap(2.0)
        .grow(1.0)
        .min_w(0.0)
        .child(
            text("Settings")
                .font(TextStyle::new(17.0, 650.0))
                .color(sk.text),
        )
        .child(
            text(summary)
                .font(TextStyle::new(11.0, 400.0))
                .color(sk.faint)
                .truncate(),
        );
    if cw >= 480.0 {
        title = title.child(
            text(store)
                .font(TextStyle::new(10.0, 500.0))
                .color(sk.faint)
                .truncate(),
        );
    }
    row()
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .items_center()
        .child(title)
        .child(version_pill(s, sk))
        .child(
            icon_button(icon_close(sk.dim), "Close settings", sk)
                .key(SettingsCloseKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(SettingsMsg::Close), tx)
                }),
        )
}

fn version_pill(s: &AppState, sk: &Skin) -> El {
    #[cfg(not(feature = "live"))]
    let (label, name, help) = if !s.backend.is_live() {
        ("MOCK", "Mock build", "This build never opens a live login")
    } else if s.backend.can_send() {
        (
            "LIVE",
            "Live build",
            "The full client: messages, reactions, edits, receipts and inbox actions",
        )
    } else {
        (
            "READ-ONLY",
            "Read-only build",
            "This build never writes to the account",
        )
    };
    #[cfg(feature = "live")]
    let (label, name, help) = if s.backend.can_send() {
        (
            "LIVE",
            "Live build",
            "The full client: messages, reactions, edits, receipts and inbox actions",
        )
    } else {
        (
            "READ-ONLY",
            "Read-only build",
            "This build never writes to the account",
        )
    };
    el().h(22.0)
        .px(8.0)
        .radius(11.0)
        .fill(sk.hover)
        .center()
        .child(
            text(label)
                .font(TextStyle::new(9.5, 700.0))
                .color(sk.faint)
                .a11y_hidden(),
        )
        .tip_with(name, help)
}

fn body(s: &AppState, sk: &Skin, cw: f32) -> El {
    let split = cw >= SPLIT_AT;
    let mut body = if split {
        row().w_full().grow(1.0).min_h(0.0)
    } else {
        col().w_full().grow(1.0).min_h(0.0)
    };
    if split {
        body = body
            .child(nav(s, sk))
            .child(el().w(1.0).h_full().fill(sk.border));
    } else {
        body = body
            .child(nav_chips(s, sk, cw))
            .child(el().h(1.0).w_full().fill(sk.border));
    }
    body.child(pane(s, sk, cw, split))
}

// -- navigation -------------------------------------------------------------

fn nav(s: &AppState, sk: &Skin) -> El {
    let mut list = col().w(NAV_W).h_full().min_h(0.0).px(8.0).py(8.0).gap(2.0);
    for section in Section::ALL {
        let active = section == s.settings.section;
        let ink = if active { sk.text } else { sk.dim };
        let mut item = row()
            .key(SettingsNavKey::new(section.id()))
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(9.0)
            .items_center()
            .radius(9.0)
            .fill(if active { sk.hover } else { Color::TRANSPARENT })
            .hover(if active { Color::TRANSPARENT } else { sk.hover })
            .press_scale(0.98)
            .role("button")
            .label(section.label())
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Settings(SettingsMsg::Section(section)), tx)
            });
        if active {
            item = item.child(
                el().absolute(0.0, 8.0)
                    .size(3.0, 18.0)
                    .radius(1.5)
                    .fill(sk.accent)
                    .motion(rune::tok::motion::SNAP),
            );
        }
        item = item.child(nav_icon(section, ink)).child(
            text(section.label())
                .font(TextStyle::new(12.5, if active { 600.0 } else { 500.0 }))
                .color(ink)
                .truncate(),
        );
        list = list.child(item);
    }
    list
}

/// The compact nav: the same five sections as chips, wrapped by hand (Rune's
/// rows do not wrap, and a horizontal scroller would hide the last sections).
fn nav_chips(s: &AppState, sk: &Skin, cw: f32) -> El {
    let mut strip = col().w_full().px(12.0).py(8.0).gap(4.0);
    for chunk in Section::ALL.chunks(3) {
        let mut line = row().w_full().gap(4.0);
        for section in chunk {
            let active = *section == s.settings.section;
            line = line.child(
                el().key(SettingsNavKey::new(section.id()))
                    .h(28.0)
                    .px(10.0)
                    .radius(14.0)
                    .center()
                    .fill(if active {
                        sk.accent.alpha(0.16)
                    } else {
                        Color::TRANSPARENT
                    })
                    .border(
                        1.0,
                        if active {
                            sk.accent.alpha(0.45)
                        } else {
                            sk.border
                        },
                    )
                    .hover(if active { Color::TRANSPARENT } else { sk.hover })
                    .press_scale(0.96)
                    .role("button")
                    .label(section.label())
                    .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::Settings(SettingsMsg::Section(*section)), tx)
                    })
                    .child(
                        text(section.label())
                            .font(TextStyle::new(11.5, if active { 600.0 } else { 500.0 }))
                            .color(if active { sk.accent } else { sk.dim })
                            .truncate(),
                    ),
            );
        }
        strip = strip.child(line);
    }
    let _ = cw;
    strip
}

/// A small, hand-drawn icon per section: no icon font, no missing glyph.
fn nav_icon(section: Section, color: Color) -> El {
    match section {
        Section::Appearance => el().size(14.0, 14.0).child(
            el().absolute(1.0, 1.0)
                .size(12.0, 12.0)
                .radius(6.0)
                .border(1.6, color)
                .child(
                    el().absolute(4.0, 4.0)
                        .size(4.0, 4.0)
                        .radius(2.0)
                        .fill(color),
                ),
        ),
        Section::Shortcuts => el()
            .size(14.0, 14.0)
            .child(
                el().absolute(0.5, 3.0)
                    .size(13.0, 8.0)
                    .radius(2.5)
                    .border(1.4, color),
            )
            .child(
                el().absolute(3.0, 5.6)
                    .size(1.6, 1.6)
                    .radius(0.8)
                    .fill(color),
            )
            .child(
                el().absolute(6.0, 5.6)
                    .size(1.6, 1.6)
                    .radius(0.8)
                    .fill(color),
            )
            .child(
                el().absolute(9.0, 5.6)
                    .size(1.6, 1.6)
                    .radius(0.8)
                    .fill(color),
            ),
        Section::Notifications => el()
            .size(14.0, 14.0)
            .child(
                el().absolute(2.5, 1.5)
                    .size(9.0, 8.5)
                    .radius(4.0)
                    .border(1.5, color),
            )
            .child(
                el().absolute(5.6, 11.0)
                    .size(2.8, 2.8)
                    .radius(1.4)
                    .fill(color),
            ),
        Section::Accounts => el()
            .size(14.0, 14.0)
            .child(
                el().absolute(0.5, 2.0)
                    .size(6.0, 6.0)
                    .radius(3.0)
                    .fill(color),
            )
            .child(
                el().absolute(7.0, 4.0)
                    .size(6.0, 6.0)
                    .radius(3.0)
                    .border(1.4, color),
            ),
        Section::Privacy => el()
            .size(14.0, 14.0)
            .child(
                el().absolute(3.5, 0.5)
                    .size(7.0, 7.0)
                    .radius(3.5)
                    .border(1.5, color),
            )
            .child(
                el().absolute(1.5, 6.0)
                    .size(11.0, 7.5)
                    .radius(2.0)
                    .fill(color),
            ),
        Section::About => el().size(14.0, 14.0).child(
            el().absolute(0.5, 0.5)
                .size(13.0, 13.0)
                .radius(6.5)
                .border(1.5, color)
                .child(
                    el().absolute(5.6, 3.0)
                        .size(1.8, 1.8)
                        .radius(0.9)
                        .fill(color),
                )
                .child(
                    el().absolute(5.6, 6.0)
                        .size(1.8, 4.5)
                        .radius(0.9)
                        .fill(color),
                ),
        ),
    }
}

// -- the pane ---------------------------------------------------------------

fn pane(s: &AppState, sk: &Skin, cw: f32, split: bool) -> El {
    let pad = s.settings.density.pad();
    let inner = if split {
        cw - NAV_W - 1.0 - pad * 2.0
    } else {
        cw - pad * 2.0
    }
    .max(160.0);
    let mut content = col().w_full().gap(s.settings.density.gap());
    if let Some(notice) = &s.settings.notice {
        content = content.child(notice_banner(notice, sk, inner));
    }
    content = content.child(match s.settings.section {
        Section::Appearance => appearance(s, sk, inner),
        Section::Shortcuts => shortcuts(s, sk, inner),
        Section::Notifications => notifications(s, sk, inner),
        Section::Accounts => accounts(s, sk, inner),
        Section::Privacy => privacy(s, sk, inner),
        Section::About => about(s, sk, inner),
    });
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.0)
        .child(
            el().key(SettingsPaneKey::new(s.settings.section.id()))
                .w_full()
                .px(pad)
                .py(pad)
                .transition(if s.settings.forward {
                    motion::step_forward()
                } else {
                    motion::step_back()
                })
                .child(content),
        )
}

fn notice_banner(notice: &Notice, sk: &Skin, inner: f32) -> El {
    let amber = oklch(if sk.dark { 0.80 } else { 0.58 }, 0.12, 82.0);
    row()
        .key(SettingsNoticeKey::raw())
        .w_full()
        .px(12.0)
        .py(9.0)
        .mb(6.0)
        .gap(10.0)
        .items_center()
        .radius(10.0)
        .fill(amber.alpha(0.12))
        .border(1.0, amber.alpha(0.34))
        .transition(motion::enter_smooth())
        .child(dot(amber, 7.0))
        .child(
            text(notice.text())
                .font(TextStyle::new(11.5, 500.0))
                .color(sk.text)
                .wrap()
                .max_w((inner - 62.0).max(120.0))
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            icon_button(icon_close(sk.dim), "Dismiss", sk)
                .key(SettingsNoticeDismissKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(SettingsMsg::DismissNotice), tx)
                }),
        )
}

fn section_title(title: &str, hint: &str, sk: &Skin, inner: f32) -> El {
    col()
        .w_full()
        .gap(2.0)
        .pb(6.0)
        .child(
            text(title.to_string())
                .font(TextStyle::new(10.0, 700.0))
                .color(sk.faint),
        )
        .child(
            text(hint.to_string())
                .font(TextStyle::new(11.0, 400.0))
                .color(sk.faint)
                .wrap()
                .max_w(inner),
        )
}

// -- keyboard shortcuts ------------------------------------------------------

/// The Shortcuts pane (booplet-x0u.6): every row of
/// [`crate::shortcuts::ROWS`], grouped, with the user's chord and a Change box.
/// The field's own chords are listed without a Change button: the editor owns
/// them, so a remap there could not be honoured.
fn shortcuts(s: &AppState, sk: &Skin, inner: f32) -> El {
    let platform = rune::KeyPlatform::current();
    let density = s.settings.density;
    let mut out = col().w_full().gap(density.gap()).child(section_title(
        "KEYBOARD SHORTCUTS",
        "Change a row, then press the new chord. A chord needs Ctrl/⌘ or Alt (a function key works too); Escape cancels.",
        sk,
        inner,
    ));
    if !s.settings.shortcuts.is_empty() {
        out = out.child(
            row().w_full().items_center().child(
                quiet_button("Reset all", sk)
                    .key(SettingsResetShortcutsKey::raw().as_str())
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::Settings(SettingsMsg::ResetShortcuts), tx)
                    }),
            ),
        );
    }
    if let Some(why) = &s.settings.capture_error {
        out = out.child(
            text(why.clone())
                .font(TextStyle::new(11.0, 500.0))
                .color(sk.accent)
                .wrap()
                .max_w(inner),
        );
    }
    for group in Group::ALL {
        let mut card = col().w_full().gap(2.0).child(
            text(group.label().to_uppercase())
                .font(TextStyle::new(9.5, 700.0))
                .color(sk.faint)
                .pt(6.0)
                .pb(2.0),
        );
        for id in ShortcutId::ALL.iter().copied() {
            if id.group() != Some(group) {
                continue;
            }
            card = card.child(shortcut_row(s, id, sk, inner));
        }
        out = out.child(card);
    }
    let _ = platform;
    out
}

/// One action's line: its name, what it does, its current chords, and
/// Change / Reset. While capturing, the line says so and every key press goes to
/// [`crate::shortcuts::capture`].
fn shortcut_row(s: &AppState, id: ShortcutId, sk: &Skin, inner: f32) -> El {
    let Some(entry) = id.row() else {
        return col();
    };
    let key = id.id();
    let capturing = s.settings.capture == Some(id);
    let fixed = entry.when == When::Field;
    let remapped = s.settings.shortcuts.is_remapped(id);
    let mut line = row()
        .key(SettingsShortcutRowKey::new(&key).as_str())
        .w_full()
        .min_h(34.0)
        .py(3.0)
        .gap(8.0)
        .items_center();
    line = line.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(1.0)
            .child(
                text(id.title().to_string())
                    .font(TextStyle::new(12.0, 500.0))
                    .color(sk.text)
                    .truncate(),
            )
            .child(
                text(entry.detail.to_string())
                    .font(TextStyle::new(10.0, 400.0))
                    .color(sk.faint)
                    .truncate(),
            ),
    );
    let platform = rune::KeyPlatform::current();
    if capturing {
        line = line
            .child(
                text("Press a new chord…  Esc cancels")
                    .font(TextStyle::new(11.0, 600.0))
                    .color(sk.accent)
                    .max_w((inner * 0.45).max(120.0)),
            )
            .child(
                quiet_button("Cancel", sk)
                    .key(SettingsShortcutChangeKey::new(&key).as_str())
                    .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::Settings(SettingsMsg::Capture(None)), tx)
                    }),
            );
        return line;
    }
    let mut chips = row().gap(4.0).items_center();
    for label in s.settings.shortcuts.labels(entry, platform) {
        chips = chips.child(kbd_chip(&label, sk));
    }
    line = line.child(chips);
    if fixed {
        line = line.child(
            text("fixed by the message field")
                .font(TextStyle::new(9.5, 500.0))
                .color(sk.faint),
        );
        return line;
    }
    line = line.child(
        quiet_button("Change", sk)
            .key(SettingsShortcutChangeKey::new(&key).as_str())
            .tip_with("Change shortcut", "Press to capture a new chord")
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Settings(SettingsMsg::Capture(Some(id))), tx)
            }),
    );
    if remapped {
        line = line.child(
            quiet_button("Reset", sk)
                .key(SettingsShortcutResetKey::new(&key).as_str())
                .tip_with(
                    "Reset shortcut",
                    "Put this action back on its default chord",
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(SettingsMsg::ResetShortcut(id)), tx)
                }),
        );
    }
    line
}

/// One chord as a keycap-shaped chip (`Ctrl+Shift+S`, `⌘⇧S`).
fn kbd_chip(label: &str, sk: &Skin) -> El {
    el().h(18.0)
        .px(6.0)
        .radius(5.0)
        .center()
        .fill(sk.hover)
        .border(1.0, sk.border)
        .child(
            text(label.to_string())
                .font(TextStyle::new(9.5, 600.0))
                .color(sk.dim),
        )
}

// -- appearance -------------------------------------------------------------

fn appearance(s: &AppState, sk: &Skin, inner: f32) -> El {
    let density = s.settings.density;
    col()
        .w_full()
        .gap(density.gap())
        .child(section_title(
            "APPEARANCE",
            "The palette applies to every window of the app. Changes crossfade.",
            sk,
            inner,
        ))
        .child(choice_row(
            "Theme",
            "System follows your desktop's light or dark setting.",
            "appearance",
            &[("system", "System"), ("light", "Light"), ("dark", "Dark")],
            s.settings.appearance.id(),
            sk,
            density,
            |id| SettingsMsg::Appearance(Appearance::parse(id).unwrap_or_default()),
        ))
        .child(accent_row(s, sk, density, inner))
        .child(choice_row(
            "Density",
            "How much room each settings row takes.",
            "density",
            &[("comfortable", "Comfortable"), ("compact", "Compact")],
            s.settings.density.id(),
            sk,
            density,
            |id| SettingsMsg::Density(Density::parse(id).unwrap_or_default()),
        ))
        .child(appearance_preview(s, sk, inner))
}

fn accent_row(s: &AppState, sk: &Skin, density: Density, _inner: f32) -> El {
    let mut swatches = row().gap(8.0).items_center();
    for slot in 0..ACCENTS {
        let active = slot == s.settings.accent;
        let colour = rune::tok::accent(slot, sk.dark);
        swatches = swatches.child(
            el().key(SettingsAccentKey::new(slot.to_string()))
                .size(28.0, 28.0)
                .radius(14.0)
                .center()
                .border(1.5, if active { sk.text } else { Color::TRANSPARENT })
                .press_scale(0.9)
                .role("button")
                .tip(format!("{} accent", accent_name(slot)))
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(SettingsMsg::Accent(slot)), tx)
                })
                .child(
                    el().size(19.0, 19.0)
                        .radius(9.5)
                        .fill(colour)
                        .motion(rune::tok::motion::SNAP),
                ),
        );
    }
    setting_row(
        "Accent",
        "Buttons, selected chips and unread counts.",
        swatches,
        sk,
        density,
        false,
    )
}

/// A live sample in the chosen palette and density: the smallest honest preview
/// of "this is what the app will look like" — an inbox row and a bubble.
fn appearance_preview(s: &AppState, sk: &Skin, inner: f32) -> El {
    let bubble = col()
        .px(10.0)
        .py(7.0)
        .radius(12.0)
        .gradient(sk.accent_top, sk.accent_bottom)
        .max_w((inner * 0.62).max(120.0))
        .child(
            text("This is how your messages will look.")
                .font(TextStyle::new(12.0, 500.0))
                .color(Color::WHITE)
                .wrap(),
        );
    let sample_row = row()
        .w_full()
        .gap(9.0)
        .items_center()
        .child(avatar(7, "Nora Vale", 26.0, Network::IMessage, sk))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text("Nora Vale")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text("the palette, at a glance")
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(
            el().h(18.0)
                .min_w(18.0)
                .px(5.0)
                .radius(9.0)
                .fill(sk.accent)
                .center()
                .child(
                    text("2")
                        .font(TextStyle::new(10.5, 600.0))
                        .color(Color::WHITE)
                        .a11y_hidden(),
                ),
        );
    col()
        .key(SettingsPreviewKey::raw())
        .w_full()
        .mt(8.0)
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .radius(12.0)
        .fill(sk.bg)
        .border(1.0, sk.border)
        .transition(motion::enter_smooth())
        .child(sample_row)
        .child(row().w_full().justify_end().child(bubble))
        .child(
            text(format!(
                "Preview · {} · {} accent · {} rows",
                s.settings.appearance.label(),
                accent_name(s.settings.accent),
                s.settings.density.label().to_lowercase()
            ))
            .font(TextStyle::new(10.0, 400.0))
            .color(sk.faint)
            .truncate(),
        )
}

// -- notifications ----------------------------------------------------------

fn notifications(s: &AppState, sk: &Skin, inner: f32) -> El {
    let density = s.settings.density;
    let on = s.settings.notifications.enabled;
    let with_notify = s
        .accounts
        .iter()
        .filter(|account| s.settings.account(&row_id(account)).notify)
        .count();
    col()
        .w_full()
        .gap(density.gap())
        .child(section_title(
            "NOTIFICATIONS",
            "Defaults for every account. Each account can override them in Accounts.",
            sk,
            inner,
        ))
        .child(toggle_row(
            Pref::Notify.id(),
            "Desktop notifications",
            "Show a notification when a message arrives while the window is in the background.",
            s.settings.notifications.enabled,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::Notify),
        ))
        .child(toggle_row(
            Pref::Preview.id(),
            "Show message previews",
            "Include the sender and the first line in the notification.",
            s.settings.notifications.preview,
            on,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::Preview),
        ))
        .child(toggle_row(
            Pref::Sound.id(),
            "Play a sound",
            "A quiet chime for new messages. Off by default.",
            s.settings.notifications.sound,
            on,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::Sound),
        ))
        .child(toggle_row(
            Pref::MentionsOnly.id(),
            "Only mentions and replies",
            "Silence everything that does not name you.",
            s.settings.notifications.mentions_only,
            on,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::MentionsOnly),
        ))
        .child(toggle_row(
            Pref::CloseToTray.id(),
            "Close to tray",
            "Closing the window hides Booplet instead of quitting. Sync and \
             notifications keep running; the tray icon brings it back.",
            s.settings.notifications.close_to_tray,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::CloseToTray),
        ))
        .children(s.close_to_tray_unavailable().then(|| {
            text(
                "No system tray was found on this desktop, so closing still quits \
                 (a bar with a tray module provides one on Wayland)."
                    .to_string(),
            )
            .font(TextStyle::new(10.5, 500.0))
            .color(sk.danger)
            .wrap()
            .max_w(inner)
            .mt(2.0)
        }))
        .child(toggle_row(
            Pref::StartOnLogin.id(),
            "Start on login",
            "Launch Booplet when you log in. With Close to tray on and a tray \
             present it starts hidden; without one it opens as usual.",
            s.settings.notifications.start_on_login,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::StartOnLogin),
        ))
        .child(
            row()
                .w_full()
                .mt(4.0)
                .px(12.0)
                .py(10.0)
                .gap(10.0)
                .items_center()
                .radius(12.0)
                .fill(sk.bg)
                .border(1.0, sk.border)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text("Per account")
                                .font(TextStyle::new(12.0, 550.0))
                                .color(sk.text),
                        )
                        .child(
                            text(format!(
                                "{with_notify} of {} account{} will notify you",
                                s.accounts.len(),
                                if s.accounts.len() == 1 { "" } else { "s" }
                            ))
                            .font(TextStyle::new(11.0, 400.0))
                            .color(sk.faint)
                            .truncate(),
                        ),
                )
                .child(
                    quiet_button("Manage", sk).on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.update(
                            AppMsg::Settings(SettingsMsg::Section(Section::Accounts)),
                            tx,
                        )
                    }),
                ),
        )
        .child(note(
            "Desktop notifications go through the session's notification server \
             (the XDG portal on Wayland, the freedesktop daemon elsewhere). \
             Without one, only the in-app toast appears.",
            sk,
            inner,
        ))
}

// -- accounts ---------------------------------------------------------------

fn accounts(s: &AppState, sk: &Skin, inner: f32) -> El {
    let density = s.settings.density;
    let live = s.backend.is_live();
    #[cfg(feature = "live")]
    let _ = live;
    #[cfg(feature = "live")]
    let accounts_note = "Networks linked to this Beeper account. Linking and deleting happen in \
                         Beeper itself; this build only signs in.";
    #[cfg(not(feature = "live"))]
    let accounts_note = if live {
        "Networks linked to this Beeper account. Linking and deleting happen in \
         Beeper itself; this build only signs in."
    } else {
        "Networks linked to this device. Deleting one here is a mock action: \
         nothing is unlinked on the server."
    };
    let mut list = col()
        .w_full()
        .gap(density.gap())
        .child(section_title("ACCOUNTS", accounts_note, sk, inner))
        .child(signed_in(s, sk))
        .child(manage_row(s, sk));
    if s.accounts.is_empty() {
        list = list.child(
            col()
                .w_full()
                .py(22.0)
                .gap(6.0)
                .items_center()
                .child(
                    text("No networks linked")
                        .font(TextStyle::new(13.5, 600.0))
                        .color(sk.text),
                )
                .child(
                    text("Add one to bring its chats into the inbox.")
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint),
                ),
        );
    }
    for account in &s.accounts {
        list = list.child(account_card(s, account, sk, inner));
    }
    #[cfg(feature = "live")]
    let accounts_footnote = if s.backend.can_send() {
        "Every write the UI offers is enabled: messages, reactions, edits, receipts \
         and inbox actions. Account and network changes stay in Beeper itself."
    } else {
        "The live account is read-only: delete and notification switches are disabled."
    };
    #[cfg(not(feature = "live"))]
    let accounts_footnote = if live {
        if s.backend.can_send() {
            "Every write the UI offers is enabled: messages, reactions, edits, receipts \
             and inbox actions. Account and network changes stay in Beeper itself."
        } else {
            "The live account is read-only: delete and notification switches are disabled."
        }
    } else {
        "Mock accounts only. The real client unlinks through the bridge, not here."
    };
    list.child(note(accounts_footnote, sk, inner))
}

/// Who is signed in to Beeper, and the way into P4's account surface.
fn signed_in(s: &AppState, sk: &Skin) -> El {
    let name = if s.account_name.is_empty() {
        "Not signed in".to_string()
    } else {
        s.account_name.clone()
    };
    let detail = match &s.live_error {
        Some(error) => error.clone(),
        None if s.account_name.is_empty() => "Sign in to Beeper to sync your networks.".into(),
        None if s.backend.can_send() => "Signed in".to_string(),
        None => "Signed in · read-only build".to_string(),
    };
    row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .fill(sk.hover)
        .border(1.0, sk.border)
        .child(avatar(
            crate::util::hash64(&name),
            &name,
            30.0,
            Network::IMessage,
            sk,
        ))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(name)
                        .font(TextStyle::new(13.0, 600.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
}

fn manage_row(s: &AppState, sk: &Skin) -> El {
    let live = s.backend.is_live();
    #[cfg(feature = "live")]
    let _ = live;
    #[cfg(feature = "live")]
    let (title, hint) = (
        "Sign in or unlock",
        "Opens the accounts surface: sign-in, the recovery code and state.",
    );
    #[cfg(not(feature = "live"))]
    let (title, hint) = if live {
        (
            "Sign in or unlock",
            "Opens the accounts surface: sign-in, the recovery code and state.",
        )
    } else {
        (
            "Add, sign in or reconnect",
            "Opens the accounts surface: add-account flows, sign-in and recovery.",
        )
    };
    row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .fill(sk.bg)
        .border(1.0, sk.border)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(title).font(TextStyle::new(12.0, 550.0)).color(sk.text))
                .child(
                    text(hint)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(
            accent_button("Manage accounts…", sk)
                .key(SettingsManageKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(SettingsMsg::ManageAccounts), tx)
                }),
        )
}

#[cfg(feature = "live")]
fn remove_prompt(name: &str) -> String {
    format!("Remove {name}? Account changes are made in Beeper itself.")
}

#[cfg(not(feature = "live"))]
fn remove_prompt(name: &str) -> String {
    format!("Remove {name}? This only unlinks the mock account on this device.")
}

fn account_card(s: &AppState, account: &Account, sk: &Skin, _inner: f32) -> El {
    let id = row_id(account);
    let prefs = s.settings.account(&id);
    let armed = s.settings.confirm_delete.as_deref() == Some(id.as_str());
    let name = network_label(account);
    let state = account.state.label();
    let mut card = col()
        .key(SettingsAccountRowKey::new(&id))
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .radius(12.0)
        .fill(sk.bg)
        .border(1.0, sk.border)
        .transition(motion::enter_pop())
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(avatar(
                    account
                        .username
                        .as_deref()
                        .map(crate::util::hash64)
                        .unwrap_or_else(|| crate::util::hash64(&account.display_name)),
                    &account.display_name,
                    26.0,
                    account.network,
                    sk,
                ))
                .child(
                    col()
                        .gap(1.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text(account.display_name.clone())
                                .font(TextStyle::new(12.5, 550.0))
                                .color(sk.text)
                                .truncate(),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .items_center()
                                .child(dot(tone(account.state, sk), 6.0))
                                .child(
                                    text(format!("{} · {state}", account.network.label()))
                                        .font(TextStyle::new(10.5, 400.0))
                                        .color(sk.faint)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    icon_button(trash_icon(sk.danger), "Remove account", sk)
                        .key(SettingsDeleteKey::new(&id))
                        .on_press_tx({
                            let id = id.clone();
                            move |s: &mut AppState, tx: &mut Tx| {
                                s.update(AppMsg::Settings(SettingsMsg::AskDelete(id.clone())), tx)
                            }
                        }),
                ),
        );
    if armed {
        let confirm_id = id.clone();
        card = card.child(
            col()
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(8.0)
                .radius(9.0)
                .fill(sk.danger.alpha(0.10))
                .border(1.0, sk.danger.alpha(0.32))
                .transition(motion::enter_smooth())
                .child(
                    text(remove_prompt(&name))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(sk.text)
                        .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(
                            quiet_button("Cancel", sk)
                                .key(SettingsCancelDeleteKey::new(&id))
                                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                                    s.update(AppMsg::Settings(SettingsMsg::CancelDelete), tx)
                                }),
                        )
                        .child(el().grow(1.0))
                        .child(
                            danger_button("Remove", sk)
                                .key(SettingsConfirmKey::new(&id))
                                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                                    s.update(
                                        AppMsg::Settings(SettingsMsg::Delete(confirm_id.clone())),
                                        tx,
                                    )
                                }),
                        ),
                ),
        );
    } else {
        card = card
            .child(toggle_row(
                &format!("{id}/notify"),
                "Notifications",
                "",
                prefs.notify,
                true,
                sk,
                Density::Comfortable,
                {
                    let id = id.clone();
                    move |on| SettingsMsg::AccountSwitch {
                        id: id.clone(),
                        which: AccountSwitch::Notify,
                        on,
                    }
                },
            ))
            .child(toggle_row(
                &format!("{id}/preview"),
                "Preview text",
                "",
                prefs.preview,
                prefs.notify,
                sk,
                Density::Comfortable,
                {
                    let id = id.clone();
                    move |on| SettingsMsg::AccountSwitch {
                        id: id.clone(),
                        which: AccountSwitch::Preview,
                        on,
                    }
                },
            ));
    }
    card
}

// -- privacy ----------------------------------------------------------------

fn privacy(s: &AppState, sk: &Skin, inner: f32) -> El {
    let density = s.settings.density;
    let live = s.backend.is_live();
    #[cfg(feature = "live")]
    let _ = live;
    #[cfg(feature = "live")]
    let (badge, detail) = if s.backend.can_send() {
        (
            "LIVE",
            "This build opened your account with every write enabled: messages, \
             reactions, edits, receipts and inbox actions.",
        )
    } else {
        (
            "READ-ONLY",
            "This build opened your stored session and will not write to it: no sends, \
             edits, reactions or receipts.",
        )
    };
    #[cfg(not(feature = "live"))]
    let (badge, detail) = if live && s.backend.can_send() {
        (
            "LIVE",
            "This build opened your account with every write enabled: messages, \
             reactions, edits, receipts and inbox actions.",
        )
    } else if live {
        (
            "READ-ONLY",
            "This build opened your stored session and will not write to it: no sends, \
             edits, reactions or receipts.",
        )
    } else {
        (
            "MOCK",
            "Nothing leaves this process. The sender, the chats and the accounts are fixtures.",
        )
    };
    col()
        .w_full()
        .gap(density.gap())
        .child(section_title(
            "PRIVACY",
            "What this build is allowed to do, and what it shows about it.",
            sk,
            inner,
        ))
        .child(
            row()
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(10.0)
                .items_center()
                .radius(12.0)
                .fill(if live {
                    sk.danger.alpha(0.10)
                } else {
                    sk.hover
                })
                .border(
                    1.0,
                    if live {
                        sk.danger.alpha(0.30)
                    } else {
                        sk.border
                    },
                )
                .child(
                    el().h(22.0)
                        .px(8.0)
                        .radius(11.0)
                        .center()
                        .fill(if live {
                            sk.danger.alpha(0.18)
                        } else {
                            sk.accent.alpha(0.16)
                        })
                        .child(text(badge).font(TextStyle::new(9.5, 700.0)).color(if live {
                            sk.danger
                        } else {
                            sk.accent
                        })),
                )
                .child(
                    text(detail)
                        .font(TextStyle::new(11.5, 400.0))
                        .color(sk.text)
                        .wrap()
                        .max_w((inner - 120.0).max(120.0))
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
        .child(toggle_row(
            Pref::ReadOnlyBadge.id(),
            "Show the read-only badge",
            "A marker in the conversation header, so a screenshot cannot imply a send.",
            s.settings.privacy.read_only_badge,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::ReadOnlyBadge),
        ))
        .child(toggle_row(
            Pref::LinkPreviews.id(),
            "Load link previews",
            "Fetch previews for links in messages. Off keeps every link a plain URL.",
            s.settings.privacy.link_previews,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::LinkPreviews),
        ))
        .child(toggle_row(
            Pref::ReadReceipts.id(),
            "Send read receipts",
            "Let chats know when you have read them. Off sends a private receipt \
             instead: it syncs to your own devices but the other side never sees it.",
            s.settings.privacy.read_receipts,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::ReadReceipts),
        ))
        .child(toggle_row(
            Pref::Typing.id(),
            "Typing indicators",
            "Show when you are typing, and send your own typing notices to the chat.",
            s.settings.privacy.typing,
            true,
            sk,
            density,
            |_| SettingsMsg::Pref(Pref::Typing),
        ))
        .child(note(
            "The secret store and the session stay in booplet-core; this surface \
             never reads a token.",
            sk,
            inner,
        ))
}

// -- about ------------------------------------------------------------------

fn about(s: &AppState, sk: &Skin, inner: f32) -> El {
    let density = s.settings.density;
    #[cfg(feature = "live")]
    let store = s
        .settings
        .store_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "in memory".to_string());
    #[cfg(not(feature = "live"))]
    let store = s
        .settings
        .store_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "in memory (fixture/test)".to_string());
    #[cfg(feature = "live")]
    let build_kind = if s.backend.can_send() {
        "live"
    } else {
        "live, read-only"
    };
    #[cfg(not(feature = "live"))]
    let build_kind = if !s.backend.is_live() {
        "mock"
    } else if s.backend.can_send() {
        "live"
    } else {
        "live, read-only"
    };
    col()
        .w_full()
        .gap(density.gap())
        .child(section_title(
            "ABOUT",
            "Booplet on Rune: the port's settings, and the build you are running.",
            sk,
            inner,
        ))
        .child(
            col()
                .w_full()
                .px(12.0)
                .py(12.0)
                .gap(3.0)
                .radius(12.0)
                .fill(sk.hover)
                .border(1.0, sk.border)
                .child(
                    text("Booplet")
                        .font(TextStyle::new(17.0, 700.0))
                        .color(sk.text),
                )
                .child(
                    text(format!(
                        "Version {} · {} build",
                        env!("CARGO_PKG_VERSION"),
                        build_kind
                    ))
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint),
                )
                .child(
                    text("Rune UI · pinned 2c4cf4d · no toolkit widgets")
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint),
                ),
        )
        .child(info_row("Backend", s.backend.label(), sk, density))
        .child(info_row(
            "Platform",
            &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            sk,
            density,
        ))
        .child(info_row(
            "Chats",
            &format!(
                "{} in the inbox · {} accounts",
                s.chats.len(),
                s.accounts.len()
            ),
            sk,
            density,
        ))
        .child(info_row(
            "Settings store",
            &format!("v{} · {store}", crate::settings::STORE_VERSION),
            sk,
            density,
        ))
        .children(updates_card(s, sk, density))
        .child(
            row()
                .w_full()
                .mt(6.0)
                .px(12.0)
                .py(10.0)
                .gap(10.0)
                .items_center()
                .radius(12.0)
                .fill(sk.bg)
                .border(1.0, sk.border)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text("Reset settings")
                                .font(TextStyle::new(12.0, 550.0))
                                .color(sk.text),
                        )
                        .child(
                            text("Back to the shipped theme, accent, density and switches.")
                                .font(TextStyle::new(11.0, 400.0))
                                .color(sk.faint)
                                .truncate(),
                        ),
                )
                .child(
                    quiet_button("Reset", sk)
                        .key(SettingsResetKey::raw())
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.update(AppMsg::Settings(SettingsMsg::Reset), tx)
                        }),
                ),
        )
        .child(note(
            "The window's size is never saved: the layout is derived from the current \
             width on every frame.",
            sk,
            inner,
        ))
}

/// Settings → About → Updates (docs/research/auto-update.md). Only a build
/// that can update itself mounts it, so the mock build's About pane (and its
/// golden) is unchanged.
fn updates_card(s: &AppState, sk: &Skin, density: Density) -> Option<El> {
    use crate::update::{Status, UpdateMsg};
    if !s.updates.enabled() {
        return None;
    }
    let status = &s.updates.status;
    let button = match status {
        Status::Ready(_) => Some(accent_button("Restart to update", sk)),
        Status::Checking | Status::Downloading { .. } | Status::Installed(_) => None,
        _ => Some(quiet_button("Check now", sk)),
    }
    .map(|button| {
        let msg = if matches!(status, Status::Ready(_)) {
            UpdateMsg::Restart
        } else {
            UpdateMsg::CheckNow
        };
        button
            .key(SettingsUpdateKey::raw())
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Update(msg), tx))
    });
    let mut status_row = row()
        .w_full()
        .mt(6.0)
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .fill(sk.bg)
        .border(1.0, sk.border)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(format!("Updates · {}", s.updates.info.label()))
                        .font(TextStyle::new(12.0, 550.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(status.text())
                        .font(TextStyle::new(11.0, 400.0))
                        .color(if matches!(status, Status::Failed(_)) {
                            sk.danger
                        } else {
                            sk.faint
                        })
                        .truncate(),
                ),
        );
    if let Some(button) = button {
        status_row = status_row.child(button);
    }
    Some(
        col()
            .w_full()
            .gap(density.gap())
            .child(status_row)
            .child(toggle_row(
                Pref::AutoUpdate.id(),
                "Check for updates automatically",
                "At launch, hourly, and when you come back to the window. Every \
                 download is signature-checked before it installs.",
                s.settings.updates.auto_check,
                true,
                sk,
                density,
                |_| SettingsMsg::Pref(Pref::AutoUpdate),
            )),
    )
}

// -- shared rows ------------------------------------------------------------

/// A settings row: label and hint on the left, a control on the right.
fn setting_row(
    title: &str,
    hint: &str,
    control: El,
    sk: &Skin,
    density: Density,
    dimmed: bool,
) -> El {
    let ink = if dimmed { sk.faint } else { sk.text };
    let mut label = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(title.to_string())
            .font(TextStyle::new(12.5, 500.0))
            .color(ink)
            .truncate(),
    );
    if !hint.is_empty() {
        label = label.child(
            text(hint.to_string())
                .font(TextStyle::new(10.5, 400.0))
                .color(sk.faint)
                .truncate(),
        );
    }
    row()
        .w_full()
        .min_h(density.row_h())
        .py(4.0)
        .gap(12.0)
        .items_center()
        .child(label)
        .child(control)
}

/// A toggle row: the whole row is the press target, so the switch is one tap
/// away rather than a 36 pt target. The switch itself owns only the visual.
fn toggle_row(
    id: &str,
    title: &str,
    hint: &str,
    on: bool,
    enabled: bool,
    sk: &Skin,
    density: Density,
    msg: impl Fn(bool) -> SettingsMsg + 'static,
) -> El {
    let key = SettingsToggleKey::new(id);
    let ink = if enabled { sk.text } else { sk.faint };
    let mut label = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(title.to_string())
            .font(TextStyle::new(12.5, 500.0))
            .color(ink)
            .truncate(),
    );
    if !hint.is_empty() {
        label = label.child(
            text(hint.to_string())
                .font(TextStyle::new(10.5, 400.0))
                .color(sk.faint)
                .truncate(),
        );
    }
    row()
        .key(key)
        .w_full()
        .min_h(density.row_h())
        .py(4.0)
        .gap(12.0)
        .items_center()
        .radius(8.0)
        .hover(sk.hover)
        .role("switch")
        .label(title.to_string())
        .help(hint.to_string())
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Settings(msg(!on)), tx))
        .child(label)
        .child(switch(on, enabled, sk))
}

/// One segmented choice: three or two pills, the selected one filled.
fn choice_row(
    title: &str,
    hint: &str,
    choice: &str,
    options: &[(&'static str, &'static str)],
    active: &str,
    sk: &Skin,
    density: Density,
    msg: impl Fn(&str) -> SettingsMsg + 'static,
) -> El {
    // The handler is `'static`, and one closure per option needs its own copy of
    // the message builder; an `Rc` keeps the `Fn` shareable without a `Copy` bound.
    let msg = std::rc::Rc::new(msg);
    let mut pills = row()
        .gap(2.0)
        .px(2.0)
        .py(2.0)
        .radius(10.0)
        .fill(sk.bg)
        .border(1.0, sk.border);
    for (id, label) in options {
        let id: &'static str = *id;
        let label: &'static str = *label;
        let selected = id == active;
        let choice_msg = msg.clone();
        pills = pills.child(
            el().key(SettingsChoiceKey::new(format!("{choice}-{id}")))
                .h(24.0)
                .px(10.0)
                .radius(8.0)
                .center()
                .fill(if selected {
                    sk.card
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if selected {
                        sk.border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(if selected {
                    Color::TRANSPARENT
                } else {
                    sk.hover
                })
                .press_scale(0.96)
                .role("button")
                .label(label)
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(choice_msg(id)), tx)
                })
                .child(
                    text(label)
                        .font(TextStyle::new(11.5, if selected { 600.0 } else { 500.0 }))
                        .color(if selected { sk.text } else { sk.dim }),
                ),
        );
    }
    setting_row(title, hint, pills, sk, density, false)
}

fn switch(on: bool, enabled: bool, sk: &Skin) -> El {
    let track = if !enabled {
        sk.faint.alpha(0.16)
    } else if on {
        sk.accent
    } else {
        sk.faint.alpha(0.30)
    };
    el().size(36.0, 20.0)
        .radius(10.0)
        .fill(track)
        .a11y_hidden()
        .child(
            el().absolute(2.0, 2.0)
                .size(16.0, 16.0)
                .radius(8.0)
                .fill(Color::WHITE)
                .shadow(1.0, 3.0, Color::BLACK.alpha(0.28))
                .offset(if on { 16.0 } else { 0.0 }, 0.0)
                .offset_motion(rune::tok::motion::SNAP),
        )
}

fn info_row(title: &str, value: &str, sk: &Skin, density: Density) -> El {
    row()
        .w_full()
        .min_h(density.row_h())
        .py(4.0)
        .gap(12.0)
        .items_center()
        .child(
            text(title.to_string())
                .font(TextStyle::new(12.0, 500.0))
                .color(sk.dim),
        )
        .child(el().grow(1.0))
        .child(
            text(value.to_string())
                .font(TextStyle::new(11.0, 400.0))
                .color(sk.faint)
                .truncate()
                .max_w(320.0),
        )
}

fn note(text_value: &str, sk: &Skin, inner: f32) -> El {
    text(text_value.to_string())
        .font(TextStyle::new(10.5, 400.0))
        .color(sk.faint)
        .wrap()
        .max_w(inner)
        .mt(4.0)
}

fn danger_button(label: &str, sk: &Skin) -> El {
    el().h(28.0)
        .px(12.0)
        .radius(14.0)
        .center()
        .fill(sk.danger.alpha(0.16))
        .border(1.0, sk.danger.alpha(0.4))
        .hover(sk.danger.alpha(0.24))
        .press_scale(0.95)
        .role("button")
        .label(label)
        .child(
            text(label.to_string())
                .font(TextStyle::new(11.5, 600.0))
                .color(sk.danger),
        )
}

fn trash_icon(color: Color) -> El {
    el().size(13.0, 13.0)
        .child(
            el().absolute(2.5, 0.5)
                .size(5.0, 1.6)
                .radius(0.8)
                .fill(color),
        )
        .child(
            el().absolute(1.5, 2.4)
                .size(10.0, 1.4)
                .radius(0.7)
                .fill(color),
        )
        .child(
            el().absolute(2.6, 4.4)
                .size(7.8, 8.0)
                .radius(1.6)
                .border(1.3, color),
        )
}

// -- the footer -------------------------------------------------------------

fn footer(s: &AppState, sk: &Skin) -> El {
    let store = s
        .settings
        .store_path()
        .map(|_| "Saved on this device")
        .unwrap_or("This session only");
    row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], sk.border)
        .child(
            text(format!(
                "Preferences only · {store} · the window's size is never saved"
            ))
            .font(TextStyle::new(10.0, 400.0))
            .color(sk.faint)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(
            accent_button("Done", sk)
                .key(SettingsDoneKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(SettingsMsg::Close), tx)
                }),
        )
}
