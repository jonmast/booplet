//! The chat info surface: profile, actions, participants and shared media.
//!
//! One element in two shapes ([`crate::info_panel::docked`]): a 300 pt column at
//! the window's trailing edge on a desktop window, the whole window on a narrow
//! one. The shell reserves the docked width beside the conversation
//! ([`crate::info_panel::dock`]), so docking shrinks the chat instead of covering
//! its composer; as a sheet it paints over everything, and the shell's toast
//! stack still paints last.
//!
//! The three actions go through the *same* `AppMsg`s the inbox row's actions use
//! (mute, pin, archive), so a live account's read-only refusal is one toast in
//! one place rather than a second policy here. The rows are drawn dimmed while a
//! backend is read-only, which is what "disabled on live" looks like before the
//! press; the press still explains itself.
//!
//! Shared media is what this build has loaded: a mock row carries real
//! procedural pixels (`Msg::photo`), a live row draws the timeline's thumbnail
//! when its texture is resident, and anything else is a placeholder in the
//! attachment's own shape. Pressing any tile opens the lightbox, which fetches
//! the full blob (a live row had no photo to gate that on — the old stub toast
//! is gone). The `+ N more` line counts what the page does not show, so the grid
//! never claims to be the whole chat.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{Color, El, GrowthSpec, ScrollSpec, SurfaceFit, TextStyle, Tx, col, el, row, text, tok};

use booplet_ui_model::model::{Media, Member};

use crate::app::{AppMsg, AppState};
use crate::inbox_row::{icon_archive, icon_bell_off, icon_inbox, icon_pin};
use crate::info_panel::{self, INFO_AVATAR_PT, InfoMsg, PEOPLE_PLAIN_MAX, PERSON_H};
use crate::keys::{
    InfoArchiveKey, InfoBadgeKey, InfoCloseKey, InfoFindKey, InfoLeaveKey, InfoMediaKey,
    InfoMediaMoreKey, InfoMuteKey, InfoPanelKey, InfoPeopleKey, InfoPersonKey, InfoPinKey,
    InfoReloadKey,
};
use crate::motion;
use crate::search_state::SearchMsg;
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::view::widgets::{chat_avatar, icon_back, icon_search, member_avatar};

/// The surface's header height.
pub const HEAD_H: f32 = 52.0;

/// The way in: a small round `i` at the conversation's top trailing corner, just
/// under the chat header.
///
/// It is mounted **inside** the conversation column (`view::view`) rather than on
/// the root, so it belongs to that page: in the compact two-page stack it is not
/// mounted while the inbox is the visible page. The root-mounted version painted
/// over the inbox search field and opened info for the off-screen chat (QA round
/// 3, P2-4). The header itself belongs to P2 (`view/timeline.rs`), and adding a
/// button there would mean editing a package's file while it is in flight, so the
/// affordance sits at the position a header control would take. It disappears
/// while the find bar occupies that corner (opening one closes the other). P7 can
/// also give it a chord: `AppMsg::Info(InfoMsg::Toggle)`.
///
/// `w` is the window width. The x is relative to the conversation column this
/// element is a child of, so the button travels with the page instead of with the
/// window.
pub fn toggle_button(s: &AppState, sk: &Skin, w: f32) -> El {
    let wide = w >= crate::app::WIDE_AT;
    let chat_w = info_panel::chat_width(w, wide, s.info_open);
    el().key(crate::keys::InfoToggleKey::raw())
        .absolute(chat_w - 40.0, info_panel::header_h(wide) + 8.0)
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(2.0, 10.0, Color::BLACK.alpha(0.28))
        .hover(sk.hover)
        .press_scale(0.9)
        .tip("Chat info")
        .role("button")
        .child(
            el().size(14.0, 14.0)
                .child(
                    text("i")
                        .font(TextStyle::new(11.5, 700.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                )
                .center(),
        )
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Info(InfoMsg::Toggle), tx))
}

pub fn surface(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    // The window *this* frame, for the height, but the last drawn width for the
    // panel's rect: see `info_panel::frame_width`. That one-frame deferral is what
    // lets the rect spring between dock and sheet instead of landing on the
    // resize frame, which Rune lays out instantly.
    let panel_w = info_panel::frame_width(s, w);
    let docked = info_panel::docked(panel_w);
    let (x, pw) = if docked {
        (panel_w - info_panel::INFO_W, info_panel::INFO_W)
    } else {
        (0.0, panel_w)
    };
    let mut panel = col()
        .key(InfoPanelKey::raw())
        .absolute(x, 0.0)
        .w(pw)
        .h(h)
        .min_w(0.0)
        .fill(sk.sidebar)
        // The layout spring is what carries the dock↔sheet change across the
        // breakpoint: one element, a new rect.
        .motion(tok::motion::REFLOW)
        .transition(motion::info_panel());
    if docked {
        // A sheet is the whole window; a dock needs its own edge.
        panel = panel.child(el().absolute(0.0, 0.0).w(1.0).h_full().fill(sk.border));
    }
    panel
        .child(header(s, sk, docked))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(body(s, sk, pw))
}

fn header(s: &AppState, sk: &Skin, docked: bool) -> El {
    let mut bar = row().w_full().h(HEAD_H).px(14.0).items_center().gap(8.0);
    if !docked {
        // A sheet covers the chat, so it needs a way back that is not only the ✕.
        bar = bar.child(
            el().size(28.0, 28.0)
                .radius(14.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.9)
                .tip("Back to the conversation")
                .role("button")
                .child(icon_back(sk.dim))
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Info(InfoMsg::Close), tx)
                }),
        );
    }
    bar = bar.child(
        text("Chat info")
            .font(TextStyle::new(14.0, 650.0))
            .color(sk.text)
            .grow(1.0),
    );
    if s.backend.is_live() && !s.can_write() {
        bar = bar.child(
            el().key(InfoBadgeKey::raw())
                .h(20.0)
                .px(8.0)
                .radius(10.0)
                .center()
                .fill(sk.card)
                .border(1.0, sk.border)
                .label("This build cannot change a live account")
                .child(
                    text("Read-only")
                        .font(TextStyle::new(9.5, 600.0))
                        .color(sk.dim),
                ),
        );
    }
    bar.child(
        el().key(InfoCloseKey::raw())
            .size(26.0, 26.0)
            .radius(13.0)
            .center()
            .hover(sk.hover)
            .press_scale(0.88)
            .tip("Close chat info")
            .role("button")
            .child(
                text("✕")
                    .font(TextStyle::new(12.0, 600.0))
                    .color(sk.dim)
                    .a11y_hidden(),
            )
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Info(InfoMsg::Close), tx)
            }),
    )
}

fn body(s: &AppState, sk: &Skin, pw: f32) -> El {
    let Some(chat) = s.selected_chat() else {
        return col().grow(1.0).px(16.0).py(16.0).child(
            text("Open a chat to see who is in it")
                .font(TextStyle::new(12.0, 400.0))
                .color(sk.faint),
        );
    };
    // A docked panel is 300 pt and uses all of it. A sheet can be much wider;
    // a 520 pt column centred in it keeps rows readable and stops the action
    // switches from sitting a window away from their labels.
    let content = pw.min(560.0);
    let pad = ((pw - content) * 0.5).max(14.0);
    let inner = (pw - pad * 2.0).max(0.0);
    let mut stack = col().w_full().gap(14.0);

    // -- profile ---------------------------------------------------------
    stack = stack.child(
        col()
            .w_full()
            .items_center()
            .gap(6.0)
            .py(8.0)
            .child(chat_avatar(chat, 64.0, sk))
            .child(
                text(chat.name.clone())
                    .font(TextStyle::new(15.0, 650.0))
                    .color(sk.text),
            )
            .child(
                text(if chat.is_dm {
                    format!("{} · direct message", chat.network.label())
                } else {
                    format!("{} · {} people", chat.network.label(), chat.members)
                })
                .font(TextStyle::new(11.0, 400.0))
                .color(sk.faint),
            ),
    );

    // -- actions ---------------------------------------------------------
    // A read-only live build draws the rows dimmed and routes a press so the one
    // refusal message explains itself (it is the same message the inbox row's
    // actions raise). The write build leaves them enabled.
    let read_only = s.backend.is_live() && !s.can_write();
    stack = stack.child(section(sk, "Actions")).child(
        col()
            .w_full()
            .gap(2.0)
            .child(toggle_row(
                InfoMuteKey::raw().as_str(),
                icon_bell_off(sk.dim),
                if chat.muted {
                    "Unmute notifications"
                } else {
                    "Mute notifications"
                },
                chat.muted,
                read_only,
                sk,
                AppMsg::Mute(chat.id.clone()),
            ))
            .child(toggle_row(
                InfoPinKey::raw().as_str(),
                icon_pin(sk.dim),
                if chat.pinned {
                    "Unpin from top"
                } else {
                    "Pin to top"
                },
                chat.pinned,
                read_only,
                sk,
                AppMsg::Pin(chat.id.clone()),
            ))
            .child(action_row(
                InfoArchiveKey::raw().as_str(),
                if chat.archived {
                    icon_inbox(sk.dim)
                } else {
                    icon_archive(sk.dim)
                },
                if chat.archived {
                    "Move to Inbox"
                } else {
                    "Archive"
                },
                read_only,
                sk,
                AppMsg::Archive(chat.id.clone()),
            ))
            .child(action_row(
                InfoLeaveKey::raw().as_str(),
                text("←").font(TextStyle::new(15.0, 500.0)).color(sk.dim),
                "Leave chat",
                read_only,
                sk,
                AppMsg::Leave(chat.id.clone()),
            ))
            .child(action_row(
                InfoFindKey::raw().as_str(),
                icon_search(sk.dim),
                "Find in conversation",
                false,
                sk,
                AppMsg::Search(SearchMsg::FindInChat),
            ))
            .child(action_row(
                InfoReloadKey::raw().as_str(),
                text("⟳").font(TextStyle::new(14.0, 500.0)).color(sk.dim),
                "Reload history",
                false,
                sk,
                AppMsg::ReloadHistory(chat.id.clone()),
            )),
    );

    // -- participants ----------------------------------------------------
    let people = info_panel::people(chat, &s.members);
    let mut list = col().w_full().gap(2.0);
    if people.is_empty() {
        list = list.child(empty_line(
            sk,
            "The member list appears after the room finishes syncing.",
        ));
    } else if people.members.len() > PEOPLE_PLAIN_MAX {
        // A long roster is a virtual list in the panel's own scroll: only the
        // rows on screen are built, so a 500-member room opens like a 5-member
        // one. Rows are keyed by user id (two people can share a display name).
        let members = Rc::new(people.members);
        let keys = Rc::clone(&members);
        let rows = Rc::clone(&members);
        let sk_c = sk.clone();
        list = list.child(
            col()
                .key(InfoPeopleKey::raw())
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    members.len(),
                    PERSON_H,
                    move |_: &AppState, i| {
                        Cow::Owned(
                            InfoPersonKey::new(
                                keys.get(i).map(|m| m.user_id.as_str()).unwrap_or(""),
                            )
                            .into(),
                        )
                    },
                    move |s: &AppState, i| match rows.get(i) {
                        Some(member) => person_row(s, member, &sk_c),
                        None => el(),
                    },
                ),
        );
    } else {
        for member in &people.members {
            list = list.child(person_row(s, member, sk));
        }
    }
    if people.more > 0 {
        list = list.child(
            text(format!(
                "+ {} other member{}",
                people.more,
                if people.more == 1 { "" } else { "s" }
            ))
            .font(TextStyle::new(11.0, 500.0))
            .color(sk.dim),
        );
    }
    stack = stack.child(section(sk, "Participants")).child(list);

    // -- shared media ----------------------------------------------------
    let media = s.info_media_tiles();
    let mut grid = col().w_full().gap(6.0);
    if media.is_empty() {
        grid = grid.child(empty_line(
            sk,
            "Photos and videos from this chat appear here.",
        ));
    } else {
        // Fill the column: three across in the dock, up to six on a wide sheet.
        let cols = ((inner / 96.0).floor() as usize).clamp(3, 6);
        let cols_f = cols as f32;
        let tile = ((inner - 6.0 * (cols_f - 1.0)) / cols_f)
            .floor()
            .clamp(56.0, 110.0);
        for chunk in media.chunks(cols) {
            let mut line = row().w_full().gap(6.0);
            for item in chunk {
                line = line.child(tile_of(s, sk, item, tile));
            }
            grid = grid.child(line);
        }
    }
    // The walk's continuation. While a page is arriving the row is a plain line
    // (no spinner: the grid fills underneath it), and once a page lands it is
    // the "Load more" button. A panel with no pass (a scene, a fixture) never
    // shows it.
    if s.info_media.started && s.info_media.chat_id == s.selected {
        if s.info_media.running {
            grid = grid.child(
                text("Loading older media…")
                    .font(TextStyle::new(11.0, 500.0))
                    .color(sk.dim),
            );
        } else if !s.info_media.at_start {
            grid = grid.child(
                row()
                    .key(InfoMediaMoreKey::raw())
                    .w_full()
                    .h(30.0)
                    .items_center()
                    .justify_center()
                    .radius(8.0)
                    .hover(sk.hover)
                    .label("Load more media")
                    .role("button")
                    .child(
                        text("Load more")
                            .font(TextStyle::new(11.5, 550.0))
                            .color(sk.accent),
                    )
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::Info(InfoMsg::MediaMore), tx)
                    }),
            );
        }
    }
    stack = stack.child(section(sk, "Shared media")).child(grid);

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(pad)
        .pb(18.0)
        .child(stack)
}

fn section(sk: &Skin, title: &str) -> El {
    text(title.to_uppercase())
        .font(TextStyle::new(9.5, 700.0))
        .color(sk.faint)
}

fn empty_line(sk: &Skin, message: &str) -> El {
    text(message.to_string())
        .font(TextStyle::new(11.5, 400.0))
        .color(sk.faint)
        .wrap()
}

/// One participant: their avatar (a live member's profile picture when it is
/// resident, initials otherwise) and display name. Keyed by user id, because
/// two people can share a display name.
fn person_row(s: &AppState, member: &Member, sk: &Skin) -> El {
    row()
        .key(InfoPersonKey::new(&member.user_id))
        .w_full()
        .h(PERSON_H)
        .gap(9.0)
        .items_center()
        .child(member_avatar(s, member, INFO_AVATAR_PT, sk))
        .child(
            text(member.name.clone())
                .font(TextStyle::new(12.5, 450.0))
                .color(sk.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A row with a leading glyph, a label and a hand-drawn switch. The whole row is
/// the press target: a 34 pt switch is not something to hit with a trackpad.
fn toggle_row(
    key: &str,
    icon: El,
    label: &str,
    on: bool,
    disabled: bool,
    sk: &Skin,
    msg: AppMsg,
) -> El {
    row()
        .key(key)
        .w_full()
        .h(38.0)
        .px(4.0)
        .gap(9.0)
        .items_center()
        .radius(8.0)
        .hover(if disabled {
            Color::TRANSPARENT
        } else {
            sk.hover
        })
        .label(format!("{label} — {}", if on { "on" } else { "off" }))
        .role("switch")
        .child(icon)
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.5, 450.0))
                .color(if disabled { sk.faint } else { sk.text })
                .grow(1.0)
                .truncate()
                .min_w(0.0),
        )
        .child(switch_pill(on, disabled, sk))
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(msg.clone(), tx))
}

fn action_row(key: &str, icon: El, label: &str, disabled: bool, sk: &Skin, msg: AppMsg) -> El {
    row()
        .key(key)
        .w_full()
        .h(38.0)
        .px(4.0)
        .gap(9.0)
        .items_center()
        .radius(8.0)
        .hover(if disabled {
            Color::TRANSPARENT
        } else {
            sk.hover
        })
        .label(label)
        .role("button")
        .child(icon)
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.5, 450.0))
                .color(if disabled { sk.faint } else { sk.text })
                .grow(1.0)
                .truncate()
                .min_w(0.0),
        )
        .child(
            text("›")
                .font(TextStyle::new(14.0, 500.0))
                .color(sk.faint)
                .a11y_hidden(),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| s.update(msg.clone(), tx))
}

/// The switch: a 34×20 track with a 14 pt knob that slides on the layout spring,
/// so flipping mute reads as a movement, not a colour swap.
fn switch_pill(on: bool, disabled: bool, sk: &Skin) -> El {
    let track = if on && !disabled { sk.accent } else { sk.card };
    el().size(34.0, 20.0)
        .radius(10.0)
        .fill(track)
        .border(
            1.0,
            if on && !disabled {
                Color::TRANSPARENT
            } else {
                sk.border
            },
        )
        .a11y_hidden()
        .child(
            el().absolute(if on { 17.0 } else { 3.0 }, 3.0)
                .size(14.0, 14.0)
                .radius(7.0)
                .fill(if disabled { sk.dim } else { Color::WHITE })
                .motion(tok::motion::POP),
        )
}

fn tile_of(s: &AppState, sk: &Skin, item: &info_panel::MediaTile, size: f32) -> El {
    let msg_id = item.id().to_string();
    #[cfg(not(feature = "live"))]
    let mock_photo = item
        .photo()
        .map(|i| i.min(s.photos.len().saturating_sub(1)))
        .and_then(|i| s.photos.get(i));
    #[cfg(feature = "live")]
    let mock_photo: Option<&rune::Pixels> = None;
    // The walk's rows need not be in the timeline: the tile carries its own row,
    // and the bubble texture key is one fixed size for every painter.
    let live = s.bubble_image(&item.msg, size);
    let mut tile = el()
        .key(InfoMediaKey::new(&msg_id))
        .size(size, size)
        .radius(10.0)
        .clip_rounded(10.0)
        .hover(sk.hover)
        .press_scale(0.97)
        .tip(match item.media() {
            Media::Video => "Open video",
            Media::Voice => "Open voice note",
            Media::Sticker => "Open sticker",
            Media::File => "Open file",
            _ => "Open photo",
        });
    tile = match (live, mock_photo) {
        (Some(image), _) => tile.pixels_fit(image.pixels(), SurfaceFit::Fill),
        (None, Some(pixels)) => tile.pixels_fit(pixels, SurfaceFit::Fill),
        (None, None) => {
            // No poster (a clip the page did not thumbnail, or a sticker): a tint
            // of its own instead of a grey hole, so the grid still reads as media.
            let seed = crate::util::hash64(&msg_id);
            let tint = crate::theme::avatar_color(seed, sk.dark);
            tile.gradient(tint.alpha(0.75), tint.mix(Color::BLACK, 0.35).alpha(0.75))
        }
    };
    if item.media() == Media::Video {
        tile = tile.child(
            el().absolute(size / 2.0 - 11.0, size / 2.0 - 11.0)
                .size(22.0, 22.0)
                .radius(11.0)
                .fill(Color::BLACK.alpha(0.45))
                .center()
                .child(play_glyph()),
        );
    }
    tile.on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
        // A live attachment has no mock photo, but it does have a `MediaSpec`:
        // the lightbox fetches the blob and shows the bubble texture (or the
        // strip's small copy) until it arrives. Opening used to be gated on
        // `photo.is_some()`, so every live tile toasted "not in this build yet"
        // instead of opening the viewer.
        s.update(AppMsg::OpenLightbox(msg_id.clone()), tx);
    })
}

/// A right-pointing play triangle built from five bars, so no font can turn it
/// into tofu (the emoji lab's lesson).
fn play_glyph() -> El {
    col()
        .gap(0.0)
        .items_start()
        .child(el().size(2.0, 1.6).fill(Color::WHITE))
        .child(el().size(5.0, 1.6).fill(Color::WHITE))
        .child(el().size(8.0, 1.6).fill(Color::WHITE))
        .child(el().size(5.0, 1.6).fill(Color::WHITE))
        .child(el().size(2.0, 1.6).fill(Color::WHITE))
        .a11y_hidden()
}
