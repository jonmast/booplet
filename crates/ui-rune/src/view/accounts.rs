//! The accounts surface: one layer over the app shell.
//!
//! Three findings from the GTK probe shape this file:
//!
//! * the popout had no close button at all (P3-1) and Escape mostly did nothing
//!   (P1-1) — so every layer here draws a ✕, and the layer's Escape goes
//!   through `AppMsg::Wizard` so the tests drive the same path;
//! * a toast raised from the popout painted *behind* it (P2-1) — the root view
//!   draws toasts after every layer, and `tests/wizard.rs` asserts one is on
//!   top while this surface is open;
//! * all ten bridge states have to be visible, with the right call to action
//!   (P3-0) — the row's chip and button are derived from
//!   [`AccountState::action`], not from a second match that could drift.
//!
//! Rows group by where the account lives (on-device vs cloud), as the ux-spec
//! asks, rather than by network label (the probe's P3-4).

use beeper_lite_ui_model::model::{Account, AccountAction, AccountState, Network};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, oklch, row, text};

use crate::app::{AppMsg, AppState};
#[cfg(not(feature = "live"))]
use crate::keys::AccountAddKey;
use crate::keys::{
    AccountActionKey, AccountChipKey, AccountGearKey, AccountRowKey, AccountsCardKey,
    AccountsCloseKey, AccountsKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::view::widgets::{avatar, icon_gear};
use crate::wizard::WizardMsg;

const CARD_MIN_W: f32 = 360.0;
const CARD_MAX_W: f32 = 720.0;
/// Below this the row's action moves under its name instead of beside it.
const ROW_WIDE_AT: f32 = 560.0;

/// The whole layer: dimmed backdrop, the accounts card, and (when a sheet is
/// open) the sheet above it. Called from the root view before the toasts, so
/// toasts always paint last.
pub fn layer(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let cw = (w - 64.0).clamp(CARD_MIN_W.min(w - 24.0), CARD_MAX_W);
    // An empty list hugs its content instead of leaving a tall hollow card.
    let ch = if s.accounts.is_empty() {
        460.0_f32.min(h - 88.0).max(380.0)
    } else {
        (h - 88.0).clamp(380.0, 760.0)
    };
    let mut root = el()
        .key(AccountsKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.46 } else { 0.22 }))
        .backdrop_blur(8.0)
        .center()
        .transition(motion::overlay_fade())
        .modal_tx(true, |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Wizard(WizardMsg::CloseLayer), tx)
        })
        .child(card(s, sk, cw, ch));
    if s.wizard.sheet.is_some() {
        root = root.child(crate::view::wizard::sheet(s, sk, w, h));
    }
    root
}

fn card(s: &AppState, sk: &Skin, cw: f32, ch: f32) -> El {
    col()
        .key(AccountsCardKey::raw())
        .w(cw)
        .max_w(cw)
        .h(ch)
        .max_h(ch)
        .min_h(0.0)
        .radius(16.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(24.0, 64.0, Color::BLACK.alpha(0.5))
        .transition(motion::switcher_card())
        .child(header(s, sk))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(body(s, sk, cw))
        .child(footer(s, sk))
}

fn header(s: &AppState, sk: &Skin) -> El {
    let attention = s
        .accounts
        .iter()
        .filter(|a| a.state.needs_attention())
        .count();
    let mut summary = if s.accounts.is_empty() {
        "No networks linked yet".to_string()
    } else {
        format!("{} network{}", s.accounts.len(), plural(s.accounts.len()))
    };
    if attention > 0 {
        summary = format!(
            "{summary} · {attention} need{} attention",
            plural(attention)
        );
    } else if !s.accounts.is_empty() {
        summary = format!("{summary} · all syncing");
    }
    #[cfg_attr(feature = "live", allow(unused_mut))]
    let mut head = row()
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .items_center()
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text("Accounts")
                        .font(TextStyle::new(17.0, 650.0))
                        .color(sk.text),
                )
                .child(
                    text(summary)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        );
    #[cfg(not(feature = "live"))]
    if !s.backend.is_live() {
        // A live window signs in to the real account: the fixture badge would
        // be a lie there. The whole badge is compiled out of a live build.
        head = head.child(
            el().h(22.0)
                .px(8.0)
                .radius(11.0)
                .fill(sk.hover)
                .center()
                .child(
                    text("MOCK")
                        .font(TextStyle::new(9.5, 700.0))
                        .color(sk.faint)
                        .a11y_hidden(),
                )
                .label("Mock logins only")
                .help("This build never opens a live login"),
        );
    }
    head.child(
        icon_button(icon_close(sk.dim), "Close accounts", sk)
            .key(AccountsCloseKey::raw())
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::CloseLayer), tx)
            }),
    )
}

fn body(s: &AppState, sk: &Skin, cw: f32) -> El {
    let mut list = col().w_full().gap(4.0).px(14.0).py(12.0);
    if let Some(banner) = banner(s, sk) {
        list = list.child(banner);
    }
    list = list.child(signed_in_card(s, sk, cw < ROW_WIDE_AT));
    let narrow = cw < ROW_WIDE_AT;
    let attention: Vec<&Account> = s
        .accounts
        .iter()
        .filter(|a| a.state.needs_attention())
        .collect();
    // A broken account first: it is the one the user came here to fix.
    for account in &attention {
        list = list.child(row_view(account, sk, narrow, true));
    }
    for (title, on_device) in [("ON THIS DEVICE", true), ("CLOUD", false)] {
        let rows: Vec<&Account> = s
            .accounts
            .iter()
            .filter(|a| is_on_device(a.network) == on_device)
            .filter(|a| !a.state.needs_attention())
            .collect();
        if rows.is_empty() {
            continue;
        }
        list = list.child(
            row()
                .w_full()
                .px(4.0)
                .pt(10.0)
                .pb(2.0)
                .gap(8.0)
                .items_center()
                .child(text(title).font(TextStyle::new(9.5, 650.0)).color(sk.faint))
                .child(el().h(1.0).grow(1.0).fill(sk.border)),
        );
        for account in rows {
            list = list.child(row_view(account, sk, narrow, false));
        }
    }
    if s.accounts.is_empty() {
        list = list.child(empty_state(s, sk));
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

/// The Beeper account itself: who is signed in, and the way back to the email
/// + code screen (or the recovery code, when the password is gone).
fn signed_in_card(s: &AppState, sk: &Skin, narrow: bool) -> El {
    let name = if s.account_name.is_empty() {
        "Not signed in".to_string()
    } else {
        s.account_name.clone()
    };
    let detail = match &s.live_error {
        Some(error) => error.clone(),
        None if s.account_name.is_empty() => "Sign in to Beeper to sync your networks.".into(),
        None if s.backend.can_send() => "Signed in".to_string(),
        None => "Signed in · read-only build".to_string(),
    };
    let needs_sign_in = s.account_name.is_empty() || s.live_error.is_some();
    let identity = identity_row(&name, &detail, needs_sign_in, sk, !narrow);
    let mut actions = row().gap(8.0).items_center().child(
        quiet_button(
            if needs_sign_in {
                "Sign in"
            } else {
                "Sign in again"
            },
            sk,
        )
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
            s.update(
                AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
                tx,
            )
        }),
    );
    if !needs_sign_in {
        actions = actions.child(
            quiet_button("Recovery code", sk)
                .label("Use a recovery code instead")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: true }), tx)
                }),
        );
    }
    let mut line = if narrow {
        col()
            .w_full()
            .px(12.0)
            .py(10.0)
            .gap(8.0)
            .radius(12.0)
            .child(identity)
            .child(actions)
    } else {
        row()
            .w_full()
            .px(12.0)
            .py(10.0)
            .gap(12.0)
            .items_center()
            .child(identity)
            .child(actions)
    };
    line = line
        .fill(if needs_sign_in {
            sk.danger.alpha(0.10)
        } else {
            sk.hover
        })
        .border(
            1.0,
            if needs_sign_in {
                sk.danger.alpha(0.3)
            } else {
                sk.border
            },
        );
    line
}

fn banner(s: &AppState, sk: &Skin) -> Option<El> {
    let broken: Vec<&Account> = s
        .accounts
        .iter()
        .filter(|a| a.state.needs_attention())
        .collect();
    let first = broken.first()?;
    let count = broken.len();
    let title = if count == 1 {
        format!("{} needs attention", network_label(first))
    } else {
        format!("{count} accounts need attention")
    };
    let detail = if count == 1 {
        first.state.detail().to_string()
    } else {
        "Messages from these networks are paused until they reconnect.".to_string()
    };
    let network = first.network.id();
    let _ = network;
    #[cfg_attr(feature = "live", allow(unused_mut))]
    let mut banner = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .mb(6.0)
        .gap(10.0)
        .items_center()
        .radius(12.0)
        .fill(sk.danger.alpha(0.10))
        .border(1.0, sk.danger.alpha(0.32))
        .transition(motion::enter_smooth())
        .child(dot(sk.danger, 8.0))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(title)
                        .font(TextStyle::new(12.5, 600.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        );
    // Reconnect is a mock provisioning flow; a live build leaves the fix to
    // Beeper itself and does not compile the button.
    #[cfg(not(feature = "live"))]
    {
        banner = banner.child(accent_button("Reconnect", sk).on_press_tx(
            move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::Reconnect { network }), tx)
            },
        ));
    }
    Some(banner)
}

fn row_view(account: &Account, sk: &Skin, narrow: bool, first: bool) -> El {
    let id = row_id(account);
    let tone = tone(account.state, sk);
    let chip = chip(account, tone);
    let action = account
        .state
        .action()
        .map(|action| action_button(account, action, sk));
    let gear = icon_button(icon_gear(sk.faint), "Account settings", sk)
        .key(AccountGearKey::new(&id))
        .on_press_tx({
            let name = network_label(account);
            move |s: &mut AppState, tx: &mut Tx| {
                s.update(
                    AppMsg::Toast(format!(
                        "Notifications and per-account settings for {name} arrive with package P5"
                    )),
                    tx,
                )
            }
        });
    let badge = avatar(
        account
            .username
            .as_deref()
            .map(crate::util::hash64)
            .unwrap_or_else(|| crate::util::hash64(&account.display_name)),
        &account.display_name,
        30.0,
        account.network,
        sk,
    );
    let name_col = col()
        .gap(1.0)
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(account.display_name.clone())
                .font(TextStyle::new(13.0, 550.0))
                .color(sk.text)
                .truncate(),
        )
        .child(
            text(match &account.message {
                Some(message) if !message.is_empty() => message.clone(),
                _ => account.network.label().to_string(),
            })
            .font(TextStyle::new(11.0, 400.0))
            .color(sk.faint)
            .truncate(),
        );

    let mut row_el = if narrow {
        let mut actions = row().w_full().gap(8.0).items_center().child(chip);
        actions = actions.child(el().grow(1.0));
        if let Some(action) = action.clone() {
            actions = actions.child(action);
        }
        col()
            .w_full()
            .px(12.0)
            .py(9.0)
            .gap(8.0)
            .radius(12.0)
            .hover(sk.hover)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(badge)
                    .child(name_col)
                    .child(gear),
            )
            .child(actions)
    } else {
        let mut line = row()
            .w_full()
            .px(12.0)
            .py(9.0)
            .gap(10.0)
            .items_center()
            .radius(12.0)
            .hover(sk.hover)
            .child(badge)
            .child(name_col)
            .child(chip);
        if let Some(action) = action.clone() {
            line = line.child(action);
        }
        line.child(gear)
    };
    row_el = row_el
        .key(AccountRowKey::new(&id))
        .label(format!(
            "{} · {}",
            account.display_name,
            account.state.label()
        ))
        .transition(motion::enter_pop());
    if first {
        row_el = row_el.border(1.0, sk.border);
    }
    row_el
}

fn chip(account: &Account, tone: Color) -> El {
    let id = row_id(account);
    // The key carries the state, so a bridge state that changes remounts the
    // chip and it pops once instead of swapping text in place.
    row()
        .key(AccountChipKey::new(format!(
            "{id}:{}",
            account.state.label()
        )))
        .h(20.0)
        .px(8.0)
        .gap(6.0)
        .radius(10.0)
        .items_center()
        .fill(tone.alpha(0.14))
        .border(1.0, tone.alpha(0.34))
        .transition(motion::pop_in(0.9))
        .motion(rune::tok::motion::POP)
        .child(dot(tone, 6.0))
        .child(
            text(account.state.label())
                .font(TextStyle::new(10.5, 600.0))
                .color(tone)
                .a11y_hidden(),
        )
        .label(account.state.label())
        .help(account.state.detail())
}

fn action_button(account: &Account, action: AccountAction, sk: &Skin) -> El {
    let network = account.network.id();
    let id = row_id(account);
    let label = action.label();
    let button = match action {
        AccountAction::Reconnect | AccountAction::SetUp => accent_button(label, sk),
        _ => quiet_button(label, sk),
    };
    let _ = network;
    button
        .key(AccountActionKey::new(&id))
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| match action {
            #[cfg(not(feature = "live"))]
            AccountAction::Reconnect | AccountAction::SetUp => {
                s.update(AppMsg::Wizard(WizardMsg::Reconnect { network }), tx)
            }
            #[cfg(feature = "live")]
            AccountAction::Reconnect | AccountAction::SetUp => s.update(
                AppMsg::Toast("Reconnect this network in Beeper itself".into()),
                tx,
            ),
            #[cfg(not(feature = "live"))]
            AccountAction::Restart => s.update(
                AppMsg::Toast(
                    "Restart requested (mock) — the bridge restarts in the real build".into(),
                ),
                tx,
            ),
            #[cfg(feature = "live")]
            AccountAction::Restart => s.update(
                AppMsg::Toast("Beeper restarts the bridge; this build only reads its state".into()),
                tx,
            ),
            AccountAction::OpenNative => s.update(
                AppMsg::Toast(
                    "This bridge is down on Beeper's side; the app keeps retrying".into(),
                ),
                tx,
            ),
        })
}

/// The avatar and the name/state pair. `grow` is for the wide row, where the
/// identity takes the space the actions do not; in the narrow column it sizes to
/// content and the actions sit underneath.
fn identity_row(name: &str, detail: &str, needs_sign_in: bool, sk: &Skin, grow: bool) -> El {
    let mut identity = row().gap(12.0).items_center();
    if grow {
        identity = identity.grow(1.0).min_w(0.0);
    }
    identity
        .child(avatar(
            crate::util::hash64(name),
            name,
            30.0,
            Network::IMessage,
            sk,
        ))
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(name.to_string())
                        .font(TextStyle::new(13.0, 600.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(detail.to_string())
                        .font(TextStyle::new(11.0, 400.0))
                        .color(if needs_sign_in { sk.danger } else { sk.faint })
                        .truncate(),
                ),
        )
}

fn empty_state(s: &AppState, sk: &Skin) -> El {
    #[cfg_attr(feature = "live", allow(unused_mut))]
    let mut c = col()
        .w_full()
        .py(36.0)
        .gap(10.0)
        .items_center()
        .child(
            el().size(52.0, 52.0)
                .radius(26.0)
                .fill(sk.hover)
                .border(1.0, sk.border)
                .center()
                .child(icon_plus_large(sk.faint)),
        )
        .child(
            text("No accounts yet")
                .font(TextStyle::new(15.0, 600.0))
                .color(sk.text),
        )
        .child(
            text(if s.backend.is_live() {
                "Sign in to Beeper; its networks arrive with the session."
            } else {
                "Link a network to bring its chats into the inbox."
            })
            .font(TextStyle::new(11.5, 400.0))
            .color(sk.faint),
        );
    // Add-account flows are mock scripts: a live build links networks in
    // Beeper itself and does not compile a button that would walk one here.
    #[cfg(not(feature = "live"))]
    if !s.backend.is_live() {
        c = c.child(accent_button("Add your first account", sk).on_press_tx(
            |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Wizard(WizardMsg::AddAccount), tx),
        ));
    }
    c
}

fn icon_plus_large(color: Color) -> El {
    el().size(20.0, 20.0)
        .child(
            el().absolute(0.0, 9.1)
                .size(20.0, 1.8)
                .radius(0.9)
                .fill(color),
        )
        .child(
            el().absolute(9.1, 0.0)
                .size(1.8, 20.0)
                .radius(0.9)
                .fill(color),
        )
}

fn footer(s: &AppState, sk: &Skin) -> El {
    let live = s.backend.is_live();
    #[cfg_attr(feature = "live", allow(unused_mut))]
    let mut foot = row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], sk.border);
    #[cfg(not(feature = "live"))]
    if !live {
        foot = foot.child(
            accent_button("Add account", sk)
                .key(AccountAddKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::AddAccount), tx)
                }),
        );
    }
    #[cfg(not(feature = "live"))]
    let note = if live {
        "Signed in to Beeper · networks are linked there".to_string()
    } else {
        format!(
            "{} mock flows · never opens a live session",
            crate::wizard_flows::NETWORKS.len()
        )
    };
    #[cfg(feature = "live")]
    let note = "Signed in to Beeper · networks are linked there".to_string();
    let _ = live;
    foot.child(el().grow(1.0)).child(
        text(note)
            .font(TextStyle::new(10.0, 400.0))
            .color(sk.faint)
            .truncate()
            .max_w(260.0),
    )
}

// -- small pieces -----------------------------------------------------------

/// The row's stable id: the bridge login when the row has one, else the
/// network. Shared with the tests so a row is addressed the same way in both.
pub fn row_id(account: &Account) -> String {
    if account.bridge_id.is_empty() {
        account
            .login_id
            .clone()
            .unwrap_or_else(|| account.network.id().to_string())
    } else {
        account.bridge_id.clone()
    }
}

pub(crate) fn network_label(account: &Account) -> String {
    if account.display_name.trim().is_empty() {
        account.network.label().to_string()
    } else {
        account.display_name.clone()
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn is_on_device(network: Network) -> bool {
    matches!(network, Network::IMessage | Network::Sms)
}

/// A state's colour: green when messages flow, amber while a bridge works,
/// red when the user is needed, grey when nothing is known yet.
pub(crate) fn tone(state: AccountState, sk: &Skin) -> Color {
    match state {
        AccountState::Connected => oklch(if sk.dark { 0.76 } else { 0.58 }, 0.14, 152.0),
        AccountState::Connecting
        | AccountState::Backfilling
        | AccountState::Starting
        | AccountState::TransientDisconnect => oklch(if sk.dark { 0.80 } else { 0.62 }, 0.12, 82.0),
        AccountState::BadCredentials
        | AccountState::LoggedOut
        | AccountState::UnknownError
        | AccountState::BridgeUnreachable
        | AccountState::Disconnected => sk.danger,
        AccountState::Unconfigured | AccountState::Unknown => sk.faint,
    }
}

pub(crate) fn dot(color: Color, size: f32) -> El {
    el().size(size, size)
        .radius(size / 2.0)
        .fill(color)
        .a11y_hidden()
}

pub(crate) fn accent_button(label: &str, sk: &Skin) -> El {
    el().h(28.0)
        .px(12.0)
        .radius(14.0)
        .center()
        .gradient(sk.accent_top, sk.accent_bottom)
        .press_scale(0.95)
        .label(label)
        .role("button")
        .child(
            text(label.to_string())
                .font(TextStyle::new(11.5, 600.0))
                .color(Color::WHITE),
        )
}

pub(crate) fn quiet_button(label: &str, sk: &Skin) -> El {
    el().h(28.0)
        .px(10.0)
        .radius(14.0)
        .center()
        .fill(sk.card)
        .border(1.0, sk.border)
        .hover(sk.hover)
        .press_scale(0.95)
        .label(label)
        .role("button")
        .child(
            text(label.to_string())
                .font(TextStyle::new(11.5, 500.0))
                .color(sk.dim),
        )
}

pub(crate) fn icon_button(icon: El, label: &str, sk: &Skin) -> El {
    el().size(28.0, 28.0)
        .radius(9.0)
        .center()
        .hover(sk.hover)
        .press_scale(0.9)
        .label(label)
        .role("button")
        .child(icon)
}

pub(crate) fn icon_close(color: Color) -> El {
    el().size(12.0, 12.0)
        .child(
            el().absolute(0.0, 5.2)
                .size(12.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(0.78),
        )
        .child(
            el().absolute(0.0, 5.2)
                .size(12.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(-0.78),
        )
}

#[cfg(not(feature = "live"))]
pub(crate) fn icon_chevron(color: Color) -> El {
    el().size(8.0, 12.0)
        .child(
            el().absolute(0.6, 5.2)
                .size(7.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(-0.78),
        )
        .child(
            el().absolute(0.6, 1.2)
                .size(7.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(0.78),
        )
}
