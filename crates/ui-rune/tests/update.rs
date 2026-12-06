#![cfg(not(feature = "live"))]

//! The self-updater's surfaces (docs/research/auto-update.md), driven through
//! Rune's `Runtime` with a scripted engine: no network, no installed app.
//!
//! * A build without an updater shows nothing new (the About golden holds).
//! * With one, About shows the card; "Check now" runs a check; a staged build
//!   puts "Restart to update" in the inbox header and the About card, and a
//!   press applies it with a relaunch.
//! * A staged build that was never clicked installs when the app quits.

use std::sync::{Arc, Mutex};

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{InboxUpdateKey, SettingsToggleKey, SettingsUpdateKey};
use booplet_rune::settings::{Pref, Section, SettingsMsg};
use booplet_rune::update::{BuildInfo, Engine, Event, Sink, Staged, Status, Updates};
use booplet_rune::view;
use rune::{Env, Runtime, Tx};

#[derive(Clone, Default)]
struct Fake {
    /// Events each check replays, in order.
    script: Arc<Mutex<Vec<Vec<Event>>>>,
    checks: Arc<Mutex<u32>>,
    applied: Arc<Mutex<Vec<(u64, bool)>>>,
}

impl Engine for Fake {
    fn check(&mut self, sink: Sink) {
        *self.checks.lock().unwrap() += 1;
        let events = {
            let mut script = self.script.lock().unwrap();
            if script.is_empty() {
                vec![Event::UpToDate]
            } else {
                script.remove(0)
            }
        };
        for event in events {
            sink.send(event);
        }
    }

    fn apply(&mut self, staged: &Staged, relaunch: bool) -> Result<(), String> {
        self.applied.lock().unwrap().push((staged.build, relaunch));
        Ok(())
    }
}

fn staged(build: u64) -> Staged {
    Staged {
        build,
        version: "0.1.0".into(),
        installed: "/Applications/Booplet.app".into(),
        app: format!("/Applications/.booplet-update/{build}/unpacked/Booplet.app").into(),
    }
}

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (1200.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn settle(rt: &mut Runtime<AppState>) {
    for _ in 0..24 {
        rt.frame(1.0 / 60.0);
    }
}

fn with_fake(fake: &Fake) -> AppState {
    let mut state = AppState::fixture();
    state.updates = Updates::with_engine(
        Box::new(fake.clone()),
        BuildInfo::from_env(Some("100"), Some("edge"), Some("abcdef0123")),
    );
    state
}

fn open_about(rt: &mut Runtime<AppState>) {
    for msg in [SettingsMsg::Open, SettingsMsg::Section(Section::About)] {
        rt.state.update(AppMsg::Settings(msg), &mut Tx::default());
    }
    rt.invalidate();
    settle(rt);
}

fn tap(rt: &mut Runtime<AppState>, key: &str) {
    let Some((rect, _)) = rt.presented(key) else {
        panic!("{key} is not on screen, so it cannot be pressed");
    };
    let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

#[test]
fn a_build_without_an_updater_shows_nothing_new() {
    let mut rt = runtime(AppState::fixture());
    assert!(!rt.state.updates.enabled());
    open_about(&mut rt);
    assert!(rt.presented(SettingsUpdateKey::raw().as_str()).is_none());
    assert!(
        rt.presented(SettingsToggleKey::new(Pref::AutoUpdate.id()).as_str())
            .is_none()
    );
    assert!(rt.presented(InboxUpdateKey::raw().as_str()).is_none());
}

#[test]
fn check_now_runs_a_check_and_reports_up_to_date() {
    let fake = Fake::default();
    let mut rt = runtime(with_fake(&fake));
    open_about(&mut rt);
    assert!(
        rt.presented(SettingsToggleKey::new(Pref::AutoUpdate.id()).as_str())
            .is_some()
    );
    tap(&mut rt, SettingsUpdateKey::raw().as_str());
    assert_eq!(*fake.checks.lock().unwrap(), 1);
    settle(&mut rt);
    assert_eq!(rt.state.updates.status, Status::UpToDate);
    assert!(rt.presented(InboxUpdateKey::raw().as_str()).is_none());
}

#[test]
fn a_staged_build_offers_restart_and_applies_with_a_relaunch() {
    let fake = Fake::default();
    fake.script.lock().unwrap().push(vec![
        Event::Downloading {
            build: 101,
            done: 1,
            total: 2,
        },
        Event::Ready(staged(101)),
    ]);
    let mut rt = runtime(with_fake(&fake));
    rt.state.update(
        AppMsg::Update(booplet_rune::update::UpdateMsg::CheckNow),
        &mut Tx::default(),
    );
    rt.invalidate();
    settle(&mut rt);
    assert_eq!(rt.state.updates.ready(), Some(&staged(101)));
    assert!(
        rt.state.toasts.iter().any(|t| t.text.contains("101")),
        "a ready build toasts once"
    );
    assert!(rt.presented(InboxUpdateKey::raw().as_str()).is_some());

    tap(&mut rt, InboxUpdateKey::raw().as_str());
    assert_eq!(*fake.applied.lock().unwrap(), vec![(101, true)]);
    assert_eq!(rt.state.updates.status, Status::Installed(101));
    settle(&mut rt);
    assert!(rt.presented(InboxUpdateKey::raw().as_str()).is_none());
}

#[test]
fn an_unclicked_staged_build_installs_at_quit_once() {
    let fake = Fake::default();
    fake.script
        .lock()
        .unwrap()
        .push(vec![Event::Ready(staged(102))]);
    let mut rt = runtime(with_fake(&fake));
    rt.state.updates.check_now(0.0);
    settle(&mut rt);
    assert!(rt.state.updates.ready().is_some());
    rt.state.saving_for_quit();
    rt.state.saving_for_quit();
    assert_eq!(*fake.applied.lock().unwrap(), vec![(102, false)]);
}

#[test]
fn the_first_automatic_check_runs_after_the_startup_delay() {
    let fake = Fake::default();
    let mut rt = runtime(with_fake(&fake));
    assert_eq!(*fake.checks.lock().unwrap(), 0, "not during startup");
    for _ in 0..4 {
        rt.frame(booplet_rune::update::FIRST_CHECK_AFTER);
    }
    assert_eq!(*fake.checks.lock().unwrap(), 1);
    assert_eq!(rt.state.updates.status, Status::UpToDate);
}

#[test]
fn turning_automatic_checks_off_keeps_the_timer_quiet() {
    let fake = Fake::default();
    let mut state = with_fake(&fake);
    state.update(
        AppMsg::Settings(SettingsMsg::Pref(Pref::AutoUpdate)),
        &mut Tx::default(),
    );
    assert!(!state.settings.updates.auto_check);
    let mut rt = runtime(state);
    // Well past the first-check delay.
    for _ in 0..4 {
        rt.frame(booplet_rune::update::FIRST_CHECK_AFTER);
    }
    assert_eq!(*fake.checks.lock().unwrap(), 0);
}
