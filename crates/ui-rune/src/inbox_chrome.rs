//! The inbox chrome around the list: the icon rail, the pane header, filter
//! chips, per-network chips and the empty states.
//!
//! Counts are unread *chats*, never messages, and a network count is a
//! breakdown of the space count rather than an additional badge (ux-spec §2),
//! so the numbers can never add up to more than the inbox total.

use beeper_lite_ui_model::model::{Chat, InboxFilter, Network, inbox_order};
use rune::{
    Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, row, text, tok,
};

use crate::app::{AppMsg, AppState};
use crate::keys::{InboxChipKey, InboxEmptyKey, RailNetKey, RailSpaceKey, UnreadCountKey};
use crate::motion;
use crate::theme::Skin;
use crate::view::widgets::{
    avatar, badge_text, chat_avatar_for, filter_chip, icon_plus, icon_search, network_dot,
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
// Rail
// ---------------------------------------------------------------------------

pub fn rail(s: &AppState, sk: &Skin) -> El {
    let logo = el()
        .size(26.0, 26.0)
        .radius(8.0)
        .gradient(sk.accent_top, sk.accent_bottom)
        .center()
        .child(
            text("b")
                .font(TextStyle::new(15.0, 750.0))
                .color(Color::WHITE),
        );

    let inbox_active = s.filter != InboxFilter::Archived;
    let archive_active = s.filter == InboxFilter::Archived;

    let mut c = col()
        .key(crate::keys::RailKey::raw())
        .w(crate::app::RAIL_W)
        .h_full()
        .min_h(0.0)
        .py(10.0)
        .gap(6.0)
        .items_center()
        .fill(sk.rail)
        .child(logo)
        .child(el().h(6.0))
        .child(space_button(
            RailSpaceKey::new("inbox"),
            crate::inbox_row::icon_inbox(if inbox_active { sk.text } else { sk.faint }),
            "Inbox",
            inbox_active,
            space_unread(&s.chats, false),
            sk,
            AppMsg::Filter(InboxFilter::All),
        ))
        .child(space_button(
            RailSpaceKey::new("archive"),
            crate::inbox_row::icon_archive(if archive_active { sk.text } else { sk.faint }),
            "Archive",
            archive_active,
            space_unread(&s.chats, true),
            sk,
            AppMsg::Filter(InboxFilter::Archived),
        ))
        .child(el().w(20.0).h(1.0).fill(sk.border).my(4.0));

    let mut nets = col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .gap(6.0)
        .items_center()
        .py(4.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    for net in Network::ALL {
        nets = nets.child(rail_network(s, net, sk));
    }

    c = c
        .child(nets)
        .child(
            rail_icon_button(icon_search(sk.dim))
                .label("Search chats")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx)),
        )
        .child(
            rail_icon_button(crate::view::widgets::icon_gear(sk.dim))
                .label("Settings")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Toast("Settings — package P5".into()), tx)
                }),
        )
        .child(
            avatar(
                beeper_lite_ui_model::mock::hash64("Jon"),
                "Jon",
                26.0,
                Network::IMessage,
                sk,
            )
            .help("Jon · all networks"),
        );
    c
}

fn rail_icon_button(icon: El) -> El {
    el().size(30.0, 30.0)
        .radius(9.0)
        .center()
        .press_scale(0.92)
        .child(icon)
}

fn space_button(
    key: RailSpaceKey,
    icon: El,
    label: &'static str,
    active: bool,
    unread: u32,
    sk: &Skin,
    msg: AppMsg,
) -> El {
    let mut b = el()
        .key(key.as_str())
        .size(34.0, 34.0)
        .radius(10.0)
        .center()
        .fill(if active { sk.card } else { Color::TRANSPARENT })
        .hover(if active {
            Color::TRANSPARENT
        } else {
            sk.hover.alpha(0.7)
        })
        .press_scale(0.92)
        .label(if unread > 0 {
            format!("{label}, {unread} unread")
        } else {
            label.to_string()
        })
        .child(icon)
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(msg.clone(), tx));
    if unread > 0 {
        b = b.child(count_badge(
            format!("space-{}", label.to_lowercase()),
            unread,
            if active {
                tok::accent(3, sk.dark)
            } else {
                sk.accent
            },
            sk,
            -5.0,
        ));
    }
    b
}

fn rail_network(s: &AppState, net: Network, sk: &Skin) -> El {
    let active = s.filter == InboxFilter::Network(net);
    let unread = network_unread(&s.chats, net, s.filter == InboxFilter::Archived);
    let (state, detail) = s
        .accounts
        .iter()
        .find(|a| a.network == net)
        .map(|a| {
            (
                a.state,
                a.message
                    .clone()
                    .unwrap_or_else(|| a.state.label().to_string()),
            )
        })
        .unwrap_or((
            beeper_lite_ui_model::model::AccountState::Connected,
            "Connected".into(),
        ));
    let broken = matches!(
        state,
        beeper_lite_ui_model::model::AccountState::Disconnected
            | beeper_lite_ui_model::model::AccountState::LoggedOut
    );

    let mut dot = network_dot(net, sk);
    if active {
        dot = dot.border(1.5, sk.accent);
    }
    let mut wrap = el()
        .key(RailNetKey::new(net.id()).as_str())
        .size(30.0, 30.0)
        .radius(9.0)
        .center()
        .fill(if active { sk.card } else { Color::TRANSPARENT })
        .hover(sk.hover.alpha(0.7))
        .press_scale(0.9)
        .label(format!(
            "{}, {}{}",
            net.label(),
            if unread > 0 {
                format!("{unread} unread, ")
            } else {
                String::new()
            },
            detail
        ))
        .motion(tok::motion::POP)
        .child(dot)
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            let next = if s.filter == InboxFilter::Network(net) {
                InboxFilter::All
            } else {
                InboxFilter::Network(net)
            };
            s.update(AppMsg::Filter(next), tx);
        });
    if unread > 0 {
        wrap = wrap.child(count_badge(
            format!("net-{}", net.id()),
            unread,
            sk.accent,
            sk,
            -4.0,
        ));
    }
    if broken {
        wrap = wrap.child(
            el().absolute(23.0, 20.0)
                .size(11.0, 11.0)
                .radius(5.5)
                .fill(sk.danger)
                .border(1.5, sk.rail)
                .center()
                .transition(motion::pop_in(0.4))
                .motion(tok::motion::POP)
                .child(
                    // A small × : Beeper marks a disconnected network with one.
                    el().key(UnreadCountKey::new(format!("broken-{}", net.id())).as_str())
                        .size(7.0, 7.0)
                        .child(
                            el().absolute(0.6, 2.9)
                                .w(5.8)
                                .h(1.2)
                                .radius(0.6)
                                .fill(Color::WHITE)
                                .rotate(0.785),
                        )
                        .child(
                            el().absolute(0.6, 2.9)
                                .w(5.8)
                                .h(1.2)
                                .radius(0.6)
                                .fill(Color::WHITE)
                                .rotate(-0.785),
                        )
                        .a11y_hidden(),
                )
                .a11y_hidden(),
        );
    }
    wrap
}

/// A tiny count pill pinned to an icon's top-trailing corner. `id` keeps the
/// pill's keys unique between the two spaces and each network, and the pill is
/// right-aligned to the icon (`pin`) so a three-character "99+" cannot run past
/// the 48 pt rail (QA round 1, P2-3).
fn count_badge(id: String, n: u32, fill: Color, sk: &Skin, y: f32) -> El {
    let label = if n > 99 {
        "99+".to_string()
    } else {
        n.to_string()
    };
    el().key(UnreadCountKey::new(format!("rail-{id}-{n}")).as_str())
        .pin(None, Some(y), Some(-4.0), None)
        .h(14.0)
        .min_w(14.0)
        .px(3.0)
        .radius(7.0)
        .fill(fill)
        .border(1.5, sk.rail)
        .center()
        .transition(motion::pop_in(0.5))
        .motion(tok::motion::POP)
        .child(
            text(label)
                .transition(motion::pop_in(0.5))
                .font(TextStyle::new(8.5, 700.0))
                .color(Color::WHITE)
                .a11y_hidden(),
        )
        .a11y_hidden()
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
            el().h(17.0)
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
        .gap(9.0)
        .items_center()
        .child(
            avatar(
                beeper_lite_ui_model::mock::hash64("Jon"),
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
            icon_button(icon_search(sk.dim), sk)
                .label("Search chats")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx)),
        )
        .child(
            icon_button(icon_plus(sk.dim), sk)
                .label("New chat")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Toast("New chat is not in this port yet".into()), tx)
                }),
        )
}

fn icon_button(icon: El, sk: &Skin) -> El {
    el().size(26.0, 26.0)
        .radius(8.0)
        .center()
        .hover(sk.hover)
        .press_scale(0.9)
        .child(icon)
}

pub fn search_row(s: &AppState, sk: &Skin) -> El {
    let _ = s;
    row()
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
                .child(text("⌘K").font(TextStyle::new(9.5, 500.0)).color(sk.dim)),
        )
        .label("Search or jump to")
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx))
}

pub fn filter_chips(s: &AppState, sk: &Skin) -> El {
    let mut chips = row().w_full().px(12.0).gap(5.0).flex_wrap();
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
    chips
}

pub fn network_chips(s: &AppState, sk: &Skin) -> El {
    let mut chips = row().w_full().px(12.0).gap(5.0).flex_wrap();
    for net in Network::ALL {
        let active = s.filter == InboxFilter::Network(net);
        let unread = network_unread(&s.chats, net, false);
        let mut chip = row()
            .key(InboxChipKey::new(net.id()).as_str())
            .h(24.0)
            .px(7.0)
            .gap(4.0)
            .radius(12.0)
            .items_center()
            .fill(if active {
                tok::accent(net.accent_slot(), sk.dark).alpha(0.16)
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.0,
                if active {
                    tok::accent(net.accent_slot(), sk.dark).alpha(0.55)
                } else {
                    sk.border
                },
            )
            .hover(sk.hover)
            .press_scale(0.95)
            .label(format!("{} chats", net.label()))
            .motion(tok::motion::POP)
            .child(badge_text(
                net,
                9.5,
                tok::accent(net.accent_slot(), sk.dark),
            ))
            .child(
                text(net.label())
                    .font(TextStyle::new(10.5, if active { 600.0 } else { 500.0 }))
                    .color(if active { sk.text } else { sk.dim }),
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
            chip = chip.child(
                text(if unread > 99 {
                    "99+".to_string()
                } else {
                    unread.to_string()
                })
                .font(TextStyle::new(9.5, 650.0))
                .color(tok::accent(net.accent_slot(), sk.dark)),
            );
        }
        chips = chips.child(chip);
    }
    chips
}

// ---------------------------------------------------------------------------
// Favourites
// ---------------------------------------------------------------------------
//
// Beeper's favourites strip is "favourite or pinned, unarchived, newest first, at
// most nine" (`crates/app/src/ui/inbox.rs::rebuild_favorites`). This model has
// pins and no separate favourite flag, so a pin *is* a favourite. The strip is a
// wrap grid (five columns at the 320 pt sidebar) rather than GTK's one scrolling
// row: every favourite is visible without a horizontal scroll gesture Rune has
// no affordance for.

/// At most nine favourite avatars, like GTK.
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

/// The favourites in the order the strip shows them: unarchived pins, inbox
/// order (newest real message first, the same rule the list uses), max nine.
pub fn favourite_chats(s: &AppState) -> Vec<&Chat> {
    let mut favs: Vec<&Chat> = s.chats.iter().filter(|c| c.pinned && !c.archived).collect();
    favs.sort_by(|a, b| inbox_order(a, b));
    favs.truncate(FAV_MAX);
    favs
}

/// GTK shows favourites in the Inbox's own space only: not in the Archive, and
/// not under a per-network breakdown.
pub fn favourites_visible(s: &AppState) -> bool {
    !matches!(s.filter, InboxFilter::Archived | InboxFilter::Network(_))
        && s.chats.iter().any(|c| c.pinned && !c.archived)
}

/// A favourite's caption: GTK shows the name's first word, truncated, so two
/// long names cannot make neighbouring cells uneven.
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
                cells = cells.child(fav_chip(s, chat, line * cols + i, &ids, cell_w, sk));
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
                        .font(TextStyle::new(9.5, 650.0))
                        .color(sk.faint),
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
    sk: &Skin,
) -> El {
    let selected = s.selected == chat.id;
    let unread = chat.unread > 0 && !(chat.muted && !chat.mention);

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
        .fill(if selected {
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
        .label(label)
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
                s.update(AppMsg::Select(id.clone()), tx);
                s.composer.focused = false;
                tx.focus(FavKey::new(&id).as_str(), false);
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
                .child(text(label).font(TextStyle::new(11.5, 600.0)).color(sk.text))
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(msg.clone(), tx)),
        );
    }
    body
}
