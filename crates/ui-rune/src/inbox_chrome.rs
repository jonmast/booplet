//! The inbox chrome around the list: the pane header, the filter chips (with
//! the per-network breakdown) and the empty states.
//!
//! This port has **no icon rail**. The former GTK app's rail spaces
//! (Inbox/Archive) are two of the filter chips and its per-network buttons are
//! the network chips below them, so every navigation entry point is one flat
//! chip cluster above the list; search and settings live in the header. See
//! "Responsive shell" in
//! `docs/architecture.md` for the divergence.
//!
//! Counts are unread *chats*, never messages, and a network count is a
//! breakdown of the space count rather than an additional badge (ux-spec §2),
//! so the numbers can never add up to more than the inbox total.

use booplet_ui_model::model::{AccountState, Chat, InboxFilter, Network, visible_networks};
use rune::{Color, El, GrowthSpec, Key, KeyEvent, TextStyle, Tx, col, el, row, text, tok};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    InboxChipKey, InboxEmptyKey, InboxNewChatKey, InboxSearchKey, InboxSettingsKey, InboxUnreadKey,
    InboxUpdateKey, SearchOrJumpKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::view::widgets::{
    avatar, badge_text, chat_avatar_for, filter_chip, icon_gear, icon_plus, icon_search,
};

// ---------------------------------------------------------------------------
// Counts
// ---------------------------------------------------------------------------

/// Unread chats in the Inbox or the Archive space.
pub fn space_unread(chats: &[Chat], archived: bool) -> u32 {
    chats
        .iter()
        .filter(|c| c.archived == archived && c.unread > 0)
        .count() as u32
}

/// Unread chats per network in the active space. Sums never exceed
/// [`space_unread`] (a network badge is a breakdown, not an extra count).
pub fn network_unread(chats: &[Chat], net: Network, archived: bool) -> u32 {
    chats
        .iter()
        .filter(|c| c.network == net && c.archived == archived && c.unread > 0)
        .count() as u32
}

pub fn total(chats: &[Chat], filter: InboxFilter) -> usize {
    chats.iter().filter(|c| filter.matches(c)).count()
}

pub fn unread_in(s: &AppState) -> u32 {
    s.chats
        .iter()
        .filter(|c| s.filter.matches(c) && c.unread > 0)
        .count() as u32
}

pub fn filter_title(filter: InboxFilter) -> String {
    match filter {
        InboxFilter::Dms => "Direct messages".into(),
        other => other.label(),
    }
}

fn filter_id(filter: InboxFilter) -> String {
    match filter {
        InboxFilter::All => "all".into(),
        InboxFilter::Unread => "unread".into(),
        InboxFilter::Dms => "dms".into(),
        InboxFilter::Groups => "groups".into(),
        InboxFilter::Pinned => "pinned".into(),
        InboxFilter::Archived => "archived".into(),
        InboxFilter::Network(net) => net.id().into(),
    }
}

// ---------------------------------------------------------------------------
// Header, search and chips
// ---------------------------------------------------------------------------

pub fn header(s: &AppState, sk: &Skin) -> El {
    let unread = unread_in(s);
    let count = total(&s.chats, s.filter);
    let subtitle = format!("{} · {count} chats", s.account_name);

    let mut title = row().gap(6.0).items_center().child(
        text(filter_title(s.filter))
            .font(TextStyle::new(15.0, 650.0))
            .color(sk.text),
    );
    if unread > 0 {
        title = title.child(
            el().key(InboxUnreadKey::raw().as_str())
                .h(17.0)
                .min_w(17.0)
                .px(5.0)
                .radius(8.5)
                .fill(sk.accent)
                .center()
                .transition(motion::pop_in(0.5))
                .motion(tok::motion::POP)
                .child(
                    text(unread.to_string())
                        .font(TextStyle::new(10.0, 650.0))
                        .color(Color::WHITE),
                )
                .label(format!("{unread} unread")),
        );
    }

    row()
        .w_full()
        .h(58.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .child(
            avatar(
                crate::util::hash64("Jon"),
                "Jon",
                28.0,
                Network::IMessage,
                sk,
            )
            .help("Jon · all networks"),
        )
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .clip_soft(0.0)
                .child(title)
                .child(
                    text(subtitle)
                        .font(TextStyle::new(10.5, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(
            icon_button(InboxSearchKey::raw().as_str(), icon_search(sk.dim), sk)
                // The tooltip and the search row's keycap read the table, so a
                // remapped Quick switch chord shows here (booplet-x0u.6).
                .tip(format!(
                    "Search chats ({})",
                    s.settings.shortcuts.summary(
                        crate::shortcuts::ShortcutId::Switch,
                        rune::KeyPlatform::current()
                    )
                ))
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx)),
        )
        .children(update_pill(s, sk))
        .child(
            icon_button(InboxNewChatKey::raw().as_str(), icon_plus(sk.dim), sk)
                .tip("New chat")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Open), tx)
                }),
        )
        .child(
            // The rail's gear came here when the rail went: it opens the same
            // surface as Ctrl/⌘+, so the pointer and the chord cannot drift.
            icon_button(InboxSettingsKey::raw().as_str(), icon_gear(sk.dim), sk)
                .tip("Settings")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Settings(crate::settings::SettingsMsg::Open), tx)
                }),
        )
}

/// "Restart to update" while a downloaded build waits (docs/research/
/// auto-update.md). Never mounted otherwise, so fixtures and goldens never
/// show it.
fn update_pill(s: &AppState, sk: &Skin) -> Option<El> {
    let staged = s.updates.ready()?;
    let build = staged.build;
    Some(
        el().key(InboxUpdateKey::raw().as_str())
            .h(22.0)
            .px(9.0)
            .radius(11.0)
            .center()
            .gradient(sk.accent_top, sk.accent_bottom)
            .press_scale(0.95)
            .transition(motion::pop_in(0.5))
            .motion(tok::motion::POP)
            .button()
            .label("Restart to update")
            .tip(format!("Install build {build} and reopen Booplet"))
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Update(crate::update::UpdateMsg::Restart), tx)
            })
            .child(
                text("Update")
                    .font(TextStyle::new(11.0, 650.0))
                    .color(Color::WHITE),
            ),
    )
}

fn icon_button(key: &str, icon: El, sk: &Skin) -> El {
    el().key(key)
        .size(26.0, 26.0)
        .radius(8.0)
        .center()
        .hover(sk.hover)
        .press_scale(0.9)
        .button()
        .child(icon)
}

pub fn search_row(s: &AppState, sk: &Skin) -> El {
    // The keycap is the user's Quick switch chord, not a hard-coded ⌘K.
    let jump = s.settings.shortcuts.summary(
        crate::shortcuts::ShortcutId::Switch,
        rune::KeyPlatform::current(),
    );
    row()
        .key(SearchOrJumpKey::raw())
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .radius(9.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .items_center()
        .hover(sk.hover)
        .child(icon_search(sk.faint))
        .child(
            text("Search or jump to…")
                .font(TextStyle::new(12.0, 400.0))
                .color(sk.faint)
                .grow(1.0),
        )
        .child(
            el().h(18.0)
                .px(5.0)
                .radius(5.0)
                .fill(sk.hover)
                .center()
                .child(text(jump).font(TextStyle::new(9.5, 500.0)).color(sk.dim)),
        )
        .label("Search or jump to")
        .button()
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx))
}

/// Every filter, in one wrapped compact cluster: the six Beeper states, then the
/// per-network breakdown. One row of chips instead of GTK's rail + chips (and
/// two fewer spacer lines than the old filter/net rows): at the 320 pt pane the
/// states stay on one line and the six networks take two, so the block is three
/// lines instead of the old four rows plus spacers — and nothing scrolls off
/// where a pointer or a screen reader cannot reach it.
///
/// The state chips carry no numbers: the rail's Inbox badge total is the
/// header's unread badge (on the default All view that is exactly the inbox
/// total, and in the Archive it is the archive total), while a per-chip count
/// that appears on the first archive would re-wrap this row and shift the list.
/// The network chips keep their counts — a network count is a breakdown of the
/// space total, per ux-spec §2 — and hide in the Archive, which has no
/// per-network space (GTK's per-network filters were Inbox ones too).
///
/// Only networks with something behind them are offered ([`visible_networks`]):
/// a chip that can only ever show an empty inbox is noise, and Beeper lists
/// cloud bridges the user never linked (iMessage, SMS) in its inventory anyway.
pub fn filter_chips(s: &AppState, sk: &Skin) -> El {
    let mut chips = row().w_full().px(12.0).gap(4.0).flex_wrap();
    for filter in [
        InboxFilter::All,
        InboxFilter::Unread,
        InboxFilter::Dms,
        InboxFilter::Groups,
        InboxFilter::Pinned,
        InboxFilter::Archived,
    ] {
        let active = s.filter == filter;
        chips = chips.child(
            filter_chip(&filter.label(), active, sk)
                .key(InboxChipKey::new(filter_id(filter)).as_str())
                .label(format!("Filter: {}", filter.label()))
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Filter(filter), tx)
                }),
        );
    }
    if s.filter != InboxFilter::Archived {
        let selected = match s.filter {
            InboxFilter::Network(net) => Some(net),
            _ => None,
        };
        for net in visible_networks(&s.chats, &s.accounts, selected) {
            chips = chips.child(network_chip(s, net, sk));
        }
    }
    chips
}

/// One network's chip: its badge, name and unread count. The rail's per-network
/// button used to carry this (and its disconnected mark); with the rail gone the
/// chip is the network UI, so it keeps both.
fn network_chip(s: &AppState, net: Network, sk: &Skin) -> El {
    let active = s.filter == InboxFilter::Network(net);
    let unread = network_unread(&s.chats, net, false);
    // A chip can exist with no account at all: the network's chats came from a
    // bridge the inventory does not list. Do not invent "Connected" for it —
    // the a11y label says there is no linked account instead.
    let account = s.accounts.iter().find(|a| a.network == net);
    let detail = account.map(|a| {
        a.message
            .clone()
            .unwrap_or_else(|| a.state.label().to_string())
    });
    let broken = matches!(
        account.map(|a| a.state),
        Some(AccountState::Disconnected | AccountState::LoggedOut)
    );
    let accent = tok::accent(net.accent_slot(), sk.dark);

    let mut chip = row()
        .key(InboxChipKey::new(net.id()).as_str())
        .h(26.0)
        .px(8.0)
        .gap(4.0)
        .radius(13.0)
        .items_center()
        .fill(if active {
            accent.alpha(0.16)
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if active {
                accent.alpha(0.55)
            } else {
                sk.border
            },
        )
        .hover(sk.hover)
        .press_scale(0.95)
        .label({
            let mut label = net.label().to_string();
            if unread > 0 {
                label.push_str(&format!(", {unread} unread"));
            }
            match detail {
                Some(detail) => label.push_str(&format!(", {detail}")),
                None => label.push_str(", no linked account"),
            }
            label
        })
        .motion(tok::motion::POP)
        .button()
        .child(match crate::network_marks::tile(16.0, net) {
            Some(tile) => tile,
            // `Network::Other` keeps the generated glyph (the chip's accent),
            // as the avatar badge does.
            None => badge_text(net, 10.5, accent),
        })
        .child(
            text(net.label())
                .font(TextStyle::new(12.0, if active { 600.0 } else { 500.0 }))
                .color(sk.text),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            let next = if s.filter == InboxFilter::Network(net) {
                InboxFilter::All
            } else {
                InboxFilter::Network(net)
            };
            s.update(AppMsg::Filter(next), tx);
        });
    if unread > 0 {
        // Same fixed slot as the filter chips: a digit never re-wraps the row.
        chip = chip.child(
            el().min_w(20.0).center().child(
                text(if unread > 99 {
                    "99+".to_string()
                } else {
                    unread.to_string()
                })
                .font(TextStyle::new(11.5, 650.0))
                .color(accent),
            ),
        );
    }
    if broken {
        // A red dot at the chip's trailing edge: Beeper marks a disconnected
        // network, and the chip's a11y label names the state.
        chip = chip.child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(sk.danger)
                .label("Account needs attention")
                .a11y_hidden(),
        );
    }
    chip
}

// ---------------------------------------------------------------------------
// Favourites
// ---------------------------------------------------------------------------
//
// Beeper's favourites strip is "favourite or pinned, unarchived, newest first, at
// most nine" (the rule the GTK app implemented). This model has pins and no
// separate favourite flag, so a pin *is* a favourite. The strip is a
// wrap grid (five columns at the 320 pt sidebar) rather than GTK's one scrolling
// row: every favourite is visible without a horizontal scroll gesture Rune has
// no affordance for.

/// At most nine favourite avatars, as in the GTK app.
pub const FAV_MAX: usize = 9;
/// The strip's own side padding, on both edges.
const FAV_PAD: f32 = 12.0;
const FAV_GAP: f32 = 6.0;
/// The narrowest cell the strip prefers before it drops a column.
const FAV_MIN_CELL: f32 = 54.0;

/// How many favourite cells fit a pane `pane_w` points wide. Five at the 320 pt
/// sidebar; the count grows with the pane (seven at 400), so a future narrow or
/// wide inbox reflows instead of clipping.
pub fn favourite_columns(pane_w: f32) -> usize {
    let inner = (pane_w - 2.0 * FAV_PAD).max(FAV_GAP);
    (((inner + FAV_GAP) / (FAV_MIN_CELL + FAV_GAP)).floor() as usize).clamp(1, FAV_MAX)
}

/// A cell's width in a pane `pane_w` wide with `cols` columns: the columns share
/// the inner width exactly, so the grid never overflows its pane.
pub fn favourite_cell_w(pane_w: f32, cols: usize) -> f32 {
    let cols = cols.max(1) as f32;
    let inner = (pane_w - 2.0 * FAV_PAD).max(FAV_GAP);
    ((inner - (cols - 1.0) * FAV_GAP) / cols).max(28.0)
}

const FAV_H: f32 = 56.0;

/// Typed keys for the strip. `keys.rs` is another package's file this week, so
/// the newtypes live beside their only call sites; the prefix keeps them apart
/// from every key there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FavKey(String);

impl FavKey {
    pub fn new(id: impl AsRef<str>) -> Self {
        Self(format!("fav-{}", id.as_ref()))
    }
    pub fn raw() -> Self {
        Self("fav".into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FavGridKey(String);

impl FavGridKey {
    pub fn raw() -> Self {
        Self("fav-grid".into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FavSectionKey(String);

impl FavSectionKey {
    pub fn raw() -> Self {
        Self("favourites".into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FavRowKey(String);

impl FavRowKey {
    pub fn new(n: impl AsRef<str>) -> Self {
        Self(format!("fav-row-{}", n.as_ref()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The favourites in the order the strip shows them: unarchived pins, the
/// `m.favourite` tag `order` (an unordered pin after the ordered ones, as the
/// spec and Beeper's clients do), recency as the tie-break, max nine.
pub fn favourite_chats(s: &AppState) -> Vec<&Chat> {
    let mut favs = crate::favourites::ordered_favourites(s);
    favs.truncate(FAV_MAX);
    favs
}

/// The GTK app showed favourites in the Inbox's own space only: not in the
/// Archive, and not under a per-network breakdown.
pub fn favourites_visible(s: &AppState) -> bool {
    !matches!(s.filter, InboxFilter::Archived | InboxFilter::Network(_))
        && s.chats.iter().any(|c| c.pinned && !c.archived)
}

/// A favourite's caption: the GTK app showed the name's first word, truncated,
/// so two long names cannot make neighbouring cells uneven.
fn first_word(name: &str) -> String {
    let word = name.split_whitespace().next().unwrap_or(name);
    word.chars().take(9).collect()
}

pub fn favourites(s: &AppState, sk: &Skin) -> El {
    if !favourites_visible(s) {
        return el();
    }
    let favs = favourite_chats(s);
    if favs.is_empty() {
        return el();
    }
    let ids: Vec<String> = favs.iter().map(|c| c.id.clone()).collect();
    let ids = std::rc::Rc::new(ids);
    let cols = favourite_columns(crate::app::SIDEBAR_W);
    let cell_w = favourite_cell_w(crate::app::SIDEBAR_W, cols);

    // The grid is a vertical growth stack and every line is an `animate_layout`
    // row: a new favourite grows its line open (or adds one), and the favourites
    // it passes spring to their new x instead of jumping — the horizontal half of
    // P1's keyed-row reorder animation. Pins arrive and leave from the row's own
    // presence transition (`enter_pop`), exactly like a pinned chat's row.
    let mut grid = col()
        .key(FavGridKey::raw().as_str())
        .w_full()
        .px(12.0)
        .gap(FAV_GAP)
        .growth(GrowthSpec::default());
    for (line, chunk) in ids.chunks(cols).enumerate() {
        let mut cells = row()
            .key(FavRowKey::new(line.to_string()).as_str())
            .w_full()
            .gap(FAV_GAP)
            .items_center()
            .animate_layout();
        for (i, id) in chunk.iter().enumerate() {
            if let Some(chat) = s.chat(id) {
                cells = cells.child(fav_chip(s, chat, line * cols + i, &ids, cell_w, cols, sk));
            }
        }
        grid = grid.child(cells);
    }

    col()
        .key(FavSectionKey::raw().as_str())
        .w_full()
        .pb(6.0)
        .gap(5.0)
        .transition(motion::enter_smooth())
        .child(
            row()
                .w_full()
                .px(12.0)
                .gap(7.0)
                .items_center()
                .child(
                    text("Favourites")
                        .font(TextStyle::new(11.0, 650.0))
                        .color(sk.dim),
                )
                .child(el().h(1.0).grow(1.0).min_w(0.0).fill(sk.border.alpha(0.7))),
        )
        .child(grid)
}

/// One favourite: a 38 pt avatar with the open chat's accent ring and an unread
/// dot, and the name's first word underneath.
fn fav_chip(
    s: &AppState,
    chat: &Chat,
    index: usize,
    ids: &std::rc::Rc<Vec<String>>,
    cell_w: f32,
    cols: usize,
    sk: &Skin,
) -> El {
    let selected = s.selected == chat.id;
    let unread = chat.unread > 0 && !(chat.muted && !chat.mention);
    // The drag preview: the held chip follows the pointer and paints above its
    // neighbours; the chips it passes shift by one slot so a gap opens under
    // it. `d.moved` keeps a plain click from looking like a drag.
    let dragging = s
        .fav_drag
        .as_ref()
        .is_some_and(|drag| drag.moved && drag.id == chat.id);
    let mut shift = (0.0, 0.0);
    if let Some(drag) = s.fav_drag.as_ref().filter(|drag| drag.moved) {
        if drag.id == chat.id {
            shift = (drag.dx, drag.dy);
        } else if drag.to != drag.from {
            let passes = if drag.from < drag.to {
                index > drag.from && index <= drag.to
            } else {
                index >= drag.to && index < drag.from
            };
            if passes {
                let dest = if drag.from < drag.to {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                let step_x = cell_w + FAV_GAP;
                let step_y = FAV_H + FAV_GAP;
                let (from_col, from_row) = (index % cols.max(1), index / cols.max(1));
                let (to_col, to_row) = (dest % cols.max(1), dest / cols.max(1));
                shift = (
                    (to_col as f32 - from_col as f32) * step_x,
                    (to_row as f32 - from_row as f32) * step_y,
                );
            }
        }
    }

    let mut ring = el()
        .size(38.0, 38.0)
        .radius(19.0)
        .center()
        .child(chat_avatar_for(s, chat, 34.0, sk));
    if unread {
        ring = ring.child(
            el().absolute(27.0, -1.0)
                .size(9.0, 9.0)
                .radius(4.5)
                .fill(if chat.muted { sk.faint } else { sk.accent })
                .border(1.5, sk.sidebar)
                .transition(motion::pop_in(0.4))
                .motion(tok::motion::POP)
                .a11y_hidden(),
        );
    }

    let name_color = if chat.muted {
        sk.faint
    } else if unread || selected {
        sk.text
    } else {
        sk.dim
    };
    let label = format!(
        "{}, favourite{}{}",
        chat.name,
        if unread {
            format!(", {} unread", chat.unread)
        } else {
            String::new()
        },
        if selected { ", open" } else { "" }
    );

    let mut chip = col()
        .key(FavKey::new(&chat.id).as_str())
        .w(cell_w)
        .h(FAV_H)
        .radius(10.0)
        .py(2.0)
        .gap(2.0)
        .items_center()
        .justify_center()
        .fill(if dragging {
            sk.card
        } else if selected {
            sk.text.alpha(0.07)
        } else {
            Color::TRANSPARENT
        })
        // The open chat wears the chip's own ring: a circle around a group's
        // square composite avatar would be cut at its corners, and the cell is
        // the target the user presses.
        .border(
            1.5,
            if selected {
                sk.accent
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(sk.text.alpha(0.05))
        .press_scale(0.94)
        .motion(tok::motion::SETTLE)
        .focusable(true)
        .label(label);
    if shift != (0.0, 0.0) {
        let motion: rune::Anim = if dragging {
            rune::Anim::INSTANT
        } else {
            tok::motion::SNAP.into()
        };
        chip = chip.offset_motion(motion);
        chip = chip.offset(shift.0, shift.1);
    }
    if dragging {
        chip = chip.raise().scale(1.06).shadow(
            14.0,
            34.0,
            Color::BLACK.alpha(if sk.dark { 0.5 } else { 0.25 }),
        );
    }
    let mut chip = chip
        .child(ring)
        .child(
            text(first_word(&chat.name))
                .font(TextStyle::new(9.5, if unread { 600.0 } else { 500.0 }))
                .color(name_color)
                .truncate()
                .max_w(cell_w - 4.0)
                .center(),
        )
        .on_press_tx({
            let id = chat.id.clone();
            move |s: &mut AppState, tx: &mut Tx| {
                if s.favourite_press_is_drag() {
                    // The press ended a drag; selecting would open the chat the
                    // user just reordered over.
                    return;
                }
                s.update(AppMsg::Select(id.clone()), tx);
                s.composer.focused = false;
                tx.focus(FavKey::new(&id).as_str(), false);
            }
        })
        .on_drag({
            let id = chat.id.clone();
            let ids = ids.clone();
            move |s: &mut AppState, d: &mut rune::Drag, tx: &mut Tx| match d.phase {
                rune::Phase::Down => s.update(
                    AppMsg::Favourite(crate::favourites::FavMsg::Start {
                        id: id.clone(),
                        from: index,
                    }),
                    tx,
                ),
                rune::Phase::Move => {
                    let cols = cols.max(1);
                    let step_x = cell_w + FAV_GAP;
                    let step_y = FAV_H + FAV_GAP;
                    let dcol = (d.dx / step_x).round() as i32;
                    let drow = (d.dy / step_y).round() as i32;
                    let col = (index % cols) as i32;
                    let row = (index / cols) as i32;
                    let linear = (row + drow) * cols as i32 + col + dcol;
                    let last = ids.len().saturating_sub(1) as i32;
                    let to = linear.clamp(0, last) as usize;
                    s.update(
                        AppMsg::Favourite(crate::favourites::FavMsg::Move {
                            dx: d.dx,
                            dy: d.dy,
                            to,
                        }),
                        tx,
                    )
                }
                rune::Phase::Up => s.update(
                    AppMsg::Favourite(crate::favourites::FavMsg::Drop {
                        cancelled: d.cancelled(),
                    }),
                    tx,
                ),
            }
        });
    // An arriving favourite gets the same entrance a pinned row does; this is
    // the only place the strip's cells are created, so a remount never replays it.
    chip = chip.transition(motion::enter_pop()).on_key({
        let ids = ids.clone();
        move |s: &mut AppState, e: &KeyEvent, tx: &mut Tx| fav_key(s, e, tx, &ids, index)
    });
    chip
}

/// Keyboard model for the strip: ←/→ walk the favourites (focus moves, nothing
/// opens), Enter opens the focused one, and every other key behaves like a row
/// (↑/↓ move the list cursor, a printable run reaches the composer).
fn fav_key(
    s: &mut AppState,
    e: &KeyEvent,
    tx: &mut Tx,
    ids: &std::rc::Rc<Vec<String>>,
    index: usize,
) -> bool {
    match e.key {
        Key::Enter => {
            if let Some(id) = ids.get(index) {
                s.update(AppMsg::Select(id.clone()), tx);
                true
            } else {
                false
            }
        }
        // Alt+arrow reorders the focused favourite (booplet-8af). It runs before
        // the app's Alt+↑/↓ unread walk because a focused chip owns its keys;
        // the visible table only lists the unread rows.
        Key::Left if e.mods.alt => move_fav(s, tx, ids, index, -1),
        Key::Right if e.mods.alt => move_fav(s, tx, ids, index, 1),
        Key::Up if e.mods.alt => move_fav(s, tx, ids, index, -1),
        Key::Down if e.mods.alt => move_fav(s, tx, ids, index, 1),
        Key::Left => {
            if let Some(id) = index.checked_sub(1).and_then(|n| ids.get(n)) {
                tx.focus(FavKey::new(id).as_str(), false);
            }
            true
        }
        Key::Right => {
            if let Some(id) = ids.get(index + 1) {
                tx.focus(FavKey::new(id).as_str(), false);
            }
            true
        }
        Key::Text(ref t) if t.as_str() == " " => {
            if let Some(id) = ids.get(index) {
                s.update(AppMsg::Select(id.clone()), tx);
                true
            } else {
                false
            }
        }
        _ => crate::inbox_row::list_key(s, e, tx),
    }
}

/// Alt+arrow on a focused favourite: move it one slot and keep focus on it.
fn move_fav(
    s: &mut AppState,
    tx: &mut Tx,
    ids: &std::rc::Rc<Vec<String>>,
    index: usize,
    step: i32,
) -> bool {
    let Some(id) = ids.get(index) else {
        return false;
    };
    s.update(
        AppMsg::Favourite(crate::favourites::FavMsg::MoveBy {
            id: id.clone(),
            step,
        }),
        tx,
    );
    true
}

// ---------------------------------------------------------------------------
// Empty states
// ---------------------------------------------------------------------------

pub fn empty(s: &AppState, sk: &Skin) -> El {
    let archived_any = s.chats.iter().any(|c| c.archived);
    let (title, sub, action) = match s.filter {
        InboxFilter::All if archived_any => (
            "Inbox zero".to_string(),
            "Nothing needs your attention. Archived chats are a click away.".to_string(),
            Some(("Open Archive", AppMsg::Filter(InboxFilter::Archived))),
        ),
        InboxFilter::All => (
            "No chats yet".to_string(),
            "Chats appear here once a network is connected.".to_string(),
            None,
        ),
        InboxFilter::Archived => (
            "Archive is empty".to_string(),
            "Chats you archive land here; new activity brings them back.".to_string(),
            None,
        ),
        InboxFilter::Unread => (
            "You're all caught up".to_string(),
            "No unread chats in this view.".to_string(),
            None,
        ),
        InboxFilter::Pinned => (
            "Nothing pinned".to_string(),
            "Pin the chats you keep coming back to.".to_string(),
            None,
        ),
        InboxFilter::Dms => (
            "No direct messages".to_string(),
            "One-to-one chats appear here.".to_string(),
            None,
        ),
        InboxFilter::Groups => (
            "No group chats".to_string(),
            "Chats with more than two people appear here.".to_string(),
            None,
        ),
        InboxFilter::Network(net) => (
            format!("No {} chats", net.label()),
            "This network has nothing in the current view.".to_string(),
            Some(("Show all chats", AppMsg::Filter(InboxFilter::All))),
        ),
    };

    let icon = match s.filter {
        InboxFilter::All | InboxFilter::Unread => crate::inbox_row::icon_check(sk.dim),
        InboxFilter::Archived => crate::inbox_row::icon_archive(sk.dim),
        InboxFilter::Pinned => crate::inbox_row::icon_pin(sk.dim),
        _ => crate::inbox_row::icon_inbox(sk.dim),
    };

    let mut body = col()
        .key(InboxEmptyKey::raw())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(7.0)
        .items_center()
        .justify_center()
        .transition(motion::enter_pop())
        .child(
            el().size(52.0, 52.0)
                .radius(26.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .center()
                .child(icon),
        )
        .child(
            text(title)
                .font(TextStyle::new(14.0, 600.0))
                .color(sk.text)
                .center(),
        )
        .child(
            text(sub)
                .font(TextStyle::new(11.5, 400.0))
                .color(sk.faint)
                .center()
                .wrap()
                .max_w(220.0),
        );
    if let Some((label, msg)) = action {
        body = body.child(
            el().h(28.0)
                .px(12.0)
                .radius(14.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .center()
                .hover(sk.hover)
                .press_scale(0.95)
                .label(label)
                .button()
                .child(text(label).font(TextStyle::new(11.5, 600.0)).color(sk.text))
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(msg.clone(), tx)),
        );
    }
    body
}
