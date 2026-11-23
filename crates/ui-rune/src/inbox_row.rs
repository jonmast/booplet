//! One inbox row: avatar, name, preview, time, unread state and hover actions.
//!
//! Everything the row shows is a pure function of `Chat` plus the app state (the
//! live composer draft, the keyboard cursor). The actions send `AppMsg`s;
//! nothing here mutates state.
//!
//! Hover is paint-only: the row is a Rune hover group and the action pill rests
//! at `group_opacity(0.0, 1.0)`. Entering or leaving a row therefore redraws
//! without committing a view pass, which is what QA round 2 (P2-1) measured
//! six times per scroll.
//!
//! Presentation follows `docs/design/ux-spec.md` §3.4: the name is bold when
//! unread, the preview is `You:`/`Sender:`/bare per core's preview rules, one
//! unread shows a dot and more show a count pill, mentions show `@`, muted chats
//! stay quiet (a grey dot only for a mention), and the row's own message carries
//! read-status checks.

use booplet_ui_model::model::{Chat, Tick};
use rune::{Color, El, Key, KeyEvent, TextStyle, Tx, col, el, row, text, tok};

use crate::app::{AppMsg, AppState};
use crate::keys::{ChatRowKey, RowActionKey, UnreadCountKey};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::util::short_time;
use crate::view::widgets::chat_avatar_for;

/// Beeper's row height. The virtual list, the scroll estimate and the row all
/// use this one number.
pub const ROW_H: f32 = 62.0;
/// The row avatar's edge in points. Favourites draw the same texture at 34.
pub const ROW_AVATAR_PT: f32 = 40.0;

/// The preview line a row shows: the live draft when there is one, otherwise
/// core's one-line preview (see `Chat::preview_line`).
pub fn preview_line(s: &AppState, chat: &Chat) -> String {
    match s.draft_text(&chat.id) {
        Some(draft) => format!("Draft: {draft}"),
        None => chat.preview_line(),
    }
}

/// Keys a focused inbox row (or the list viewport) handles. ↑/↓ move the
/// keyboard cursor, Enter opens it, Home/End jump to the ends, and a printable
/// run goes to the composer so clicking the list never makes typing feel dead.
///
/// Menu / Shift+F10 open the row's own menu here rather than in the shortcut
/// table: Rune routes a focused control's `on_key` before the window's, so the
/// list wins the key over the table's message-menu row (booplet-x0u).
pub fn list_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    if matches!(e.key, Key::ContextMenu)
        && !e.mods.cmd
        && !e.mods.ctrl
        && !e.mods.alt
        && !e.mods.logo
    {
        let id = s
            .cursor
            .clone()
            .or_else(|| (!s.selected.is_empty()).then(|| s.selected.clone()));
        if let Some(id) = id {
            s.update(AppMsg::RowMenu(Some(id)), tx);
            return true;
        }
        return false;
    }
    if e.key == Key::Function(10) && e.mods.shift && !e.mods.cmd && !e.mods.ctrl && !e.mods.alt {
        let id = s
            .cursor
            .clone()
            .or_else(|| (!s.selected.is_empty()).then(|| s.selected.clone()));
        if let Some(id) = id {
            s.update(AppMsg::RowMenu(Some(id)), tx);
            return true;
        }
        return false;
    }
    match e.key {
        Key::Down => {
            s.update(AppMsg::Cursor(1), tx);
            true
        }
        Key::Up => {
            s.update(AppMsg::Cursor(-1), tx);
            true
        }
        Key::Enter => {
            s.update(AppMsg::OpenCursor, tx);
            true
        }
        Key::Home => {
            s.update(AppMsg::Cursor(-10_000), tx);
            true
        }
        Key::End => {
            s.update(AppMsg::Cursor(10_000), tx);
            true
        }
        Key::Text(ref t) if !t.is_empty() && !e.mods.cmd && !e.mods.alt => {
            s.type_into_composer(t, tx);
            true
        }
        _ => false,
    }
}

pub fn chat_row(s: &AppState, chat: &Chat, sk: &Skin) -> El {
    let id = chat.id.clone();
    let unread = chat.unread > 0;
    let selected = chat.id == s.selected;
    let cursored = s.cursor.as_deref() == Some(chat.id.as_str()) && !selected;
    let draft = s.draft_text(&chat.id).is_some() || chat.draft;

    let time = if chat.ts > 0 {
        short_time(chat.ts, s.now)
    } else {
        // A chat with no real message yet has no time (it sorts last).
        String::new()
    };

    let preview_color = if draft {
        sk.accent
    } else if unread {
        if chat.muted { sk.faint } else { sk.text }
    } else {
        sk.dim
    };

    let mut top = row().w_full().gap(6.0).items_center().child(
        text(chat.name.clone())
            .font(TextStyle::new(13.5, if unread { 600.0 } else { 500.0 }))
            .color(if chat.muted { sk.dim } else { sk.text })
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if chat.pinned {
        top = top.child(icon_pin(if unread { sk.dim } else { sk.faint }));
    }
    if chat.muted {
        top = top.child(icon_bell_off(sk.faint));
    }
    top = top.child(
        text(time)
            .font(TextStyle::new(11.0, if unread { 500.0 } else { 400.0 }))
            .color(if unread { sk.dim } else { sk.faint }),
    );

    let draft_flag = draft;
    let preview_style = TextStyle::new(12.0, 400.0);
    let mut bottom = row().w_full().gap(5.0).items_center().child(
        text(preview_line(s, chat))
            .font(if draft_flag {
                preview_style.italic()
            } else {
                preview_style
            })
            .color(preview_color)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if let Some(glyph) = tick_glyph(chat, sk) {
        bottom = bottom.child(glyph);
    }
    if let Some(badge) = unread_badge(chat, sk) {
        bottom = bottom.child(badge);
    }

    // The name row's weight change and the badge's width change must not shove
    // the timestamp and preview around; the row springs its horizontal layout.
    let body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .animate_layout()
        .child(top)
        .child(bottom);

    let fill = if selected {
        // A selected row reads as a shade above unread, not below it: the
        // theme's hover colour is itself translucent, so alpha it explicitly.
        sk.text.alpha(0.085)
    } else if unread {
        sk.text.alpha(0.032)
    } else {
        Color::TRANSPARENT
    };

    // One 3 pt slot on every row: the unread/selection bar. Laying it out in
    // flow (rather than absolutely) means it cannot be clipped by the viewport,
    // and because every row has the slot, toggling it never shifts the text.
    let bar = el()
        .w(3.0)
        .h(24.0)
        .radius(1.5)
        .fill(if selected {
            sk.accent
        } else if unread && !chat.muted {
            sk.accent.alpha(0.55)
        } else {
            Color::TRANSPARENT
        })
        .motion(tok::motion::SETTLE);

    let mut r = row()
        .h(ROW_H)
        .w_full()
        .pl(7.0)
        .pr(10.0)
        .gap(8.0)
        .items_center()
        .radius(10.0)
        .fill(fill)
        .hover(if selected {
            Color::TRANSPARENT
        } else {
            sk.text.alpha(0.05)
        })
        // A hover group lights the action pill without a state change: the
        // pointer moving across rows is paint-only (QA round 2, P2-1).
        .hover_group()
        // Colour and unread-state changes settle instead of snapping.
        .motion(tok::motion::SETTLE)
        .child(bar)
        .child(chat_avatar_for(s, chat, ROW_AVATAR_PT, sk))
        .child(body);

    if cursored {
        // The keyboard cursor, drawn only when it is not the open chat (the
        // open chat already carries the selection treatment).
        r = r.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(10.0)
                .border(1.0, sk.accent.alpha(0.55)),
        );
    }
    // Always mounted, resting at zero opacity: `group_opacity` reveals it as a
    // paint step and Rune keeps a zero-opacity subtree out of hit testing, so a
    // press at rest reaches the row, never an unseen action.
    r = r.child(actions(chat, sk).group_opacity(0.0, 1.0));

    let mention = if chat.mention { ", mentions you" } else { "" };
    r = r
        .label(format!(
            "{}, {} — {}{}{}",
            chat.name,
            chat.network.label(),
            if unread {
                format!("{} unread, ", chat.unread)
            } else {
                String::new()
            },
            preview_line(s, chat),
            mention
        ))
        // A row owns its keyboard: a press focuses it and ↑/↓ walk the list even
        // though the rows themselves are virtual and only a window of them exists.
        .focusable(true)
        // One Tab stop for the list, not one per row: arrows walk the rows
        // (NSOutlineView), and Tab leaves the list for the timeline.
        .tab_index(-1)
        .no_focus_ring()
        .on_key(list_key)
        .on_middle_press({
            let id = id.clone();
            move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Archive(id.clone()), tx)
        })
        // The Menu key / Shift+F10 and a right-click on a focused row open the
        // row's own menu. Rune's secondary gesture resolves the focused row, so
        // this is also the keyboard path that needs no focus bookkeeping here.
        .on_secondary_press({
            let id = id.clone();
            move |s: &mut AppState, _p: rune::PointerPress, tx: &mut Tx| {
                s.update(AppMsg::RowMenu(Some(id.clone())), tx)
            }
        })
        .on_press_tx({
            let id = id.clone();
            move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Select(id.clone()), tx);
                // A press puts keyboard focus on the row, so ↑/↓ walk the list from
                // where the user clicked. Clearing the composer's model focus is
                // what lets the row win: a field focused through its model in the
                // same change takes focus over a `Tx::focus` request.
                s.composer.focused = false;
                tx.focus(ChatRowKey::new(&id).as_str(), false);
            }
        });
    // P1's last gap: a chat that arrived while the window was open enters at the
    // list's edge. The virtual list mounts an inserted row at full height (its
    // growth is settled, not zero), so the row's own slide-and-fade is what the
    // user sees. Rune cuts a virtual row's remount on scroll, and only an id in
    // `fresh_rows` gets this, so history and flips between filters stay still.
    if s.fresh_rows.contains(&chat.id) {
        r = r.transition(motion::enter_pop());
    }
    r
}

/// Beeper's unread badge: a count pill, a dot for one, `@` for a mention, and
/// silence for a muted chat unless it mentions you.
fn unread_badge(chat: &Chat, sk: &Skin) -> Option<El> {
    if chat.unread == 0 {
        return None;
    }
    if chat.muted && !chat.mention {
        // Muted chats make no count noise; mentions still get a quiet dot.
        return None;
    }
    if chat.mention {
        return Some(pill(
            "@".into(),
            chat.unread,
            chat.mention,
            if chat.muted {
                sk.faint
            } else {
                crate::theme::mention_fill(sk.dark)
            },
        ));
    }
    if chat.unread == 1 {
        return Some(dot(sk.accent));
    }
    Some(pill(
        if chat.unread > 99 {
            "99+".to_string()
        } else {
            chat.unread.to_string()
        },
        chat.unread,
        false,
        sk.accent,
    ))
}

/// A dot for exactly one unread chat.
fn dot(color: Color) -> El {
    el().size(8.0, 8.0)
        .radius(4.0)
        .fill(color)
        .transition(motion::pop_in(0.4))
        .motion(tok::motion::POP)
        .a11y_hidden()
}

/// A count pill. The number is keyed, so a new count mounts with a small pop
/// while the pill's width springs (the row is `animate_layout`).
fn pill(label: String, count: u32, mention: bool, fill: Color) -> El {
    el().h(18.0)
        .min_w(18.0)
        .px(5.0)
        // A mention is a squircle with an `@`, not a round count: shape as well
        // as colour separates it from the unread pill.
        .radius(if mention { 5.0 } else { 9.0 })
        .fill(fill)
        .center()
        .animate_layout()
        .child(
            text(label)
                .key(UnreadCountKey::new(format!("{count}-{mention}")).as_str())
                .transition(motion::pop_in(0.55))
                .motion(tok::motion::POP)
                .font(TextStyle::new(10.5, 650.0))
                .color(Color::WHITE)
                .a11y_hidden(),
        )
        .label(format!("{count} unread"))
}

/// Read-status checks for the chat's own last message (§3.4).
fn tick_glyph(chat: &Chat, sk: &Skin) -> Option<El> {
    let (glyph, color) = match chat.tick {
        Tick::None => return None,
        Tick::Sending => ("◷", sk.faint),
        Tick::Sent => ("✓", sk.faint),
        Tick::Delivered => ("✓✓", sk.dim),
        // Black checks on the light theme, white on the dark one — Beeper
        // stopped colouring read receipts blue.
        Tick::Read => ("✓✓", sk.text),
        Tick::Failed => ("!", sk.danger),
    };
    let key = format!("{:?}", chat.tick).to_lowercase();
    Some(
        text(glyph)
            .key(UnreadCountKey::new(format!("tick-{key}")).as_str())
            .transition(motion::pop_in(0.6))
            .motion(tok::motion::POP)
            .font(TextStyle::new(10.0, 600.0))
            .color(color)
            .a11y_hidden(),
    )
}

/// The four hover actions a row offers. Its label is state-aware (Pin/Unpin,
/// Mute/Unmute, Archive/Move to Inbox), and the same string is the tooltip and
/// the accessible name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Archive,
    Pin,
    Mute,
    MarkUnread,
}

impl RowAction {
    pub const ALL: [RowAction; 4] = [
        RowAction::Archive,
        RowAction::Pin,
        RowAction::Mute,
        RowAction::MarkUnread,
    ];

    /// The suffix [`RowActionKey`] uses, so tests and the view agree.
    pub fn key_suffix(self) -> &'static str {
        match self {
            RowAction::Archive => "archive",
            RowAction::Pin => "pin",
            RowAction::Mute => "mute",
            RowAction::MarkUnread => "unread",
        }
    }

    /// What the action does to `chat` next, in the row's words.
    pub fn label(self, chat: &Chat) -> &'static str {
        match self {
            RowAction::Archive if chat.archived => "Move to Inbox",
            RowAction::Archive => "Archive",
            RowAction::Pin if chat.pinned => "Unpin",
            RowAction::Pin => "Pin",
            RowAction::Mute if chat.muted => "Unmute",
            RowAction::Mute => "Mute",
            RowAction::MarkUnread => "Mark unread",
        }
    }
}

/// The hover actions Beeper reveals at a row's trailing edge. They sit above
/// the timestamp in a small pill, so the row's text never reflows.
fn actions(chat: &Chat, sk: &Skin) -> El {
    let id = chat.id.clone();
    let archive_icon = if chat.archived {
        icon_inbox(sk.dim)
    } else {
        icon_archive(sk.dim)
    };

    let archive = {
        let id = id.clone();
        action_button(
            RowActionKey::new(format!("{id}-{}", RowAction::Archive.key_suffix())),
            archive_icon,
            RowAction::Archive.label(chat),
            sk,
            move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Archive(id.clone()), tx),
        )
    };
    let pin = {
        let id = id.clone();
        action_button(
            RowActionKey::new(format!("{id}-{}", RowAction::Pin.key_suffix())),
            icon_pin(sk.dim),
            RowAction::Pin.label(chat),
            sk,
            move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Pin(id.clone()), tx),
        )
    };
    let mute = {
        let id = id.clone();
        action_button(
            RowActionKey::new(format!("{id}-{}", RowAction::Mute.key_suffix())),
            icon_bell_off(sk.dim),
            RowAction::Mute.label(chat),
            sk,
            move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Mute(id.clone()), tx),
        )
    };
    let mark = {
        let id = id.clone();
        action_button(
            RowActionKey::new(format!("{id}-{}", RowAction::MarkUnread.key_suffix())),
            icon_unread(sk.dim),
            RowAction::MarkUnread.label(chat),
            sk,
            move |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::MarkUnread(id.clone()), tx),
        )
    };

    el().pin(None, Some(16.0), Some(0.0), None)
        .h(30.0)
        .px(3.0)
        .radius(8.0)
        .fill(sk.sidebar)
        .border(1.0, sk.border)
        .shadow(3.0, 10.0, Color::BLACK.alpha(0.22))
        .gap(1.0)
        .items_center()
        .transition(motion::pop_in(0.92))
        .motion(tok::motion::POP)
        .child(archive)
        .child(pin)
        .child(mute)
        .child(mark)
}

fn action_button(
    key: RowActionKey,
    icon: El,
    label: &'static str,
    sk: &Skin,
    f: impl Fn(&mut AppState, &mut Tx) + 'static,
) -> El {
    el().key(key.as_str())
        // The pill is hover-only: its keyboard path is the row's context menu
        // (Menu / Shift+F10), so it must not add four Tab stops per row.
        .tab_index(-1)
        .size(23.0, 23.0)
        .radius(6.0)
        .center()
        .hover(sk.hover)
        .press_scale(0.88)
        .tip(label)
        .button()
        .child(icon)
        .on_press_tx(f)
}

// ---------------------------------------------------------------------------
// Small drawn glyphs (there is no icon font, and a drawn glyph is crisp at 13 pt)
// ---------------------------------------------------------------------------

pub fn icon_pin(color: Color) -> El {
    el().size(11.0, 12.0)
        .child(
            el().absolute(1.0, 0.0)
                .w(9.0)
                .h(2.2)
                .radius(1.1)
                .fill(color),
        )
        .child(
            el().absolute(2.2, 2.4)
                .w(6.6)
                .h(5.6)
                .radius(1.8)
                .fill(color),
        )
        .child(
            el().absolute(4.9, 7.4)
                .w(1.3)
                .h(4.2)
                .radius(0.65)
                .fill(color),
        )
        .a11y_hidden()
}

pub fn icon_bell_off(color: Color) -> El {
    el().size(12.0, 12.0)
        .child(
            el().absolute(1.6, 2.0)
                .size(8.4, 7.2)
                .radius(4.2)
                .border(1.4, color),
        )
        .child(
            el().absolute(5.2, 9.4)
                .w(2.2)
                .h(1.4)
                .radius(0.7)
                .fill(color),
        )
        .child(
            el().absolute(-0.6, 5.4)
                .w(13.2)
                .h(1.4)
                .radius(0.7)
                .fill(color)
                .rotate(-0.72),
        )
        .a11y_hidden()
}

pub fn icon_archive(color: Color) -> El {
    el().size(13.0, 13.0)
        .child(
            el().absolute(0.0, 2.0)
                .w(13.0)
                .h(3.0)
                .radius(1.0)
                .border(1.3, color),
        )
        .child(
            el().absolute(1.2, 5.0)
                .w(10.6)
                .h(7.0)
                .radius(1.2)
                .border(1.3, color),
        )
        .a11y_hidden()
}

pub fn icon_inbox(color: Color) -> El {
    el().size(13.0, 13.0)
        .child(
            el().absolute(0.0, 0.0)
                .w(13.0)
                .h(13.0)
                .radius(2.5)
                .border(1.3, color),
        )
        .child(el().absolute(0.0, 7.0).w(13.0).h(1.3).fill(color))
        .a11y_hidden()
}

pub fn icon_unread(color: Color) -> El {
    el().size(13.0, 12.0)
        .child(
            el().absolute(0.0, 1.6)
                .w(13.0)
                .h(9.0)
                .radius(2.0)
                .border(1.4, color),
        )
        .child(
            el().absolute(1.6, 3.2)
                .w(6.6)
                .h(1.4)
                .radius(0.7)
                .fill(color)
                .rotate(0.62),
        )
        .child(
            el().absolute(5.2, 3.2)
                .w(6.6)
                .h(1.4)
                .radius(0.7)
                .fill(color)
                .rotate(-0.62),
        )
        .a11y_hidden()
}

/// A check glyph for the empty states (`inbox zero`), drawn from two bars.
pub fn icon_check(color: Color) -> El {
    el().size(16.0, 14.0)
        .child(
            el().absolute(1.0, 6.6)
                .w(6.4)
                .h(2.2)
                .radius(1.1)
                .fill(color)
                .rotate(0.72),
        )
        .child(
            el().absolute(5.2, 5.2)
                .w(10.6)
                .h(2.2)
                .radius(1.1)
                .fill(color)
                .rotate(-0.78),
        )
        .a11y_hidden()
}

pub fn icon_chevron(color: Color) -> El {
    el().size(9.0, 6.0)
        .child(
            el().absolute(0.0, 2.2)
                .w(6.0)
                .h(1.4)
                .radius(0.7)
                .fill(color)
                .rotate(0.7),
        )
        .child(
            el().absolute(4.4, 2.2)
                .w(6.0)
                .h(1.4)
                .radius(0.7)
                .fill(color)
                .rotate(-0.7),
        )
        .a11y_hidden()
}
