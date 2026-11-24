//! The in-chat find bar and the global search layer.
//!
//! Two surfaces, one query. The find bar is a card that hangs under the chat
//! header with the hits of the *open* conversation; the global layer is a
//! centred card over a blurred backdrop that searches chats and messages. Both
//! are drawn from [`crate::search_state`], so a keystroke, a click on a result and
//! the arrows all go through the same `AppMsg`s a chord would.
//!
//! ## Highlighting
//!
//! Hits are painted with Rune's `TextHighlight`: a paint-only range that never
//! reshapes the text, so a query that grows or empties cannot reflow the card
//! (the rune-kit markdown renderer uses the same mechanism for search marks). The
//! ranges come from [`crate::search_hits`] as UTF-8 byte ranges into the exact
//! string being drawn, which is why the snippet and its ranges are computed
//! together.
//!
//! The timeline bubbles themselves are not highlighted: that needs a
//! `text_highlight` on the body element in `timeline_bubble.rs`, which P2 owns
//! while this package is in flight. The bar's rows are the highlight surface
//! until then, and a jump names the message it landed on (ring + count) so the
//! eye can find it.

use rune::{Color, El, TextHighlight, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::info_panel;
use crate::keys::{
    FindAllKey, FindBarKey, FindCloseKey, FindCountKey, FindEmptyKey, FindHitKey, FindInputKey,
    FindMarkKey, FindMoreKey, FindNextKey, FindPrevKey, FindProgressKey, FindStopKey,
    SearchCloseKey, SearchEmptyKey, SearchFilterKey, SearchInputKey, SearchKey, SearchRowKey,
    SearchScopeKey,
};
use crate::motion;
use crate::search_hits::Hit;
use crate::search_state::{ChatKind, IndexState, Row, Scope, SearchMsg, TimeRange};
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::view::widgets::{self, chat_avatar, icon_search};
use booplet_ui_model::model::Network;

/// The find card's widest form. Narrower chats get the chat's width minus the
/// margins, so it never hangs over the inbox.
pub const FIND_MAX_W: f32 = 420.0;
/// Rows the find card lists before it stops (the count still says the rest).
pub const FIND_ROWS: usize = 5;
/// Rows a short window lists: the card hangs under the header and must not
/// reach the composer, so a window under [`FIND_SHORT_H`] shows three.
pub const FIND_ROWS_SHORT: usize = 3;
/// The height below which the find card uses [`FIND_ROWS_SHORT`].
pub const FIND_SHORT_H: f32 = 560.0;
/// The global card's width and how many rows it lists.
pub const SEARCH_W: f32 = 580.0;
pub const SEARCH_ROWS: usize = 14;
/// The extra height the filter row takes: two lines of chips, so the row
/// calculation leaves room for it.
pub const FILTER_ROW_H: f32 = 58.0;

/// How many hit rows the find card draws in a window `h` points tall.
///
/// The one source of truth: the view draws this many rows *and* the "+ N more"
/// line subtracts the same number. The two used to disagree on short windows
/// (three rows drawn, five subtracted), so the line under-counted the hidden
/// matches (booplet-m3e).
pub fn find_rows_for(h: f32) -> usize {
    if h < FIND_SHORT_H {
        FIND_ROWS_SHORT
    } else {
        FIND_ROWS
    }
}

/// The in-chat find bar. Nothing is mounted while it is closed.
pub fn find_bar(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    // The shell's actual shape this frame (not the previous frame's width the
    // panel animation reads), so the bar sits inside a compact chat too.
    let wide = w >= crate::app::WIDE_AT;
    let left = info_panel::chat_left(wide);
    let chat_w = info_panel::chat_width(w, wide, s.info_open);
    let bar_w = (chat_w - 24.0).min(FIND_MAX_W).max(220.0);
    let x = left + chat_w - bar_w - 12.0;
    let y = info_panel::header_h(wide) + 6.0;
    // A short window shows fewer rows: the bar must never reach the composer.
    let rows = find_rows_for(h);

    let current = s.search.current_hit();
    let count = s.search.count_label();
    let field_row = row()
        .w_full()
        .h(42.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .child(icon_search(sk.dim))
        .child(
            widgets::text_input(&s.search.query, TextStyle::new(12.5, 400.0), sk)
                .key(FindInputKey::raw())
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .label("Find in conversation")
                .placeholder("Find in conversation", sk.faint)
                .caret(sk.accent, sk.accent.alpha(0.22))
                .selection_color(sk.accent.alpha(0.28))
                .on_edit(|s: &mut AppState| &mut s.search.query)
                .on_input_key(|s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx| {
                    crate::view::search::find_key(s, e, tx)
                })
                .on_input_change(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Search(SearchMsg::Changed), tx)
                }),
        )
        .child(
            text(count)
                .key(FindCountKey::raw())
                .font(TextStyle::new(10.5, 500.0))
                .color(sk.faint),
        )
        .child(chip_button(
            FindPrevKey::raw().as_str(),
            "‹",
            "Previous hit",
            sk,
            SearchMsg::Prev,
        ))
        .child(chip_button(
            FindNextKey::raw().as_str(),
            "›",
            "Next hit",
            sk,
            SearchMsg::Next,
        ))
        .child(chip_button(
            FindAllKey::raw().as_str(),
            "All chats",
            "Search every chat",
            sk,
            SearchMsg::Open,
        ))
        .child(chip_button(
            FindCloseKey::raw().as_str(),
            "✕",
            "Close the find bar",
            sk,
            SearchMsg::Close,
        ));

    // The walk's progress, and a way to stop it. The line only exists while
    // there is something to say, so a short chat's bar keeps its old height.
    let progress = s.search.progress_label();
    let mut card = col()
        .key(FindBarKey::raw())
        .absolute(x, y)
        .w(bar_w)
        .radius(12.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(14.0, 40.0, Color::BLACK.alpha(0.5))
        .transition(motion::find_bar())
        .child(field_row);

    if !progress.is_empty() {
        let mut line = row()
            .key(FindProgressKey::raw())
            .w_full()
            .h(22.0)
            .px(12.0)
            .gap(8.0)
            .items_center()
            .child(
                text(progress)
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        if s.search.searching() {
            line = line.child(chip_button(
                FindStopKey::raw().as_str(),
                "Stop",
                "Stop searching older messages",
                sk,
                SearchMsg::Stop,
            ));
        }
        card = card.child(line);
    }

    if !s.search.hits.is_empty() {
        card = card.child(el().h(1.0).w_full().fill(sk.border));
        let mut list = col().w_full().py(4.0);
        for hit in s.find_rows(rows) {
            let active = current.is_some_and(|c| c.msg_id == hit.msg_id);
            list = list.child(hit_row(sk, hit, active, bar_w));
        }
        if s.search.hits.len() > rows {
            list = list.child(
                text(format!(
                    "+ {} more in this conversation",
                    s.search.hits.len() - rows
                ))
                .key(FindMoreKey::raw())
                .font(TextStyle::new(10.0, 500.0))
                .color(sk.faint)
                .px(12.0)
                .py(4.0),
            );
        }
        card = card.child(list);
    } else if !s.search.query.text.trim().is_empty() {
        // A walk in progress has no matches *yet*: say so rather than claiming
        // the chat has none while older pages are still arriving.
        card = card.child(
            text(if s.search.searching() {
                "No matches yet — searching older messages…"
            } else {
                "No matches in this conversation"
            })
            .key(FindEmptyKey::raw())
            .font(TextStyle::new(11.0, 400.0))
            .color(sk.faint)
            .px(12.0)
            .py(8.0),
        );
    }
    card
}

/// One hit in the find bar: who said it, and a snippet with the term painted.
/// The current hit's first range carries [`FindMarkKey`], so the drawn highlight
/// is a measurable element (the count, the row fill and the mark all say "this is
/// the hit").
fn hit_row(sk: &Skin, hit: &Hit, active: bool, bar_w: f32) -> El {
    let msg_id = hit.msg_id.clone();
    let mut snippet = text(hit.snippet.clone())
        .font(TextStyle::new(11.5, 400.0))
        .color(sk.dim)
        .truncate()
        .min_w(0.0);
    if !hit.ranges.is_empty() {
        snippet = snippet.text_highlights(hit.ranges.iter().cloned().enumerate().map(|(i, r)| {
            let mark = TextHighlight::new(r, sk.accent.alpha(0.34));
            if active && i == 0 {
                mark.key(FindMarkKey::raw().as_str())
            } else {
                mark
            }
        }));
    }
    row()
        .key(FindHitKey::new(&hit.msg_id))
        .w_full()
        .h(34.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .fill(if active { sk.hover } else { Color::TRANSPARENT })
        .hover(sk.hover)
        .label(format!("Jump to {}'s message", hit.sender))
        .role("button")
        .child(
            text(hit.sender.clone())
                .font(TextStyle::new(11.0, 600.0))
                .color(sk.text)
                .max_w(bar_w * 0.28),
        )
        .child(snippet.grow(1.0))
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Search(SearchMsg::Jump(msg_id.clone())), tx)
        })
}

/// A small square/capsule button in the bar. The label is both what is drawn and
/// what a screen reader announces, so `‹` and `›` are named here.
fn chip_button(key: &str, glyph: &str, label: &str, sk: &Skin, msg: SearchMsg) -> El {
    let wide = glyph.chars().count() > 1;
    row()
        .key(key)
        .h(24.0)
        .px(if wide { 8.0 } else { 6.0 })
        .radius(8.0)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(sk.hover)
        .press_scale(0.9)
        .tip(label)
        .role("button")
        .child(
            text(glyph.to_string())
                .font(TextStyle::new(11.0, 600.0))
                .color(sk.dim)
                .a11y_hidden(),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Search(msg.clone()), tx))
}

/// Keys the find field claims. Everything else falls through to the editor, so
/// typing, ⌘A/⌘C/⌘V and the arrows that move the caret keep working: a
/// single-line field's Left/Right are the editor's, and Up/Down do nothing here.
pub fn find_key(s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if e.mods.cmd || e.mods.ctrl || e.mods.alt {
        return false;
    }
    match &e.key {
        rune::Key::Enter if e.mods.shift => {
            s.update(AppMsg::Search(SearchMsg::Prev), tx);
            true
        }
        rune::Key::Enter => {
            s.update(AppMsg::Search(SearchMsg::Next), tx);
            true
        }
        rune::Key::Escape => {
            s.update(AppMsg::Search(SearchMsg::Close), tx);
            true
        }
        _ => false,
    }
}

/// Keys the global layer's field claims: the list's arrows, Return to open and
/// Escape to close. Anything else is the editor's.
pub fn global_key(s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if e.mods.cmd || e.mods.ctrl || e.mods.alt {
        return false;
    }
    match &e.key {
        rune::Key::Down => {
            s.update(AppMsg::Search(SearchMsg::Move(1)), tx);
            true
        }
        rune::Key::Up => {
            s.update(AppMsg::Search(SearchMsg::Move(-1)), tx);
            true
        }
        rune::Key::Enter => {
            s.update(AppMsg::Search(SearchMsg::Accept), tx);
            true
        }
        rune::Key::Escape => {
            s.update(AppMsg::Search(SearchMsg::Close), tx);
            true
        }
        _ => false,
    }
}

/// The global search layer: a centred card over a blurred backdrop.
pub fn layer(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let card_w = SEARCH_W.min((w - 48.0).max(280.0));
    // The card must not run off the bottom of the window: rows are 46 pt, plus the
    // field, the scopes, the filter row (when the scope shows messages), the
    // group headers and the footer.
    let top = (h * 0.12).clamp(24.0, 140.0);
    let filters_up = s.search.scope != Scope::Chats;
    let filter_h = if filters_up { FILTER_ROW_H } else { 0.0 };
    let rows = ((h - top - 170.0 - filter_h) / 46.0).floor().max(3.0) as usize;
    let rows = rows.min(SEARCH_ROWS);
    let field_row = row()
        .w_full()
        .h(48.0)
        .px(14.0)
        .gap(9.0)
        .items_center()
        .child(icon_search(sk.dim))
        .child(
            widgets::text_input(&s.search.query, TextStyle::new(14.5, 400.0), sk)
                .key(SearchInputKey::raw())
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .label("Search chats and messages")
                .placeholder("Search chats and messages", sk.faint)
                .caret(sk.accent, sk.accent.alpha(0.25))
                .selection_color(sk.accent.alpha(0.28))
                .on_edit(|s: &mut AppState| &mut s.search.query)
                .on_input_key(|s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx| {
                    crate::view::search::global_key(s, e, tx)
                })
                .on_input_change(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Search(SearchMsg::Changed), tx)
                })
                .on_submit(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Search(SearchMsg::Accept), tx)
                }),
        )
        .child(
            el().key(SearchCloseKey::raw())
                .size(26.0, 26.0)
                .radius(13.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.88)
                .tip("Close search")
                .role("button")
                .child(
                    text("✕")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                )
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Search(SearchMsg::Close), tx)
                }),
        );

    // Scope chips: what the list covers, in one click.
    let mut scopes = row().w_full().px(12.0).pb(6.0).gap(6.0);
    for scope in Scope::ALL {
        let key = SearchScopeKey::new(scope.id());
        scopes = scopes.child(chip(
            sk,
            key.as_str(),
            scope.label(),
            format!("Search {}", scope.label().to_lowercase()),
            s.search.scope == scope,
            SearchMsg::Scope(scope),
        ));
    }
    // Filters narrow both lists (booplet-cup). They are only meaningful where
    // messages are shown, so the Chats scope keeps its old height.
    let filters = filters_up.then(|| filter_row(s, sk));

    let mut list = col().w_full().gap(1.0);
    let searching = s.search.remote.state == IndexState::Running;
    if s.search.rows.is_empty() {
        list = list.child(
            col()
                .key(SearchEmptyKey::raw())
                .w_full()
                .py(22.0)
                .items_center()
                .gap(4.0)
                .child(
                    text(if s.search.query.text.trim().is_empty() {
                        "Type to search every chat"
                    } else if searching {
                        "Searching your messages…"
                    } else if !s.search.filters_any() {
                        "Nothing matches those filters"
                    } else {
                        "Nothing matches that"
                    })
                    .font(TextStyle::new(12.5, 500.0))
                    .color(sk.dim),
                )
                .child(
                    text(if s.backend.can_search_messages() {
                        "Chats by name, and messages from every chat on this device, newest first."
                    } else if s.backend.is_live() {
                        "Searches the chats on this device and the open chat's loaded messages."
                    } else {
                        "Chats by name, people and network; messages in this chat and the recent ones."
                    })
                    .font(TextStyle::new(10.5, 400.0))
                    .color(sk.faint)
                    .wrap()
                    .max_w(card_w - 60.0),
                ),
        );
    } else {
        // The card shows one window of the list. "Search older" grows the list
        // past what fits, so the window follows the selection: the row the
        // arrows are on is always drawn, and nothing runs off the card.
        let total = s.search.rows.len();
        let first = if total <= rows {
            0
        } else {
            s.search.active.saturating_sub(rows / 2).min(total - rows)
        };
        let mut shown_chat_header = false;
        let mut shown_message_header = false;
        for (offset, row_data) in s.search.rows.iter().skip(first).take(rows).enumerate() {
            let i = first + offset;
            match row_data {
                Row::Chat(hit) => {
                    if !shown_chat_header {
                        shown_chat_header = true;
                        list = list.child(group_header(sk, "Chats"));
                    }
                    list = list.child(chat_row(s, sk, hit, i, i == s.search.active));
                }
                Row::Message(hit) => {
                    if !shown_message_header {
                        shown_message_header = true;
                        list = list.child(group_header(sk, "Messages"));
                    }
                    list = list.child(message_row(s, sk, hit, i, i == s.search.active, card_w));
                }
                Row::Older => {
                    list = list.child(older_row(sk, i, i == s.search.active, card_w));
                }
            }
        }
    }

    let card = col()
        .w(card_w)
        .max_w(card_w)
        .gap(4.0)
        .pb(8.0)
        .radius(14.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(18.0, 50.0, Color::BLACK.alpha(0.55))
        .transition(motion::switcher_card())
        .child(field_row)
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(scopes);
    let card = match filters {
        Some(filters) => card.child(filters),
        None => card,
    };
    let card = card.child(list).child(
        row()
            .w_full()
            .px(14.0)
            .pt(4.0)
            .gap(10.0)
            .child(
                text("↑↓ choose")
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint),
            )
            .child(
                text("↵ open")
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint),
            )
            .child(
                text("esc close")
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint),
            )
            .child(el().grow(1.0))
            .child(
                text({
                    #[cfg(feature = "live")]
                    {
                        if s.backend.can_send() {
                            "live"
                        } else {
                            "read-only"
                        }
                    }
                    #[cfg(not(feature = "live"))]
                    {
                        if s.backend.is_live() {
                            if s.backend.can_send() {
                                "live"
                            } else {
                                "read-only"
                            }
                        } else {
                            "mock"
                        }
                    }
                })
                .font(TextStyle::new(10.0, 500.0))
                .color(sk.faint),
            ),
    );

    el().key(SearchKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.42 } else { 0.20 }))
        .backdrop_blur(10.0)
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| {
            s.quiet(AppMsg::Search(SearchMsg::Close))
        })
        // A column, so `items_center` centres the card across the window (the
        // outer `el()` is a row, where the same call would centre vertically and
        // leave the card at the leading edge).
        .child(col().w_full().h_full().pt(top).items_center().child(card))
}

/// One chip in the scope or filter rows: the drawn text, the accessible name and
/// the message a press sends are all named here, so a chip can never be a glyph
/// with no label.
fn chip(sk: &Skin, key: &str, label: &str, a11y: String, active: bool, msg: SearchMsg) -> El {
    el().key(key)
        .h(24.0)
        .px(9.0)
        .radius(12.0)
        .center()
        .fill(if active { sk.card } else { Color::TRANSPARENT })
        .border(
            1.0,
            if active {
                sk.border
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(if active { Color::TRANSPARENT } else { sk.hover })
        .press_scale(0.95)
        .label(a11y)
        .role("button")
        .transition(motion::pop_in(0.9))
        .child(
            text(label.to_string())
                .font(TextStyle::new(10.5, if active { 600.0 } else { 500.0 }))
                .color(if active { sk.text } else { sk.dim }),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Search(msg.clone()), tx))
}

/// The network / DM-or-group / time chips under the scopes. One row, wrapped: the
/// card is 580 pt wide and a narrow window shrinks it, so three groups on one line
/// must fold instead of clipping. Every chip is a Tab stop and a press; a second
/// press on the active chip clears that filter.
fn filter_row(s: &AppState, sk: &Skin) -> El {
    let mut row_el = row().w_full().px(12.0).pb(6.0).gap(4.0).flex_wrap();

    // Networks with a chat in the inbox: a filter that can only ever return
    // nothing is not offered.
    let any_key = SearchFilterKey::new("network-any");
    row_el = row_el.child(chip(
        sk,
        any_key.as_str(),
        "Any network",
        "Any network".to_string(),
        s.search.network.is_none(),
        SearchMsg::FilterNetwork(None),
    ));
    for network in networks_present(s) {
        let key = SearchFilterKey::new(format!("network-{}", network.id()));
        row_el = row_el.child(chip(
            sk,
            key.as_str(),
            network.label(),
            format!("Only {} chats", network.label()),
            s.search.network == Some(network),
            SearchMsg::FilterNetwork(Some(network)),
        ));
    }

    for kind in ChatKind::ALL {
        let key = SearchFilterKey::new(format!("kind-{}", kind.id()));
        row_el = row_el.child(chip(
            sk,
            key.as_str(),
            kind.label(),
            format!("Filter: {}", kind.label()),
            s.search.kind == kind,
            SearchMsg::FilterKind(kind),
        ));
    }

    for time in TimeRange::ALL {
        let key = SearchFilterKey::new(format!("time-{}", time.id()));
        row_el = row_el.child(chip(
            sk,
            key.as_str(),
            time.label(),
            format!("Filter: {}", time.label()),
            s.search.time == time,
            SearchMsg::FilterTime(time),
        ));
    }
    row_el
}

/// The networks the inbox actually holds, in the rail's order. `Other` is
/// appended only when a chat is on a bridge outside the six first-class ones.
fn networks_present(s: &AppState) -> Vec<Network> {
    let mut out: Vec<Network> = Network::ALL
        .into_iter()
        .filter(|network| s.chats.iter().any(|chat| chat.network == *network))
        .collect();
    if s.chats.iter().any(|chat| chat.network == Network::Other) {
        out.push(Network::Other);
    }
    out
}

fn group_header(sk: &Skin, title: &str) -> El {
    text(title.to_uppercase())
        .font(TextStyle::new(9.5, 700.0))
        .color(sk.faint)
        .px(14.0)
        .pt(6.0)
        .pb(2.0)
}

fn chat_row(
    s: &AppState,
    sk: &Skin,
    hit: &crate::search_hits::ChatHit,
    index: usize,
    active: bool,
) -> El {
    let mut name = text(hit.name.clone())
        .font(TextStyle::new(13.0, 550.0))
        .color(sk.text)
        .truncate()
        .min_w(0.0);
    if !hit.ranges.is_empty() {
        name = name.text_highlights(
            hit.ranges
                .iter()
                .cloned()
                .map(|r| TextHighlight::new(r, sk.accent.alpha(0.34))),
        );
    }
    let mut line = row()
        .key(SearchRowKey::new(format!("chat-{}", hit.chat_id)))
        .w_full()
        .h(46.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .fill(if active { sk.hover } else { Color::TRANSPARENT })
        .label(format!("Open {}", hit.name));
    if let Some(chat) = s.chat(&hit.chat_id) {
        line = line.child(chat_avatar(chat, 26.0, sk));
    }
    line.child(
        col().grow(1.0).min_w(0.0).gap(1.0).child(name).child(
            text(hit.meta.clone())
                .font(TextStyle::new(11.0, 400.0))
                .color(sk.faint)
                .truncate(),
        ),
    )
    .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
        s.update(AppMsg::Search(SearchMsg::Pick(index)), tx)
    })
}

/// "Search older messages": the bounded index scan stopped, and this row asks
/// for the next page. It is the last row, so Return on it continues the search
/// instead of opening a chat.
fn older_row(sk: &Skin, index: usize, active: bool, card_w: f32) -> El {
    row()
        .key(SearchRowKey::new("older"))
        .w_full()
        .h(42.0)
        .px(14.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(if active { sk.hover } else { Color::TRANSPARENT })
        .hover(sk.hover)
        .label("Search older messages")
        .role("button")
        .child(icon_search(sk.dim))
        .child(
            text("Search older messages")
                .font(TextStyle::new(11.5, 500.0))
                .color(sk.accent)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .max_w(card_w - 80.0),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Search(SearchMsg::Pick(index)), tx)
        })
}

fn message_row(s: &AppState, sk: &Skin, hit: &Hit, index: usize, active: bool, card_w: f32) -> El {
    let mut snippet = text(hit.snippet.clone())
        .font(TextStyle::new(12.0, 400.0))
        .color(sk.dim)
        .truncate()
        .min_w(0.0);
    if !hit.ranges.is_empty() {
        snippet = snippet.text_highlights(
            hit.ranges
                .iter()
                .cloned()
                .map(|r| TextHighlight::new(r, sk.accent.alpha(0.34))),
        );
    }
    let when = crate::util::short_time(hit.ts, s.now);
    row()
        .key(SearchRowKey::new(format!("msg-{}", hit.msg_id)))
        .w_full()
        .h(46.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .fill(if active { sk.hover } else { Color::TRANSPARENT })
        .label(format!("Jump to this message in {}", hit.chat_name))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(
                            text(hit.chat_name.clone())
                                .font(TextStyle::new(11.0, 600.0))
                                .color(sk.text)
                                .max_w(card_w * 0.42)
                                .truncate(),
                        )
                        .child(match hit.sender.is_empty() || hit.sender == hit.chat_name {
                            true => el(),
                            false => text(hit.sender.clone())
                                .font(TextStyle::new(11.0, 400.0))
                                .color(sk.faint)
                                .truncate()
                                .min_w(0.0),
                        })
                        .child(el().grow(1.0))
                        .child(text(when).font(TextStyle::new(10.0, 400.0)).color(sk.faint)),
                )
                .child(snippet),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Search(SearchMsg::Pick(index)), tx)
        })
}
