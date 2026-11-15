//! The inbox chrome around the list: the icon rail, the pane header, filter
//! chips, per-network chips and the empty states.
//!
//! Counts are unread *chats*, never messages, and a network count is a
//! breakdown of the space count rather than an additional badge (ux-spec §2),
//! so the numbers can never add up to more than the inbox total.

use beeper_lite_ui_model::model::{Chat, InboxFilter, Network};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text, tok};

use crate::app::{AppMsg, AppState};
use crate::keys::{InboxChipKey, InboxEmptyKey, RailNetKey, RailSpaceKey, UnreadCountKey};
use crate::motion;
use crate::theme::Skin;
use crate::view::widgets::{avatar, filter_chip, icon_plus, icon_search, network_dot};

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
        wrap = wrap.child(count_badge(unread, sk.accent, sk, -4.0));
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

/// A tiny count pill pinned to an icon's top-trailing corner.
fn count_badge(n: u32, fill: Color, sk: &Skin, y: f32) -> El {
    let label = if n > 99 {
        "99+".to_string()
    } else {
        n.to_string()
    };
    el().absolute(23.0, y)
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
                .key(UnreadCountKey::new(format!("rail-{n}")).as_str())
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
            .child(
                text(net.badge())
                    .font(TextStyle::new(9.0, 700.0))
                    .color(tok::accent(net.accent_slot(), sk.dark)),
            )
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
