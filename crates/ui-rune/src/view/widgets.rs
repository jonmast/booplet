//! Small shared pieces: avatars, drawn icons, pills and filter chips.
//!
//! Everything is hand-built: Rune has no widget library for Beeper idioms, and
//! these are the pieces every package (inbox, timeline, switcher) needs.

use booplet_ui_model::model::{Avatar, Chat, Member, Network};
use rune::{Color, El, SurfaceFit, TextEdit, TextStyle, col, el, row, text, tok};

use crate::app::AppState;
use crate::theme::{Skin, avatar_color, avatar_top, badge_ink, initials};
use crate::tooltip::Tip;

/// The port's text field. Rune's `text_input` draws white ink by default, which
/// is invisible on the light palette's white cards; taking the skin here means a
/// new field cannot forget `.color(sk.text)`. `scripts/qa/check-text-input.sh`
/// rejects a bare `text_input(` outside this module.
pub fn text_input(edit: &TextEdit, style: TextStyle, sk: &Skin) -> El {
    rune::text_input(edit, style).color(sk.text)
}

/// The point size a network badge's glyph gets at `base`, shrunk for the
/// two- and three-letter forms so SMS/WA/SIG/TG/DC fit a 15 pt avatar badge.
pub fn badge_pt(net: Network, base: f32) -> f32 {
    match net.badge().chars().count() {
        0 | 1 => base,
        2 => base * 0.86,
        _ => base * 0.72,
    }
}

/// A network's glyph, set at [`badge_pt`]'s size for the badge it sits in.
pub fn badge_text(net: Network, base: f32, color: Color) -> El {
    text(net.badge())
        .font(TextStyle::new(badge_pt(net, base), 700.0))
        .color(color)
}

/// The 15 pt network badge itself: the service's real logo on its brand tile,
/// or the generated glyph for `Network::Other` (and any future unbranded
/// network). `ring` is the surface behind it, cut out around the tile.
pub fn network_badge_at(net: Network, ring: Color, sk: &Skin) -> El {
    match crate::network_marks::tile(15.0, net) {
        Some(tile) => tile.border(2.0, ring),
        None => el()
            .size(15.0, 15.0)
            .radius(7.5)
            .fill(tok::accent(net.accent_slot(), sk.dark))
            .border(2.0, ring)
            .center()
            .child(badge_text(net, 8.5, badge_ink()).a11y_hidden()),
    }
}

fn network_badge(size: f32, net: Network, sk: &Skin) -> El {
    network_badge_on(size, net, sk.sidebar, sk)
}

/// The same badge on an explicit `ring`: the surface behind it is cut out around
/// the tile, so a badge on a card (the new-chat dialog) must not wear the
/// sidebar's colour.
pub fn network_badge_on(size: f32, net: Network, ring: Color, sk: &Skin) -> El {
    el().absolute(size - 15.0, size - 15.0)
        .size(15.0, 15.0)
        .child(network_badge_at(net, ring, sk))
}

fn initials_disc(seed: u64, name: &str, size: f32, sk: &Skin) -> El {
    el().size(size, size)
        .radius(size / 2.0)
        .gradient(avatar_top(seed, sk.dark), avatar_color(seed, sk.dark))
        .center()
        .child(
            text(initials(name))
                .font(TextStyle::new(size * 0.34, 600.0))
                .color(Color::WHITE)
                .a11y_hidden(),
        )
}

pub fn avatar(seed: u64, name: &str, size: f32, net: Network, sk: &Skin) -> El {
    el().size(size, size)
        .child(initials_disc(seed, name, size, sk))
        .child(network_badge(size, net, sk))
}

/// A person's avatar for the mention picker: the member's own photo once it has
/// decoded, else the initials disc. No network badge — a person is not a room.
pub fn member_avatar(s: &AppState, member: &Member, size: f32, sk: &Skin) -> El {
    if let Some(avatar) = member.avatar.as_ref().filter(|a| !a.is_empty())
        && let Some(image) = s.avatar_image(&avatar.mxc, size)
    {
        return el()
            .size(size, size)
            .radius(size / 2.0)
            .clip_rounded(size / 2.0)
            .child(
                el().size(size, size)
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            );
    }
    initials_disc(crate::util::hash64(&member.user_id), &member.name, size, sk)
}

/// A bridge contact's picture with its network badge, once the texture has
/// decoded (booplet-ta9). `None` means the caller keeps its seeded initials
/// disc: a contact the bridge has no picture for, or one whose blob has not
/// arrived. `ring` is the surface behind the badge (the dialog's card).
pub fn contact_photo(
    s: &AppState,
    avatar: &Avatar,
    size: f32,
    net: Network,
    ring: Color,
    sk: &Skin,
) -> Option<El> {
    let image = s.avatar_image_spec(avatar, size)?;
    Some(
        el().size(size, size)
            .child(
                el().size(size, size)
                    .radius(size / 2.0)
                    .clip_rounded(size / 2.0)
                    .child(
                        el().size(size, size)
                            .pixels_fit(image.pixels(), SurfaceFit::Fill),
                    ),
            )
            .child(network_badge_on(size, net, ring, sk)),
    )
}

/// The 2×2 composite avatar Beeper uses for groups.
pub fn group_avatar(seed: u64, name: &str, size: f32, net: Network, sk: &Skin) -> El {
    if name.starts_with('(') {
        return avatar(seed, name, size, net, sk);
    }
    let cell = (size - 3.0) / 2.0;
    let tint = |k: u64| avatar_color(seed.wrapping_add(k * 977), sk.dark);
    let dot = |k: u64| {
        el().size(cell, cell)
            .radius(cell / 2.0)
            .fill(tint(k))
            .center()
            .child(
                text(
                    initials(name)
                        .chars()
                        .next()
                        .map(|c| c.to_string())
                        .unwrap_or_default(),
                )
                .font(TextStyle::new(cell * 0.42, 600.0))
                .color(Color::WHITE.alpha(0.9))
                .a11y_hidden(),
            )
    };
    el().size(size, size)
        .child(col().size(size, size).gap(3.0).justify_between().children([
            row().gap(3.0).justify_between().child(dot(1)).child(dot(2)),
            row().gap(3.0).justify_between().child(dot(3)).child(dot(4)),
        ]))
        .child(network_badge(size, net, sk))
}

pub fn chat_avatar(chat: &Chat, size: f32, sk: &Skin) -> El {
    if chat.is_dm {
        avatar(chat.avatar_seed, &chat.name, size, chat.network, sk)
    } else {
        group_avatar(chat.avatar_seed, &chat.name, size, chat.network, sk)
    }
}

/// A room's fetched photo clipped to the avatar circle, with its network badge.
///
/// The image fades in over the row (`motion::overlay_fade`): a texture that
/// arrives after the row is already on screen must not pop. Every call site
/// passes its own element key: the inbox row and the chat header can show the
/// same room at the same time, and two elements may not share a Rune key.
fn photo_avatar(
    chat: &Chat,
    size: f32,
    image: &rune::Image,
    sk: &Skin,
    key: impl Into<String>,
) -> El {
    el().key(key)
        .size(size, size)
        .transition(crate::motion::overlay_fade())
        .child(
            el().size(size, size)
                .radius(size / 2.0)
                .clip_rounded(size / 2.0)
                .child(
                    el().size(size, size)
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                ),
        )
        .child(network_badge(size, chat.network, sk))
}

/// The state-aware row avatar: the live room's photo once it has arrived, else
/// the gradient initials. The inbox and favourites use this; sender avatars keep
/// [`avatar`] (their mxc comes from the message, not the room list).
pub fn chat_avatar_for(s: &AppState, chat: &Chat, size: f32, sk: &Skin) -> El {
    chat_avatar_for_keyed(
        s,
        chat,
        size,
        sk,
        crate::keys::ChatAvatarKey::new(&chat.id).as_str(),
    )
}

/// [`chat_avatar_for`] with a caller-owned element key. The chat header draws
/// the same room photo as its inbox row at the same time, so the two mounts
/// need distinct keys (`ChatHeaderAvatarKey` vs `ChatAvatarKey`).
pub fn chat_avatar_for_keyed(
    s: &AppState,
    chat: &Chat,
    size: f32,
    sk: &Skin,
    key: impl Into<String>,
) -> El {
    match s.chat_avatar_image(&chat.id) {
        Some(image) => photo_avatar(chat, size, image, sk, key),
        None => chat_avatar(chat, size, sk),
    }
}

/// A pill whose number springs when it changes: the count is keyed, so a new
/// count mounts with a pop while the pill's width eases on the layout spring.
pub fn unread_pill(n: u32, muted: bool, mention: bool, sk: &Skin) -> El {
    let fill = if muted {
        sk.faint
    } else if mention {
        crate::theme::mention_fill(sk.dark)
    } else {
        sk.accent
    };
    let label = if n > 99 {
        "99+".to_string()
    } else {
        n.to_string()
    };
    el().h(18.0)
        .min_w(18.0)
        .px(5.0)
        // Mentions are squircles; unread counts are round.
        .radius(if mention { 5.0 } else { 9.0 })
        .fill(fill)
        .center()
        .child(
            el().key(format!("n{n}-{muted}-{mention}"))
                .transition(crate::motion::pop_in(0.55))
                .motion(tok::motion::POP)
                .child(
                    text(label)
                        .font(TextStyle::new(10.5, 600.0))
                        .color(if mention || !muted {
                            Color::WHITE
                        } else {
                            sk.bg
                        })
                        .a11y_hidden(),
                ),
        )
        .label(format!("{n} unread"))
}

pub fn icon_search(color: Color) -> El {
    el().size(14.0, 14.0)
        .child(
            el().absolute(0.0, 0.0)
                .size(10.0, 10.0)
                .radius(5.0)
                .border(1.6, color),
        )
        .child(
            el().absolute(8.6, 8.6)
                .size(5.4, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(-0.72),
        )
}

pub fn icon_chat(color: Color) -> El {
    el().size(15.0, 14.0)
        .child(
            el().absolute(0.0, 0.5)
                .size(15.0, 10.5)
                .radius(3.5)
                .border(1.6, color),
        )
        .child(
            el().absolute(3.6, 10.4)
                .size(4.6, 4.6)
                .radius(1.0)
                .fill(color)
                .rotate(0.78),
        )
}

pub fn icon_plus(color: Color) -> El {
    el().size(14.0, 14.0)
        .child(
            el().absolute(0.0, 6.2)
                .size(14.0, 1.6)
                .radius(0.8)
                .fill(color),
        )
        .child(
            el().absolute(6.2, 0.0)
                .size(1.6, 14.0)
                .radius(0.8)
                .fill(color),
        )
}

/// A settings gear. Eight chunky teeth, a thick ring and a small hub hole: at
/// header size a four-tooth ring with a central dot reads as a crosshair/target
/// (QA round 3), so the silhouette is a proper cog — more teeth than a tooth's
/// gap, each one wide enough to survive the rasteriser, and the hole only about
/// a third of the body. It is drawn from primitives because Rune has no icon
/// font.
pub fn icon_gear(color: Color) -> El {
    const SIZE: f32 = 18.0;
    const CENTRE: f32 = SIZE / 2.0;
    const BODY: f32 = 14.4;
    const RING: f32 = 4.4;
    const TEETH: usize = 8;
    const TOOTH_W: f32 = 3.2;
    const TOOTH_H: f32 = 3.6;
    const TOOTH_R: f32 = 7.2;
    let mut gear = el().size(SIZE, SIZE).child(
        el().absolute((SIZE - BODY) / 2.0, (SIZE - BODY) / 2.0)
            .size(BODY, BODY)
            .radius(BODY / 2.0)
            .border(RING, color),
    );
    for i in 0..TEETH {
        let angle = i as f32 / TEETH as f32 * std::f32::consts::TAU;
        let cx = CENTRE + angle.cos() * TOOTH_R;
        let cy = CENTRE + angle.sin() * TOOTH_R;
        gear = gear.child(
            el().absolute(cx - TOOTH_W / 2.0, cy - TOOTH_H / 2.0)
                .size(TOOTH_W, TOOTH_H)
                .radius(0.9)
                .fill(color)
                .rotate(angle - std::f32::consts::FRAC_PI_2),
        );
    }
    gear
}

pub fn icon_back(color: Color) -> El {
    el().size(15.0, 14.0)
        .child(
            el().absolute(0.0, 6.2)
                .size(14.0, 1.6)
                .radius(0.8)
                .fill(color),
        )
        .child(
            el().absolute(0.0, 3.0)
                .size(7.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(0.78),
        )
        .child(
            el().absolute(0.0, 9.4)
                .size(7.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(-0.78),
        )
}

/// A filter chip; the selected one gets a filled accent pill. The chip carries
/// no count of its own: the filter row must keep one line at the 320 pt pane and
/// a count appearing (0→1 on the first archive) would change its width and
/// re-wrap the cluster, shifting the whole list under the pointer. The unread
/// total lives in the header's badge instead (see `inbox_chrome::header`).
pub fn filter_chip(label: &str, active: bool, sk: &Skin) -> El {
    el().h(28.0)
        .px(9.0)
        .radius(14.0)
        .center()
        .fill(if active {
            sk.accent.alpha(0.9)
        } else {
            sk.card
        })
        .border(
            1.0,
            if active {
                Color::TRANSPARENT
            } else {
                sk.border
            },
        )
        .hover(if active { Color::TRANSPARENT } else { sk.hover })
        .press_scale(0.95)
        .button()
        .transition(crate::motion::pop_in(0.9))
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.5, if active { 600.0 } else { 500.0 }))
                .color(if active { Color::WHITE } else { sk.text }),
        )
}
