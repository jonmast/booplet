//! The sign-in sheet and the add-account wizard: one card, one screen at a
//! time, with directional motion between screens.
//!
//! Every screen in the GTK wizard was destroyed and rebuilt (`clear_content`),
//! so nothing ever moved and a mis-set state was invisible until you clicked.
//! Here a screen is data (`wizard::AddStage` / `SignInStage`), the card's body
//! is keyed by `WizardStepKey(seq)`, and the commit that swaps it carries
//! `motion::step_forward` or `motion::step_back` — the new screen enters from
//! the side it is coming from. Forward and Back are visibly different.
//!
//! The waiting screen is the one place motion runs longer than a transition: a
//! bounded 2.4 s breath on the status dot, then still. It is a finite sequence,
//! not a loop, so a QR left open costs no frames — and the mock scan asks for
//! one frame a second only while it is actually waiting.

#[cfg(not(feature = "live"))]
use booplet_ui_model::model::Network;
#[cfg(not(feature = "live"))]
use rune::SurfaceFit;
use rune::{Color, El, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
#[cfg(not(feature = "live"))]
use crate::keys::WizardPrimaryKey;
use crate::keys::{
    WizardBackKey, WizardCardKey, WizardCloseKey, WizardFieldKey, WizardKey, WizardStepKey,
};
#[cfg(not(feature = "live"))]
use crate::keys::{
    WizardCancelKey, WizardFlowKey, WizardNetworkKey, WizardPulseKey, WizardWaitKey,
};
use crate::motion;
use crate::theme::Skin;
#[cfg(not(feature = "live"))]
use crate::view::accounts::{dot, icon_chevron, quiet_button};
use crate::view::accounts::{icon_button, icon_close};
use crate::view::widgets;
#[cfg(not(feature = "live"))]
use crate::wizard::AddStage;
use crate::wizard::{Dir, Field, SheetKind, WizardMsg};
#[cfg(not(feature = "live"))]
use crate::wizard_flows::{self as flows, Display, StepSpec};

const SHEET_MIN_W: f32 = 340.0;
const SHEET_MAX_W: f32 = 560.0;

/// The sheet layer: its own dimmer, its own card, its own close button.
pub fn sheet(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let cw = (w - 48.0).clamp(SHEET_MIN_W.min(w - 24.0), SHEET_MAX_W);
    el().key(WizardKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.30 } else { 0.14 }))
        .backdrop_blur(4.0)
        .center()
        .transition(motion::overlay_fade())
        .modal_tx(true, |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Wizard(WizardMsg::CloseSheet), tx)
        })
        .child(
            col()
                .key(WizardCardKey::raw())
                .w(cw)
                .max_w(cw)
                .max_h(h - 96.0)
                .min_h(0.0)
                .radius(16.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .shadow(26.0, 60.0, Color::BLACK.alpha(0.55))
                .transition(motion::sheet_rise())
                // The card's height follows the screen it holds. Letting that
                // height spring across a walk through the flow chains into one
                // long run (the motion lint's 1.2 s budget); it lands at once
                // instead, and the body below keeps its own slide.
                .instant_changes()
                .child(header(s, sk))
                .child(el().h(1.0).w_full().fill(sk.border))
                .child(body(s, sk, cw))
                .child(footer(s, sk)),
        )
}

fn header(s: &AppState, sk: &Skin) -> El {
    let mut head = row().w_full().px(14.0).py(12.0).gap(8.0).items_center();
    if s.wizard.can_go_back() {
        head = head.child(
            icon_button(icon_chevron_back(sk.dim), "Back", sk)
                .key(WizardBackKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::Back), tx)
                }),
        );
    }
    let subtitle = s.wizard.subtitle();
    let mut titles = col().gap(1.0).grow(1.0).min_w(0.0).child(
        text(s.wizard.title())
            .font(TextStyle::new(15.0, 650.0))
            .color(sk.text)
            .truncate(),
    );
    if !subtitle.is_empty() {
        titles = titles.child(
            text(subtitle)
                .font(TextStyle::new(11.0, 400.0))
                .color(sk.faint)
                .truncate(),
        );
    }
    head.child(titles).child(
        icon_button(icon_close(sk.dim), "Close", sk)
            .key(WizardCloseKey::raw())
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::CloseSheet), tx)
            }),
    )
}

/// The screen body. The key is the sequence number, so every screen change is a
/// mount/unmount pair and `dir` decides which side the new screen slides from.
fn body(s: &AppState, sk: &Skin, cw: f32) -> El {
    let transition = match s.wizard.dir {
        Dir::Forward => motion::step_forward(),
        Dir::Back => motion::step_back(),
    };
    let narrow = cw < 420.0;
    let content = match s.wizard.sheet {
        Some(SheetKind::SignIn) => crate::view::wizard_login::sign_in(s, sk, narrow),
        #[cfg(not(feature = "live"))]
        Some(SheetKind::Add) => add(s, sk, narrow),
        None => col().w_full(),
    };
    col()
        .key(WizardStepKey::new(s.wizard.seq.to_string()))
        .w_full()
        .min_h(0.0)
        .transition(transition)
        .animated_changes()
        .child(content)
}

// -- add account ------------------------------------------------------------

#[cfg(not(feature = "live"))]
fn add(s: &AppState, sk: &Skin, narrow: bool) -> El {
    match s.wizard.add.stage.clone() {
        AddStage::Networks => networks(sk, narrow),
        AddStage::Flows => flow_choice(s, sk),
        AddStage::Step(_) => match s.wizard.add.step() {
            Some(StepSpec::Form { instructions, .. }) => form(s, sk, narrow, instructions),
            Some(StepSpec::Cookies { url, .. }) => cookies(s, sk, narrow, url),
            Some(StepSpec::Wait {
                instructions,
                display,
                ..
            }) => wait(s, sk, instructions, display),
            Some(StepSpec::Complete { .. }) | None => complete(s, sk),
        },
        AddStage::Complete => complete(s, sk),
    }
}

#[cfg(not(feature = "live"))]
fn networks(sk: &Skin, narrow: bool) -> El {
    let mut c = col().w_full().px(16.0).py(16.0).gap(6.0).child(
        text("Beeper links the network as a device, so you keep using the app on your phone.")
            .font(TextStyle::new(12.0, 400.0))
            .color(sk.dim)
            .wrap()
            .pb(6.0),
    );
    for spec in flows::NETWORKS {
        let net = Network::from_bridge_id(spec.key);
        let mut line = col()
            .key(WizardNetworkKey::new(spec.key))
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(1.0)
            .radius(10.0)
            .hover(sk.hover)
            .press_scale(0.99)
            .label(format!("Connect {}", spec.label))
            .role("button")
            .transition(motion::enter_pop())
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::ChooseNetwork(spec.key)), tx)
            })
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(network_badge(net, spec.label, sk, 28.0))
                    .child(
                        text(spec.label)
                            .font(TextStyle::new(13.0, 550.0))
                            .color(sk.text)
                            .grow(1.0)
                            .truncate(),
                    )
                    .child(icon_chevron(sk.faint)),
            );
        if !narrow {
            line = line.child(
                text(spec.blurb)
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint)
                    .truncate(),
            );
        }
        c = c.child(line);
    }
    c
}

#[cfg(not(feature = "live"))]
fn flow_choice(s: &AppState, sk: &Skin) -> El {
    let mut c = col().w_full().px(16.0).py(16.0).gap(8.0).child(
        text("Choose how you want to link this account.")
            .font(TextStyle::new(12.0, 400.0))
            .color(sk.dim)
            .wrap(),
    );
    for flow in flows::flows(s.wizard.add.network) {
        c = c.child(
            col()
                .key(WizardFlowKey::new(flow.id))
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(3.0)
                .radius(10.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .hover(sk.hover)
                .press_scale(0.99)
                .label(flow.name)
                .role("button")
                .transition(motion::enter_pop())
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::ChooseFlow(flow.id)), tx)
                })
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(flow.name)
                                .font(TextStyle::new(13.0, 600.0))
                                .color(sk.text)
                                .grow(1.0)
                                .truncate(),
                        )
                        .child(icon_chevron(sk.faint)),
                )
                .child(
                    text(flow.description)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .wrap(),
                ),
        );
    }
    c
}

#[cfg(not(feature = "live"))]
fn form(s: &AppState, sk: &Skin, narrow: bool, instructions: &str) -> El {
    let mut c = col().w_full().px(16.0).py(16.0).gap(12.0);
    if !instructions.is_empty() {
        c = c.child(
            text(instructions.to_string())
                .font(TextStyle::new(12.0, 400.0))
                .color(sk.dim)
                .wrap(),
        );
    }
    for (i, field) in s.wizard.add.fields.iter().enumerate() {
        let issue = if s.wizard.add.issue_field == Some(field.spec.id) {
            s.wizard.add.issue.as_deref()
        } else {
            None
        };
        c = c.child(field_view(field, issue, sk, narrow, FieldTarget::Add(i)));
    }
    c.child(
        primary("Continue", sk)
            .key(WizardPrimaryKey::raw())
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::Submit), tx)
            }),
    )
    .child(cancel_row(sk))
}

#[cfg(not(feature = "live"))]
fn cookies(s: &AppState, sk: &Skin, narrow: bool, url: &str) -> El {
    let mut c = col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(8.0)
                .radius(10.0)
                .fill(sk.danger.alpha(0.10))
                .border(1.0, sk.danger.alpha(0.28))
                .child(dot(sk.danger, 7.0))
                .child(
                    text(
                        "This build has no embedded browser. Paste the cookies from the session \
                         you already signed in with.",
                    )
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.dim)
                    .wrap()
                    .grow(1.0),
                ),
        )
        .child(
            text(url.to_string())
                .font(TextStyle::new(11.0, 500.0))
                .color(sk.faint)
                .truncate(),
        );
    for (i, field) in s.wizard.add.fields.iter().enumerate() {
        let issue = if s.wizard.add.issue_field == Some(field.spec.id) {
            s.wizard.add.issue.as_deref()
        } else {
            None
        };
        c = c.child(field_view(field, issue, sk, narrow, FieldTarget::Add(i)));
    }
    c.child(
        primary("Continue", sk)
            .key(WizardPrimaryKey::raw())
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::Submit), tx)
            }),
    )
    .child(cancel_row(sk))
}

#[cfg(not(feature = "live"))]
fn wait(s: &AppState, sk: &Skin, instructions: &str, display: Display) -> El {
    let mut c = col().w_full().px(16.0).py(16.0).gap(12.0).child(
        text(instructions.to_string())
            .font(TextStyle::new(12.0, 400.0))
            .color(sk.dim)
            .wrap(),
    );
    match display {
        Display::Qr => {
            let mut panel = col()
                .self_center()
                .size(232.0, 232.0)
                .radius(14.0)
                .fill(Color::WHITE)
                .border(1.0, sk.border)
                .shadow(10.0, 24.0, Color::BLACK.alpha(0.22))
                .center()
                .transition(motion::pop_in(0.92));
            if let Some(qr) = &s.wizard.qr {
                panel = panel.child(el().size(208.0, 208.0).pixels_fit(qr, SurfaceFit::Fit));
            }
            c = c.child(panel).child(
                text("Point your phone's camera at the code.")
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint)
                    .wrap(),
            );
        }
        Display::Code(code) => {
            let code_text = space_code(code);
            c = c.child(
                col()
                    .self_center()
                    .px(20.0)
                    .py(12.0)
                    .gap(4.0)
                    .radius(12.0)
                    .fill(sk.hover)
                    .border(1.0, sk.border)
                    .transition(motion::pop_in(0.92))
                    .child(
                        text(code_text)
                            .font(TextStyle::new(26.0, 700.0))
                            .color(sk.text),
                    )
                    .child(
                        text("Type this on your phone")
                            .font(TextStyle::new(10.5, 500.0))
                            .color(sk.faint),
                    ),
            );
            let copy = code.to_string();
            c = c.child(row().w_full().justify_center().child(
                quiet_button("Copy code", sk).on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    // A user press, never automatic: nothing copies a
                    // code the user did not ask for.
                    tx.copy(copy.clone());
                    s.update(AppMsg::Toast("Code copied".into()), tx);
                }),
            ));
        }
        Display::Nothing => {}
    }
    c.child(waiting_row(sk))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(el().grow(1.0))
                .child(
                    quiet_button("Cancel", sk)
                        .key(WizardCancelKey::raw())
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.update(AppMsg::Wizard(WizardMsg::CancelFlow), tx)
                        }),
                ),
        )
        .child(
            text(
                "This login expires in about 30 minutes. Nothing leaves this machine in the mock.",
            )
            .font(TextStyle::new(10.0, 400.0))
            .color(sk.faint)
            .wrap(),
        )
}

#[cfg(not(feature = "live"))]
fn waiting_row(sk: &Skin) -> El {
    row()
        .key(WizardWaitKey::raw())
        .w_full()
        .gap(8.0)
        .items_center()
        .justify_center()
        .py(2.0)
        .child(
            // Three slow breaths, then still: a finite sequence, so an open QR
            // panel costs no frames once it has played.
            dot(sk.accent, 8.0)
                .key(WizardPulseKey::raw())
                .looping(motion::wait_pulse()),
        )
        .child(
            text("Waiting for your phone…")
                .font(TextStyle::new(11.5, 500.0))
                .color(sk.dim),
        )
        .label("Waiting for your phone")
        .busy(true)
}

#[cfg(not(feature = "live"))]
fn complete(s: &AppState, sk: &Skin) -> El {
    let network = flows::label(s.wizard.add.network);
    col()
        .w_full()
        .px(16.0)
        .py(18.0)
        .gap(12.0)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(
                    el().size(56.0, 56.0)
                        .radius(28.0)
                        .gradient(sk.accent_top, sk.accent_bottom)
                        .center()
                        .shadow(12.0, 26.0, sk.accent.alpha(0.4))
                        .transition(motion::pop_in(0.6))
                        .motion(rune::tok::motion::POP)
                        .child(check_glyph(Color::WHITE)),
                )
                .child(
                    text(format!("{network} is connected"))
                        .font(TextStyle::new(16.0, 650.0))
                        .color(sk.text),
                )
                .child(
                    text(
                        "Your chats arrive as the bridge imports them. Nothing was sent to a \
                         real network.",
                    )
                    .font(TextStyle::new(11.5, 400.0))
                    .color(sk.faint)
                    .wrap()
                    .max_w(360.0),
                ),
        )
        .child(
            primary("Done", sk)
                .key(WizardPrimaryKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::Done), tx)
                }),
        )
}

fn footer(s: &AppState, sk: &Skin) -> El {
    let Some(kind) = s.wizard.sheet else {
        return el();
    };
    let live = s.backend.is_live();
    #[cfg(feature = "live")]
    let _ = live;
    #[cfg(feature = "live")]
    let note = match kind {
        SheetKind::SignIn => {
            "Your code is sent to Beeper only; just the session is kept, in the Keychain."
        }
    };
    #[cfg(not(feature = "live"))]
    let note = match kind {
        SheetKind::SignIn if live => {
            "Your code is sent to Beeper only; just the session is kept, in the Keychain."
        }
        SheetKind::SignIn => "Mock sign-in: no session is opened and no code is stored.",
        SheetKind::Add if live => "Networks are linked in Beeper itself; this build only signs in.",
        SheetKind::Add => "Mock provisioning: no live login is started by this build.",
    };
    row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], sk.border)
        .child(
            text(note)
                .font(TextStyle::new(9.5, 400.0))
                .color(sk.faint)
                .truncate(),
        )
}

// -- pieces -----------------------------------------------------------------

pub(super) fn steps_badge(label: &str, sk: &Skin) -> El {
    el().h(20.0)
        .px(8.0)
        .radius(10.0)
        .center()
        .self_start()
        .fill(sk.hover)
        .child(
            text(label.to_string())
                .font(TextStyle::new(9.5, 700.0))
                .color(sk.faint),
        )
}

pub(super) fn primary(label: &str, sk: &Skin) -> El {
    el().w_full()
        .h(34.0)
        .radius(10.0)
        .center()
        .gradient(sk.accent_top, sk.accent_bottom)
        .press_scale(0.98)
        .label(label)
        .role("button")
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.5, 650.0))
                .color(Color::WHITE),
        )
}

#[cfg(not(feature = "live"))]
pub(super) fn cancel_row(sk: &Skin) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(el().grow(1.0))
        .child(
            quiet_button("Cancel", sk)
                .key(WizardCancelKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::CancelFlow), tx)
                }),
        )
}

/// One labelled field: a real editor inside a bordered well, the hint under it,
/// and the friendly issue in place of the hint when this field is the one that
/// Which list a field's editor lives in. `on_edit` only attaches to an element
/// that *has* an input spec, so it must go on the `text_input` itself — on the
/// well around it Rune would silently ignore it and the field would look
/// focused and drop every keystroke.
pub(super) enum FieldTarget {
    SignIn(usize),
    #[cfg(not(feature = "live"))]
    Add(usize),
}

pub(super) fn field_view(
    field: &Field,
    issue: Option<&str>,
    sk: &Skin,
    narrow: bool,
    target: FieldTarget,
) -> El {
    let spec = field.spec;
    let invalid = issue.is_some();
    let mut input = widgets::text_input(&field.edit, TextStyle::new(13.0, 400.0), sk)
        .key(WizardFieldKey::new(spec.id))
        .w_full()
        .single_line()
        .label(spec.label)
        .placeholder("", sk.faint)
        .caret(sk.accent, sk.accent.alpha(0.22))
        .selection_color(sk.accent.alpha(0.26))
        .invalid(invalid)
        .on_input_change(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Wizard(WizardMsg::FieldChanged), tx)
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Wizard(WizardMsg::Submit), tx));
    if spec.kind.is_secret() {
        // The `TextEdit` is secure already; `.secure()` also redacts the
        // element, blocks copy and undo, and zeroes its buffers.
        input = input.secure();
    }
    input = match target {
        FieldTarget::SignIn(i) => {
            input.on_edit(move |s: &mut AppState| &mut s.wizard.sign_in.fields[i].edit)
        }
        #[cfg(not(feature = "live"))]
        FieldTarget::Add(i) => {
            input.on_edit(move |s: &mut AppState| &mut s.wizard.add.fields[i].edit)
        }
    };
    if field.edit.focused {
        input = input.autofocus();
    }
    let ring = if invalid { sk.danger } else { sk.border };
    let mut well = col()
        .w_full()
        .px(10.0)
        .py(8.0)
        .radius(10.0)
        .fill(if invalid {
            sk.danger.alpha(0.06)
        } else {
            sk.hover
        })
        .border(if invalid { 1.5 } else { 1.0 }, ring)
        .transition(motion::pop_in(0.98))
        .child(input);
    let hint = if !spec.hint.is_empty() {
        spec.hint.to_string()
    } else if !spec.placeholder.is_empty() {
        format!("e.g. {}", spec.placeholder)
    } else {
        String::new()
    };
    if !hint.is_empty() && !invalid {
        well = well.child(text(hint).font(TextStyle::new(10.0, 400.0)).color(sk.faint));
    }
    let mut outer = col()
        .w_full()
        .gap(4.0)
        .child(
            text(spec.label)
                .font(TextStyle::new(11.0, 550.0))
                .color(if invalid { sk.danger } else { sk.dim }),
        )
        .child(well);
    if let Some(issue) = issue {
        outer = outer.child(
            text(issue.to_string())
                .font(TextStyle::new(10.5, 500.0))
                .color(sk.danger)
                .wrap()
                .transition(motion::pop_in(0.96))
                .live_region(rune::LiveRegion::Polite),
        );
    }
    let _ = narrow;
    outer
}

#[cfg(not(feature = "live"))]
fn network_badge(net: Network, label: &str, sk: &Skin, size: f32) -> El {
    // A first-class network wears its official mark on the brand tile. The
    // rest (an add flow for a bridge outside the six) keep the generated
    // accent tile, where a Slack row reads better with its own initial than
    // with a dot.
    if let Some(tile) = crate::network_marks::tile(size, net) {
        return tile;
    }
    let accent = rune::tok::accent(net.accent_slot(), sk.dark);
    // `Network::Other` has a bullet for a badge; a Slack row reads better with
    // its own initial than with a dot.
    let badge = if net.badge() == "·" {
        label
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".into())
    } else {
        net.badge().to_string()
    };
    el().size(size, size)
        .radius(size * 0.34)
        .gradient(accent, accent.alpha(0.75))
        .center()
        .child(
            text(badge)
                .font(TextStyle::new(
                    if net.badge() == "·" {
                        size * 0.42
                    } else {
                        crate::view::widgets::badge_pt(net, size * 0.42)
                    },
                    750.0,
                ))
                .color(Color::WHITE)
                .a11y_hidden(),
        )
}

#[cfg(not(feature = "live"))]
fn check_glyph(color: Color) -> El {
    el().size(22.0, 22.0)
        .child(
            el().absolute(1.0, 12.0)
                .size(9.0, 2.4)
                .radius(1.2)
                .fill(color)
                .rotate(0.9),
        )
        .child(
            el().absolute(6.0, 9.0)
                .size(15.0, 2.4)
                .radius(1.2)
                .fill(color)
                .rotate(-0.75),
        )
}

/// Back's chevron points the way the screen will slide.
fn icon_chevron_back(color: Color) -> El {
    el().size(8.0, 12.0)
        .child(
            el().absolute(0.6, 1.2)
                .size(7.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(-0.78),
        )
        .child(
            el().absolute(0.6, 9.2)
                .size(7.0, 1.6)
                .radius(0.8)
                .fill(color)
                .rotate(0.78),
        )
}

/// "DEMO-7H3K" → "DEMO–7H3K": an en dash spaces the two groups without the
/// hyphen reading as a minus at 26 pt.
#[cfg(not(feature = "live"))]
fn space_code(code: &str) -> String {
    code.replace('-', "–")
}
