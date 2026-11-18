#![cfg(not(feature = "live"))]

//! Every key the view creates must resolve.
//!
//! Rune's key lookups are by string and a miss is silent (`id_index` returns 0
//! in the bake-off, i.e. the wrong chat rather than a panic). The typed key
//! newtypes make a *typo* a compile error; this test covers the other half: a
//! key that is spelled right but never mounted.

use beeper_lite_rune::keys::{
    ComposerKey, InboxNewChatKey, InboxSearchKey, InboxSettingsKey, RootKey, SidebarKey,
    TimelineKey,
};
use beeper_lite_rune::{AppState, view};
use rune::{Env, Runtime};

fn runtime(w: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn the_common_keys_resolve() {
    let rt = runtime(1200.0);
    let keys: Vec<String> = vec![
        RootKey::raw().into(),
        SidebarKey::raw().into(),
        ComposerKey::raw().into(),
        beeper_lite_rune::keys::ChatListKey::raw().into(),
        beeper_lite_rune::keys::ChatRowsKey::raw().into(),
        InboxSearchKey::raw().into(),
        InboxNewChatKey::raw().into(),
        InboxSettingsKey::raw().into(),
        // The curated first chat's tail is mounted (the timeline sticks to the
        // bottom), so its message and body keys must resolve too.
        beeper_lite_rune::keys::MessageRowKey::new("cur-7").into(),
        beeper_lite_rune::keys::MessageBodyKey::new("cur-7").into(),
        beeper_lite_rune::keys::MessageBubbleKey::new("cur-7").into(),
    ];
    for key in keys {
        assert!(rt.presented(&key).is_some(), "key {key} has no element");
    }
    let chat = rt.state.selected.clone();
    assert!(rt.presented(TimelineKey::new(&chat).as_str()).is_some());
    assert!(
        rt.presented(beeper_lite_rune::keys::TimelineRowsKey::raw().as_str())
            .is_some()
    );
}

#[test]
fn compact_keys_resolve_without_the_sidebar() {
    let rt = runtime(400.0);
    assert!(rt.presented(RootKey::raw().as_str()).is_some());
    assert!(rt.presented(ComposerKey::raw().as_str()).is_some());
    assert!(rt.presented(SidebarKey::raw().as_str()).is_none());
    // The icon rail is gone at every width: there is no node to resolve.
    assert!(
        rt.presented("rail").is_none(),
        "no rail in the compact shell"
    );
}

#[test]
fn the_wide_shell_has_no_rail_either() {
    let rt = runtime(1200.0);
    assert!(rt.presented(SidebarKey::raw().as_str()).is_some());
    assert!(rt.presented("rail").is_none(), "no rail in the wide shell");
}

#[test]
fn the_compact_inbox_page_mounts_the_same_keys() {
    let mut rt = runtime(400.0);
    // Let `poll` sample the drawn width (one frame behind the first layout).
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.state.quiet(beeper_lite_rune::AppMsg::CompactBack);
    rt.invalidate();
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    for key in [
        SidebarKey::raw().as_str().to_string(),
        beeper_lite_rune::keys::ChatListKey::raw()
            .as_str()
            .to_string(),
        beeper_lite_rune::keys::ChatRowsKey::raw()
            .as_str()
            .to_string(),
        beeper_lite_rune::keys::CompactPageKey::new("inbox")
            .as_str()
            .to_string(),
    ] {
        assert!(
            rt.presented(key.as_str()).is_some(),
            "compact inbox key {key} has no element"
        );
    }
    assert!(rt.presented(ComposerKey::raw().as_str()).is_none());
}

#[test]
fn the_composer_and_upload_keys_keep_their_wire_strings() {
    // QA round 2 (P3-1): these were the six stringly keys Batch B/E added. The
    // newtype is the compile-time half; this pins the strings so a rename is a
    // visible diff, not a silently unresolved key.
    use beeper_lite_rune::keys::{
        ComposerDropHintKey, StagedSizeKey, StagedThumbKey, UploadRingDotKey, UploadRingKey,
    };
    assert_eq!(ComposerDropHintKey::raw().as_str(), "composer-drop-hint");
    assert_eq!(StagedThumbKey::raw().as_str(), "staged-thumb");
    assert_eq!(StagedSizeKey::raw().as_str(), "staged-size");
    assert_eq!(UploadRingKey::raw().as_str(), "upload-ring");
    assert_eq!(UploadRingDotKey::new("3").as_str(), "upload-ring-dot-3");
}

#[test]
fn every_inbox_row_key_is_its_chat_id() {
    let rt = runtime(1200.0);
    // The virtual list only mounts a window, so check the rows that are built.
    let mut found = 0;
    for chat in rt.state.chats.iter().take(40) {
        let key = beeper_lite_rune::keys::ChatRowKey::new(&chat.id);
        if rt.presented(key.as_str()).is_some() {
            found += 1;
        }
    }
    assert!(found > 0, "at least one inbox row is mounted");
}
