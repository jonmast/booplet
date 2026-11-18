#![cfg(not(feature = "live"))]

//! QA round 1 (P1-2): every text field's ink comes from the palette.
//!
//! Rune's `text_input` defaults to white, which made the light palette's white
//! cards unreadable. The view now goes through `view::widgets::text_input`,
//! which takes the skin. This test mounts each surface in the light palette and
//! asserts the reported text colour is `Skin::text` (and clears AA on the card),
//! so a future field that bypasses the wrapper fails here even if its golden is
//! only reviewed by eye.

use beeper_lite_rune::app::{AppMsg, AppState};
use beeper_lite_rune::keys::{
    ComposerKey, FindInputKey, SearchInputKey, SwitcherInputKey, WizardFieldKey,
};
use beeper_lite_rune::search_state::SearchMsg;
use beeper_lite_rune::theme::{Skin, contrast};
use beeper_lite_rune::view;
use beeper_lite_rune::wizard::WizardMsg;
use rune::{Env, Runtime};

fn runtime(w: f32, h: f32, dark: bool) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, h), Env::new(dark, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn settle(rt: &mut Runtime<AppState>) {
    for _ in 0..24 {
        rt.frame(1.0 / 60.0);
    }
}

fn update(rt: &mut Runtime<AppState>, msg: AppMsg) {
    rt.update(|s, tx| s.update(msg, tx));
    rt.frame(1.0 / 60.0);
}

/// The ink an element reports for its text, by key.
fn ink(rt: &Runtime<AppState>, key: &str) -> Option<rune::Color> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.text_color)
}

fn assert_field_ink(rt: &Runtime<AppState>, key: &str, sk: &Skin, what: &str) {
    let colour = ink(rt, key)
        .unwrap_or_else(|| panic!("{what} field `{key}` is not mounted with a text colour"));
    assert_eq!(
        colour.hex(),
        sk.text.hex(),
        "{what} field `{key}` must draw Skin::text, not Rune's default white"
    );
    let ratio = contrast(colour, sk.card);
    assert!(
        ratio >= 4.5,
        "{what} field ink on the {} card is {ratio:.2}:1",
        if sk.dark { "dark" } else { "light" }
    );
}

#[test]
fn every_text_field_draws_the_light_palettes_ink() {
    let sk = Skin::new(false);

    // Composer, with a real draft so the assertion covers typed text.
    let mut rt = runtime(1200.0, 800.0, false);
    rt.state.composer.text = "hello from the light theme".into();
    rt.state.composer.focus = rt.state.composer.text.len();
    rt.state.composer.anchor = rt.state.composer.focus;
    rt.invalidate();
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("hello from the light theme")),
        "the draft is on screen"
    );
    assert_field_ink(&rt, ComposerKey::raw().as_str(), &sk, "composer");

    // The Ctrl+K switcher.
    let mut rt = runtime(1000.0, 800.0, false);
    update(&mut rt, AppMsg::OpenSwitcher);
    rt.state.switcher.text = "des".into();
    rt.invalidate();
    settle(&mut rt);
    assert_field_ink(&rt, SwitcherInputKey::raw().as_str(), &sk, "switcher");

    // The find bar, then the global search layer (the same query state).
    let mut rt = runtime(1000.0, 800.0, false);
    update(&mut rt, AppMsg::Search(SearchMsg::FindInChat));
    settle(&mut rt);
    assert_field_ink(&rt, FindInputKey::raw().as_str(), &sk, "find");

    let mut rt = runtime(1000.0, 800.0, false);
    update(&mut rt, AppMsg::Search(SearchMsg::Open));
    rt.state.search.query.text = "the".into();
    rt.invalidate();
    settle(&mut rt);
    assert_field_ink(&rt, SearchInputKey::raw().as_str(), &sk, "search");

    // Every wizard field: the accounts sheet's sign-in email and the add-account
    // form's visible and secure wells.
    let mut rt = runtime(1200.0, 800.0, false);
    update(&mut rt, AppMsg::Wizard(WizardMsg::Open));
    update(
        &mut rt,
        AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
    );
    settle(&mut rt);
    assert_field_ink(&rt, WizardFieldKey::new("email").as_str(), &sk, "sign-in");

    let mut rt = runtime(1200.0, 800.0, false);
    update(&mut rt, AppMsg::Wizard(WizardMsg::Open));
    update(&mut rt, AppMsg::Wizard(WizardMsg::AddAccount));
    update(
        &mut rt,
        AppMsg::Wizard(WizardMsg::ChooseNetwork("imessage")),
    );
    settle(&mut rt);
    for id in ["apple_id", "password"] {
        assert_field_ink(&rt, WizardFieldKey::new(id).as_str(), &sk, "wizard");
    }
}

#[test]
fn a_field_keeps_the_dark_palettes_ink_too() {
    let sk = Skin::new(true);
    let mut rt = runtime(1200.0, 800.0, true);
    rt.state.composer.text = "dark".into();
    rt.invalidate();
    settle(&mut rt);
    assert_field_ink(&rt, ComposerKey::raw().as_str(), &sk, "composer");
}
