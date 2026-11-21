//! Real service logos for the network badges and filter chips.
//!
//! Each first-class [`Network`] draws its official brand mark from Simple Icons
//! (CC0 1.0) on a rounded tile in the brand colour, with a white glyph. The
//! assets are the marks' single `<path>` (the four marks whose upstream path
//! draws an app-icon tile keep only the inner bubble/plane, and Signal keeps
//! only its bubble; see `assets/networks/NOTICE.md` for the pinned revision,
//! hashes, licence and trademark notes); `rune::icon` rasterises that path
//! through the glyph atlas, so the badge is a vector at any scale — crisp at
//! 1×, 1.5× and 2× — and the binary stays self-contained (`include_str!`, no
//! files read at runtime).
//!
//! [`Network::Other`] has no logo and keeps the generated initial/bullet badge
//! in `view::widgets`; everything here returns `None` for it, so a new bridged
//! network cannot accidentally borrow another brand's mark.

use booplet_ui_model::model::Network;
use rune::{Color, El, Icon, el, icon};

/// WhatsApp's mark, Simple Icons `whatsapp` at 16.38.0.
const WHATSAPP: Icon = Icon {
    name: "whatsapp",
    view: 24.0,
    body: include_str!("../assets/networks/whatsapp.path"),
};
/// Signal's mark, Simple Icons `signal` at 16.38.0.
const SIGNAL: Icon = Icon {
    name: "signal",
    view: 24.0,
    body: include_str!("../assets/networks/signal.path"),
};
/// Telegram's mark, Simple Icons `telegram` at 16.38.0.
const TELEGRAM: Icon = Icon {
    name: "telegram",
    view: 24.0,
    body: include_str!("../assets/networks/telegram.path"),
};
/// iMessage's mark, Simple Icons `imessage` at 16.38.0.
const IMESSAGE: Icon = Icon {
    name: "imessage",
    view: 24.0,
    body: include_str!("../assets/networks/imessage.path"),
};
/// Google Messages' mark, Simple Icons `googlemessages` at 16.38.0: Beeper's
/// SMS and RCS bridge is Google Messages, so the network labelled "SMS" wears
/// its mark.
const GOOGLE_MESSAGES: Icon = Icon {
    name: "googlemessages",
    view: 24.0,
    body: include_str!("../assets/networks/googlemessages.path"),
};
/// Discord's mark, Simple Icons `discord` at 16.38.0.
const DISCORD: Icon = Icon {
    name: "discord",
    view: 24.0,
    body: include_str!("../assets/networks/discord.path"),
};

/// The Simple Icons mark for `net`, or `None` when it has no logo and needs the
/// generated fallback (`Network::Other`).
pub fn mark(net: Network) -> Option<&'static Icon> {
    Some(match net {
        Network::IMessage => &IMESSAGE,
        Network::Sms => &GOOGLE_MESSAGES,
        Network::WhatsApp => &WHATSAPP,
        Network::Signal => &SIGNAL,
        Network::Telegram => &TELEGRAM,
        Network::Discord => &DISCORD,
        Network::Other => return None,
    })
}

/// The brand colour that fills `net`'s badge tile, or `None` with [`mark`].
///
/// These are Simple Icons' published brand hex values, identical in both
/// themes; a logo tile is an app icon, so its fill does not follow the user's
/// accent or the palette. `Color::TRANSPARENT` is unreachable for a valid
/// constant (the test below proves every hex parses).
pub fn brand(net: Network) -> Option<Color> {
    let hex = match net {
        Network::IMessage => "#34da50",
        Network::Sms => "#1a73e8",
        Network::WhatsApp => "#25d366",
        Network::Signal => "#3b45fd",
        Network::Telegram => "#26a5e4",
        Network::Discord => "#5865f2",
        Network::Other => return None,
    };
    Some(rune::color::hex(hex).unwrap_or(Color::TRANSPARENT))
}

/// How much larger than the nominal 60 % glyph the mark is drawn.
///
/// The three composed bodies (`iMessage`, `Sms`, `Telegram`) are the mark's
/// inner bubble/plane only, so their geometry covers less of the 24-unit icon
/// canvas than a full mark does. Scaling by the canvas-to-glyph ratio keeps
/// every badge's visible logo the same proportion of its tile.
fn glyph_zoom(net: Network) -> f32 {
    match net {
        Network::IMessage => 24.0 / 21.0,
        Network::Sms => 24.0 / 18.0,
        Network::Signal => 24.0 / 23.0,
        Network::Telegram => 24.0 / 17.0,
        _ => 1.0,
    }
}

/// The mark on its brand tile, `size` points square. `None` for
/// [`Network::Other`], whose caller draws the generated badge.
///
/// The glyph is white and inset to 60 % of the tile, the proportion the official
/// app icons use; the caller adds the ring border (a badge on an avatar cuts a
/// ring in the surface behind it, so the ring colour belongs to the caller).
pub fn tile(size: f32, net: Network) -> Option<El> {
    let mark = mark(net)?;
    let fill = brand(net)?;
    Some(
        el().size(size, size)
            .radius(size * 0.3)
            .fill(fill)
            .center()
            .child(
                icon(mark, size * 0.6 * glyph_zoom(net))
                    .color(Color::WHITE)
                    .a11y_hidden(),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every variant, including the fallback, so a new one cannot be added
    /// without a conscious decision here.
    fn every_network() -> Vec<Network> {
        let mut all = Network::ALL.to_vec();
        all.push(Network::Other);
        all
    }

    #[test]
    fn every_network_maps_to_a_logo_or_the_explicit_fallback() {
        for net in every_network() {
            match (mark(net), brand(net)) {
                (Some(mark), Some(brand)) => {
                    assert_eq!(mark.view, 24.0, "{net:?} is a 24-unit Simple Icons mark");
                    assert!(
                        mark.body.starts_with("<path") && mark.body.contains("d=\""),
                        "{net:?}'s body is a single path element: {}",
                        mark.name
                    );
                    assert_ne!(brand, Color::TRANSPARENT, "{net:?}'s brand hex must parse");
                }
                (None, None) => assert_eq!(
                    net,
                    Network::Other,
                    "only Network::Other may fall back to the generated badge"
                ),
                _ => panic!("{net:?} has a mark but no colour (or the reverse)"),
            }
        }
    }

    #[test]
    fn the_brand_colours_are_simple_icons_hex_values() {
        // Pinned to the published data so a redraw or a typo changes a test,
        // not a badge: assets/networks/NOTICE.md lists the same values.
        let expected = [
            (Network::IMessage, "#34da50"),
            (Network::Sms, "#1a73e8"),
            (Network::WhatsApp, "#25d366"),
            (Network::Signal, "#3b45fd"),
            (Network::Telegram, "#26a5e4"),
            (Network::Discord, "#5865f2"),
        ];
        for (net, hex) in expected {
            let got = brand(net).map(Color::hex).unwrap_or_default();
            assert!(
                got.starts_with(hex),
                "{net:?}'s brand is {got}, expected {hex} (Simple Icons)"
            );
        }
    }

    #[test]
    fn every_mark_rasterizes_visibly_at_badge_sizes() {
        // The badge glyph is 9 pt (18 device px at 2×); the chip's is ~13 pt and
        // the wizard's ~17 pt. A logo that parses but paints nothing (a path in
        // an unsupported command, a self-closing oddity) would still pass a
        // string check, so rasterise it and count covered pixels.
        for net in Network::ALL {
            let mark = mark(net).unwrap_or_else(|| panic!("{net:?} has a mark"));
            for px in [9, 18, 34] {
                let coverage = rune::text::icon_coverage(mark, px);
                let covered = coverage.iter().filter(|&&c| c > 8).count();
                let total = (px * px) as usize;
                assert!(
                    covered * 100 / total >= 8,
                    "{net:?}'s mark covers {covered}/{total} px at {px}px"
                );
            }
        }
    }
}
