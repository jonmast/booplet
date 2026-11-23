//! The root view: a function of `&AppState`.
//!
//! Layout is computed from the current width every frame: there is no persisted
//! mode and no "compact pin". At or above `WIDE_AT` the sidebar is present and
//! animated; below it the chat takes the full width and Ctrl+K switches chats.

pub mod accounts;
pub mod composer;
pub mod forward;
pub mod inbox;
pub mod info;
pub mod lightbox;
pub mod new_chat;
pub mod row_menu;
pub mod search;
pub mod settings;
pub mod switcher;
pub mod timeline;
pub mod timeline_menu;
pub mod widgets;
pub mod wizard;
pub mod wizard_login;

use rune::{Cx, El, TextStyle, Tx, col, el, row, text};

use crate::app::{AppState, SIDEBAR_MIN, WIDE_AT};
use crate::info_panel;
use crate::keys::{CompactPageKey, LabKey, RootKey, SidebarKey};
use crate::motion;
use crate::theme::Skin;

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    // The palette is the user's preference (`Appearance::System` follows the
    // window) and their accent slot; every colour below is read from it each
    // frame, so a change crossfades instead of snapping.
    let dark = s.settings.dark(cx.system_dark());
    let sk = Skin::themed(dark, s.settings.accent);
    crate::tooltip::install(cx, &sk);
    // Keyboard accessibility (booplet-x0u). Every control that can take focus
    // draws this ring when the keyboard, not the pointer, put focus on it
    // (`:focus-visible`); a control that shows focus its own way — a row's fill,
    // a menu's highlight, a field's caret — sets `no_focus_ring`/`focus_highlight`.
    // `web_focus` makes a pressable control with a real role (button, tab,
    // checkbox, switch, …) a Tab stop in document order, so Tab and Shift+Tab
    // follow the layout without a second list to keep in sync. Hover-only
    // controls rest at zero group opacity, which Rune's focus machine treats as
    // unreachable: they take a Tab stop only while they are painted.
    cx.focus_ring(2.0, 2.0, sk.accent);
    cx.web_focus();
    let [w, h] = cx
        .layout_size(RootKey::raw().as_str())
        .unwrap_or([s.width, s.height]);
    if s.lab {
        return emoji_lab(&sk, w, h, s);
    }

    let wide = w >= WIDE_AT;
    let max_bubble = if wide {
        (w - SIDEBAR_MIN - 120.0).clamp(260.0, 520.0)
    } else {
        (w - 70.0).clamp(170.0, 420.0)
    };

    // A platform whose window keeps its controls over the content (macOS, with
    // App::titlebar) reports what they take; the shell leaves that band at the
    // top and starts below it. Linux reports zero, so this changes no golden.
    let insets = cx.chrome_insets();

    let mut body = row()
        .w_full()
        .h(crate::mac::body_height(h, insets.height))
        .min_h(0.0);

    let mut chat = col()
        .key(crate::keys::ConversationKey::raw())
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(sk.bg)
        .motion(rune::tok::motion::REFLOW)
        .child(timeline::conversation(s, &sk, wide, max_bubble))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(composer::composer(s, &sk, wide, w));
    // The way into chat info is chat chrome, not shell chrome: it is mounted
    // *inside* the conversation column so it belongs to that page. In the compact
    // two-page stack the chat is only mounted while it is the visible page, so
    // the button cannot paint over — or be pressed on — the inbox's search field
    // (QA round 3, P2-4). Its corner is also the find bar's, so the bar wins it.
    if !s.info_open && !s.search.find {
        chat = chat.child(info::toggle_button(s, &sk, w));
    }

    if wide {
        // Presence: crossing `WIDE_AT` slides the sidebar in from the leading
        // edge and springs the conversation's edge open; crossing back
        // withdraws it.
        body = body
            .child(inbox::sidebar(s, &sk, false))
            .child(el().w(1.0).h_full().fill(sk.border))
            .child(chat);
    } else {
        // The compact layout is a two-page stack, not a squeezed split: the
        // inbox is the root page and the open chat covers it. Both pages are
        // pinned into one host so the outgoing page overlays the incoming one
        // through the push instead of splitting the width while it exits.
        let page = if s.compact_showing_chat() {
            el().key(CompactPageKey::new("chat").as_str())
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .transition(motion::compact_page_forward())
                .child(chat)
        } else {
            el().key(CompactPageKey::new("inbox").as_str())
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .transition(motion::compact_page_back())
                .child(inbox::sidebar(s, &sk, true))
        };
        body = body.child(el().grow(1.0).min_w(0.0).h_full().min_h(0.0).child(page));
    }
    // Chat info docks at the trailing edge (P11). The column is reserved here so
    // docking *narrows* the chat — the composer and the timeline scrollbar stay
    // inside the window instead of sliding under the panel. It reserves nothing as
    // a sheet or while closed, and the chat column keeps its key and path either
    // way, so the width change is a spring on the conversation, not a remount.
    if s.info_open && info_panel::docked(w) {
        body = body.child(el().w(info_panel::dock(w, true)).h_full().fill(sk.bg));
    }

    let mut root = col().key(RootKey::raw()).w_full().h_full().fill(sk.bg);
    if let Some(band) = crate::mac::titlebar_band(&sk, insets) {
        root = root.child(band);
    }
    root = root.child(body);

    // The composer's emoji layers are anchored to the composer but mounted here, after the
    // shell: an overlay attached inside the composer would be clipped by its column and could
    // not cover the message list. This is the documented `El::anchored` contract.
    root = root.children(composer::overlays(s, &sk, cx, w, h));

    // The message popovers (context menu, reaction picker, who-reacted) are
    // anchored to keyed timeline rows/chips but mounted here, for the same
    // clipping reason; they sit above the composer layers and below modals.
    root = root.children(timeline_menu::overlays(s, &sk));
    // The inbox row's context menu (booplet-x0u) is the keyboard path to the
    // hover action pill; it sits with the message popovers, above the shell.
    root = root.children(row_menu::overlays(s, &sk));

    // P11's two layers: the find bar hangs under the chat header (above the
    // timeline, below every modal), and the chat info surface is a dock or a
    // sheet. The info surface mounts after the find bar because a sheet covers
    // it; opening info closes the bar in the first place (`info_panel::apply`).
    if s.search.find {
        root = root.child(search::find_bar(s, &sk, w, h));
    }
    if s.info_open {
        root = root.child(info::surface(s, &sk, w, h));
    }
    // The global search layer is a modal over the whole window, like the switcher.
    if s.search.open {
        root = root.child(search::layer(s, &sk, w, h));
    }

    if s.switcher_open {
        root = root.child(switcher::switcher(s, &sk, w));
    }
    // The new-chat dialog (booplet-k6o) sits where the switcher does: a modal
    // over the shell, below the lightbox and every accounts surface.
    if s.new_chat.open {
        root = root.child(new_chat::dialog(s, &sk, w));
    }
    // The forward picker (booplet-njt) is a modal over the chat it was opened
    // from; the message menu underneath closes as it opens.
    if s.forward.open {
        root = root.child(forward::dialog(s, &sk, w));
    }
    if s.lightbox.is_some() {
        root = root.child(lightbox::lightbox(s, &sk, w, h, max_bubble));
    }
    // Accounts and the add-account sheet are layers of their own, mounted after
    // the shell and lightbox and *before* the toasts: anything the accounts
    // surface reports has to be readable while it is open (the GTK probe's
    // P2-1 was a toast painting under the popout).
    // Settings sits below the accounts surface: the Accounts section's "Manage
    // accounts" opens P4's surface *above* Settings, so Escape closes the
    // surface first and then Settings (one layer per press, topmost first).
    if s.settings.open {
        root = root.child(settings::layer(s, &sk, w, h));
    }
    if s.wizard.layer != crate::wizard::Layer::Closed {
        root = root.child(accounts::layer(s, &sk, w, h));
    }
    // The message source sheet is a modal reading surface: above every layer it
    // can be opened from (a message is visible under Settings? no — but the
    // stack stays one rule), below the shortcut sheet.
    if s.menus.source.is_some() {
        root = root.child(timeline_menu::source_sheet(s, &sk, w, h));
    }
    // The shortcut sheet (P7) is the topmost layer: it mounts after the wizard so
    // Escape closes it first, and its rows come from the same table as the keys.
    if s.help {
        root = root.child(crate::help::sheet(s, &sk, w, h));
    }
    if !s.toasts.is_empty() {
        // A full-width column pinned 84 pt above the bottom, centred: the toast's
        // own height, not a full-window box (an `h_full` box pinned by its bottom
        // sat above the window and drew nothing).
        let mut stack = col().w_full().gap(6.0).items_center();
        for toast in &s.toasts {
            stack = stack.child(
                el().h(30.0)
                    .px(12.0)
                    .radius(15.0)
                    .fill(sk.card)
                    .border(1.0, sk.border)
                    .shadow(4.0, 18.0, rune::Color::BLACK.alpha(0.4))
                    .center()
                    .transition(crate::motion::latest_pill())
                    .child(
                        text(toast.text.clone())
                            .font(TextStyle::new(11.5, 500.0))
                            .color(sk.text),
                    ),
            );
        }
        root = root.child(stack.pin(None, None, None, Some(84.0)));
    }
    // The sidebar key is registered through this no-op child so the key exists
    // even in compact mode; `tests/keys.rs` asserts every view key resolves.
    let _ = SidebarKey::raw();
    // The root's drawn width feeds P11's one-frame-deferred breakpoint (see
    // `AppState::width`). This only records a value; `poll` decides whether the
    // change is a breakpoint worth springing.
    remember_frame_width(root)
}

/// Record the window width the frame actually drew at, for P11's breakpoint
/// animation. The write is state, but no commit: `poll` compares it on the next
/// frame and asks for the animated commit (`Tx::animated`) the resize itself
/// cannot be (Rune lays a resize out instantly).
fn remember_frame_width(root: El) -> El {
    // `on_layout` reports the laid-out rect, once after the first layout and then
    // whenever the element moves or resizes — exactly a window resize, whichever
    // frame caused it. Recording the value as state is a change, so the view runs
    // again; `poll` turns the *next* frame's difference into an animated commit.
    root.on_layout_tx(|s: &mut AppState, rect: [f32; 4], _tx: &mut Tx| {
        if rect[2] > 0.0 {
            s.drawn_width = rect[2];
        }
        if rect[3] > 0.0 {
            s.drawn_height = rect[3];
        }
    })
}

/// The emoji lab: 48 px isolation for every case the brief cares about, then the
/// same strings at message size. Rendered headlessly at `--scale 2` by
/// `scripts/qa/rune-snap.sh`; a fontconfig packaging regression fails there.
fn emoji_lab(sk: &Skin, w: f32, h: f32, s: &AppState) -> El {
    let big: &[(&str, &str)] = &[
        ("single", "👍 🎉 😂 📌 😍"),
        ("VS16", "❤️ ☺️ ✈️ ☎️"),
        ("skin tones", "👍🏻 👍🏽 👍🏿 🫶🏿"),
        ("flags", "🇯🇵 🇩🇪 🇪🇺"),
        ("ZWJ flags", "🏳️‍🌈 🏴‍☠️"),
        ("ZWJ people", "👨‍👩‍👧‍👦 👩‍❤️‍💋‍👨 🧑🏾‍💻 👩🏽‍🚀"),
        ("keycaps", "1️⃣ #️⃣ *️⃣"),
    ];
    let mut rows = col().w_full().gap(10.0);
    for (label, glyphs) in big {
        rows = rows.child(
            row()
                .w_full()
                .gap(18.0)
                .items_center()
                .child(
                    el().w(120.0)
                        .child(text(*label).font(TextStyle::new(12.0, 500.0)).color(sk.dim)),
                )
                .child(
                    text(*glyphs)
                        .font(TextStyle::new(40.0, 400.0))
                        .color(sk.text),
                ),
        );
    }
    let sample = "Mixed 13.5: see you ❤️ — family 👨‍👩‍👧‍👦, tones 👍🏽, flags 🇯🇵🇩🇪🇪🇺, keys 1️⃣, CJK 日本語, Arabic مرحبا, Cyrillic Привет";
    let sample15 = "Mixed 15: see you ❤️ — ☺️ ✈️ ☎️ — 👨‍👩‍👧‍👦 👩🏽‍🚀 — 👍🏻 👍🏽 👍🏿 — 🇯🇵 🇩🇪 🇪🇺 — 1️⃣ #️⃣";
    col()
        .key(LabKey::raw())
        .w_full()
        .h_full()
        .fill(sk.bg)
        .px(28.0)
        .py(24.0)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(12.0)
                .child(
                    text("Emoji lab")
                        .font(TextStyle::new(20.0, 650.0))
                        .color(sk.text),
                )
                .child(
                    text("Rune · Parley + HarfRust · 40 / 15 / 13.5 pt")
                        .font(TextStyle::new(12.0, 400.0))
                        .color(sk.faint),
                ),
        )
        .child(rows)
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(
            text(sample)
                .font(TextStyle::new(13.5, 400.0))
                .color(sk.text)
                .wrap()
                .max_w((w - 56.0).max(200.0)),
        )
        .child(
            text(sample15)
                .font(TextStyle::new(15.0, 400.0))
                .color(sk.text)
                .wrap()
                .max_w((w - 56.0).max(200.0)),
        )
        .child(el().grow(1.0))
        .child(
            text(format!(
                "chats in state: {} · frame {h:.0} pt",
                s.chats.len()
            ))
            .font(TextStyle::new(11.0, 400.0))
            .color(sk.faint),
        )
        .on_layout_tx(|s: &mut AppState, rect: [f32; 4], _tx: &mut Tx| {
            if rect[2] > 0.0 {
                s.drawn_width = rect[2];
            }
        })
}
