//! The keyboard shortcut sheet: `crate::shortcuts::ROWS` rendered, nothing else.
//!
//! The sheet has no content of its own. Every row, its chords and this platform's
//! spelling of them come from the same table `on_key` matches against, so a rebinding
//! is one edit and the sheet cannot keep advertising a key that stopped working
//! (`tests/keys_shortcuts.rs` asserts both halves).
//!
//! It is a layer like the switcher and the lightbox: `.modal(true, …)` gives it
//! Escape and a click outside, [`crate::motion::help_sheet`] gives it an entrance and
//! a reverse exit (the trace in `docs/qa/rune/shortcuts-motion.jsonl` ends at rest),
//! and it mounts after the wizard so it is the topmost layer while it is open.

use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{HelpCloseKey, HelpKey, HelpRowKey};
use crate::motion;
use crate::shortcuts::{self, Group};
use crate::theme::Skin;
use crate::tooltip::Tip;

const CARD_MAX_W: f32 = 760.0;
const ROW_H: f32 = 32.0;
const COL_GAP: f32 = 22.0;
const PAD: f32 = 12.0;
/// A section heading plus the 2 pt under it.
const SECTION_HEAD: f32 = 15.0;
const SECTION_GAP: f32 = 14.0;
const HEADER_H: f32 = 46.0;
const FOOTER_H: f32 = 26.0;

pub fn sheet(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let platform = rune::KeyPlatform::current();
    // The user's remaps, not the defaults: the sheet and the keys agree
    // (booplet-x0u.6).
    let groups = shortcuts::help_rows(&s.settings.shortcuts, platform);
    let columns = if w >= CARD_MAX_W + 64.0 { 2 } else { 1 };
    let card_w = (w - 32.0).min(CARD_MAX_W).max(280.0);
    let split = split(&groups, columns);
    // The card is as tall as the table it renders, so a two-column sheet does not
    // leave a hollow half. One column (a 400 pt window) is taller than the window:
    // the body scrolls instead, with the edge fade marking the cut.
    let tallest = split
        .iter()
        .map(|column| {
            let sections = column.len() as f32;
            column
                .iter()
                // Each section column has a 2 pt gap between its heading and every
                // row, so the rows cost `ROW_H + 2`, not `ROW_H`.
                .map(|(_, rows)| SECTION_HEAD + rows.len() as f32 * (ROW_H + 2.0))
                .sum::<f32>()
                + SECTION_GAP * (sections - 1.0).max(0.0)
        })
        .fold(0.0_f32, f32::max);
    // +10 pt of slack: the last row must sit inside the card, not under the footer's
    // edge (a scroll view that is 2 pt short still clips its last line).
    let needed = PAD * 2.0 + HEADER_H + 1.0 + FOOTER_H + tallest + 10.0;
    let card_h = (h - 48.0).min(needed).max(320.0);
    let inner_w = card_w - 24.0;

    let mut body = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(COL_GAP)
        .items_start();
    for column in split {
        let mut stack = col().grow(1.0).min_w(0.0).gap(SECTION_GAP);
        for (group, rows) in column {
            stack = stack.child(section(&group, &rows, sk, inner_w));
        }
        body = body.child(stack);
    }

    let scrolled = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(20.0)
        .child(body);

    let card = col()
        .w(card_w)
        .max_w(card_w)
        .h(card_h)
        .max_h(card_h)
        .min_h(0.0)
        .px(PAD)
        .py(PAD)
        .radius(18.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(26.0, 70.0, Color::BLACK.alpha(0.55))
        .transition(motion::help_sheet())
        .child(header(sk, platform))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(scrolled)
        .child(footer(s, sk, platform));

    el().key(HelpKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.46 } else { 0.22 }))
        .backdrop_blur(9.0)
        .center()
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| s.quiet(AppMsg::Help(false)))
        .child(card)
}

fn header(sk: &Skin, platform: rune::KeyPlatform) -> El {
    let mods = match platform {
        rune::KeyPlatform::Mac => "⌘ is Command, ⌥ is Option",
        _ => "Ctrl is Control, Alt is Alt",
    };
    row()
        .w_full()
        .h(HEADER_H)
        .px(4.0)
        .pb(8.0)
        .items_center()
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text("Keyboard shortcuts")
                        .font(TextStyle::new(17.0, 650.0))
                        .color(sk.text),
                )
                .child(
                    text(format!("{} · {mods}", shortcuts::platform_name(platform)))
                        .font(TextStyle::new(10.5, 500.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(
            el().h(20.0)
                .px(7.0)
                .radius(6.0)
                .fill(sk.bg)
                .border(1.0, sk.border)
                .center()
                .child(
                    text(shortcuts::primary_name(platform))
                        .font(TextStyle::new(10.0, 700.0))
                        .color(sk.dim),
                ),
        )
        .child(
            el().key(HelpCloseKey::raw())
                .size(26.0, 26.0)
                .radius(13.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.88)
                .tip("Close keyboard shortcuts")
                .role("button")
                .child(
                    text("✕")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                )
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Help(false), tx)),
        )
}

fn section(group: &Group, rows: &[shortcuts::HelpRow], sk: &Skin, w: f32) -> El {
    let mut stack = col().w_full().min_w(0.0).gap(2.0).child(
        text(group.label().to_uppercase())
            .font(TextStyle::new(9.5, 700.0))
            .color(sk.faint),
    );
    for row_data in rows {
        stack = stack.child(line(group, row_data, sk, w));
    }
    stack
}

fn line(group: &Group, data: &shortcuts::HelpRow, sk: &Skin, w: f32) -> El {
    let key_id = format!("{}-{}", group.label(), data.title);
    let keys_w = (w * 0.42).clamp(96.0, 190.0);
    let mut chips = row().gap(4.0).items_center().max_w(keys_w).min_w(0.0);
    for (i, label) in data.keys.iter().enumerate() {
        if i > 0 {
            chips = chips.child(text("/").font(TextStyle::new(10.0, 400.0)).color(sk.faint));
        }
        chips = chips.child(
            el().h(19.0)
                .px(6.0)
                .radius(5.0)
                .fill(sk.bg)
                .border(1.0, sk.border)
                .center()
                .max_w(keys_w)
                .child(
                    text(label.clone())
                        .font(TextStyle::new(10.5, 600.0))
                        .color(sk.dim)
                        .truncate(),
                ),
        );
    }
    row()
        .key(HelpRowKey::new(key_id))
        .w_full()
        .h(ROW_H)
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(0.0)
                .child(
                    text(data.title)
                        .font(TextStyle::new(12.0, 500.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(data.detail)
                        .font(TextStyle::new(10.5, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(chips)
}

fn footer(s: &AppState, sk: &Skin, platform: rune::KeyPlatform) -> El {
    // The Help chord follows the user's remap; Escape is Rune's own modal
    // dismissal here, so it still reads "Esc closes".
    let help = s
        .settings
        .shortcuts
        .summary(crate::shortcuts::ShortcutId::Help, platform);
    let close = format!("Esc closes · {help} opens this anywhere");
    row()
        .w_full()
        .h(FOOTER_H)
        .pt(8.0)
        .px(4.0)
        .items_center()
        .gap(10.0)
        .child(
            text(close)
                .font(TextStyle::new(10.0, 500.0))
                .color(sk.faint)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// Split the sections over `columns` columns by row count, keeping table order
/// (a reader scans Go to → Lists → Timeline → Message field → Window).
fn split(
    groups: &[(Group, Vec<shortcuts::HelpRow>)],
    columns: usize,
) -> Vec<Vec<(Group, Vec<shortcuts::HelpRow>)>> {
    if columns <= 1 {
        return vec![groups.to_vec()];
    }
    let total: usize = groups.iter().map(|(_, rows)| rows.len() + 1).sum();
    let mut out: Vec<Vec<(Group, Vec<shortcuts::HelpRow>)>> = vec![Vec::new(); columns];
    let mut filled = vec![0usize; columns];
    let mut column = 0usize;
    for (group, rows) in groups {
        // Start a new column once this one has its share, unless it is still empty.
        if column + 1 < columns
            && filled[column] > 0
            && filled[column] + rows.len() / 2 > total / columns
        {
            column += 1;
        }
        filled[column] += rows.len() + 1;
        out[column].push((*group, rows.clone()));
    }
    out.retain(|c| !c.is_empty());
    out
}
