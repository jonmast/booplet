//! `booplet-rune` — the Rune binary.
//!
//! The backend is chosen at compile time. With `--features live` this binary is
//! the real app: it opens the stored Beeper account, or shows the in-app sign-in
//! sheet when there is no session; the mock backend, fixtures and scenes are not
//! compiled in, and headless tooling flags are refused. Without `live` it is the
//! deterministic mock used by the scenes, snapshots and tests.
//!
//! Scenes: `wide`, `switcher`, `new-chat`, `history`, `typing`, `stream`,
//! `lightbox`, `group`, `lab` (non-live builds only).

#[cfg(not(feature = "live"))]
use booplet_rune::app::AppMsg;
use booplet_rune::app::AppState;
use booplet_rune::input::{on_key, poll};
use booplet_rune::view;
use rune::AppSpec;

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

#[cfg(not(feature = "live"))]
mod scenes {
    use super::*;

    pub(super) fn scene_none(_: &mut AppState) {}

    pub(super) fn scene_switcher(s: &mut AppState) {
        s.quiet(AppMsg::OpenSwitcher);
        s.switcher.text = "des".into();
        s.switcher.focus = s.switcher.text.len();
        s.switcher.anchor = s.switcher.focus;
        s.switcher_active = 0;
    }

    /// The new-chat dialog (booplet-k6o) over the mock's contact books.
    pub(super) fn scene_new_chat(s: &mut AppState) {
        s.quiet(AppMsg::NewChat(booplet_rune::new_chat::NewChatMsg::Open));
    }

    /// The dialog's typed-lookup state: a phone number the bridge resolves.
    pub(super) fn scene_new_chat_lookup(s: &mut AppState) {
        s.quiet(AppMsg::NewChat(booplet_rune::new_chat::NewChatMsg::Open));
        s.new_chat.query = rune::TextEdit::new("+1 415 555 0199");
        s.new_chat.query.focus = s.new_chat.query.text.len();
        s.new_chat.query.anchor = s.new_chat.query.focus;
        s.quiet(AppMsg::NewChat(booplet_rune::new_chat::NewChatMsg::Changed));
        s.quiet(AppMsg::NewChat(booplet_rune::new_chat::NewChatMsg::Accept));
    }

    /// The forward picker (booplet-njt) over the open chat's newest message.
    pub(super) fn scene_forward(s: &mut AppState) {
        if let Some(id) = s.timeline.last().map(|m| m.id.clone()) {
            s.quiet(AppMsg::Forward(booplet_rune::forward::ForwardMsg::Open(id)));
        }
    }

    /// The favourites strip mid-drag (booplet-8af): the first chip is held over
    /// the third slot and the two it passes have sprung aside.
    pub(super) fn scene_favourites_drag(s: &mut AppState) {
        let ids: Vec<String> = booplet_rune::favourites::ordered_favourites(s)
            .iter()
            .map(|chat| chat.id.clone())
            .collect();
        if let Some(id) = ids.first() {
            s.fav_drag = Some(booplet_rune::favourites::FavDrag {
                id: id.clone(),
                from: 0,
                to: 2,
                dx: 118.0,
                dy: 1.0,
                moved: true,
            });
        }
    }

    pub(super) fn scene_history(s: &mut AppState) {
        for _ in 0..3 {
            s.quiet(AppMsg::LoadOlder);
        }
    }

    pub(super) fn scene_typing(s: &mut AppState) {
        s.composer.text =
            "So: balcony until four, smaller kitchen — I say we take it.\nWhat do you think?"
                .into();
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
    }

    pub(super) fn scene_stream(s: &mut AppState) {
        s.stream = true;
    }

    pub(super) fn scene_lightbox(s: &mut AppState) {
        let pick = s
            .timeline
            .iter()
            .find(|m| m.id == "cur-5")
            .or_else(|| s.timeline.iter().find(|m| m.photo.is_some()))
            .map(|m| m.id.clone());
        if let Some(id) = pick {
            s.quiet(AppMsg::OpenLightbox(id));
        }
    }

    pub(super) fn scene_group(s: &mut AppState) {
        let pick = s
            .chats
            .iter()
            .find(|c| !c.is_dm && c.name.contains("Family"))
            .or_else(|| s.chats.iter().find(|c| !c.is_dm))
            .map(|c| c.id.clone());
        if let Some(id) = pick {
            s.quiet(AppMsg::Select(id));
        }
    }

    pub(super) fn scene_lab(s: &mut AppState) {
        s.lab = true;
    }

    // P7 — the keyboard shortcut sheet. It is rendered from `shortcuts::ROWS`, so the
    // still is the table at this platform's spelling, not a second copy.
    pub(super) fn scene_shortcuts(s: &mut AppState) {
        s.quiet(AppMsg::Help(true));
    }

    // P1 — inbox states. There is no icon rail; the sidebar needs
    // `width >= WIDE_AT` (700 after the rail was removed), so 400 is the compact
    // inbox and 700/1000/1400 show the pane with its chips and counts.

    pub(super) fn scene_inbox_unread(s: &mut AppState) {
        s.quiet(AppMsg::Filter(booplet_ui_model::model::InboxFilter::Unread));
    }

    pub(super) fn scene_inbox_pinned(s: &mut AppState) {
        s.quiet(AppMsg::Filter(booplet_ui_model::model::InboxFilter::Pinned));
    }

    pub(super) fn scene_inbox_network(s: &mut AppState) {
        s.quiet(AppMsg::Filter(
            booplet_ui_model::model::InboxFilter::Network(
                booplet_ui_model::model::Network::WhatsApp,
            ),
        ));
    }

    pub(super) fn scene_inbox_archive(s: &mut AppState) {
        // A plausible Archive: every seventh chat, some still unread. Requests are
        // sorted by the same pin/recency rule as the inbox.
        for (i, chat) in s.chats.iter_mut().enumerate() {
            if i % 7 == 0 {
                chat.archived = true;
                chat.pinned = false;
                chat.unread = (i % 4) as u32;
                chat.mention = i % 21 == 0;
            }
        }
        s.chats.sort_by(booplet_ui_model::model::inbox_order);
        s.quiet(AppMsg::Filter(
            booplet_ui_model::model::InboxFilter::Archived,
        ));
    }

    pub(super) fn scene_inbox_zero(s: &mut AppState) {
        // Inbox zero: everything archived, so All is empty and the empty state
        // offers the Archive.
        for chat in s.chats.iter_mut() {
            chat.archived = true;
        }
        s.quiet(AppMsg::Filter(booplet_ui_model::model::InboxFilter::All));
    }

    /// E — the compact shell's inbox root page. The chat covers it at a narrow
    /// width; this scene is the list underneath (Back, Escape, Alt+Left and Ctrl+0
    /// all land here).
    pub(super) fn scene_inbox_compact(s: &mut AppState) {
        s.compact_list_viewed = true;
    }

    pub(super) fn scene_inbox_disconnected(s: &mut AppState) {
        if let Some(account) = s
            .accounts
            .iter_mut()
            .find(|a| a.network == booplet_ui_model::model::Network::Signal)
        {
            account.state = booplet_ui_model::model::AccountState::Disconnected;
            account.message = Some("Reconnect Signal on your phone".into());
        }
    }

    /// The favourites grid (D1): nine unarchived pins across both lines, with an
    /// unread, a mention, a muted chat and the open chat's ring, so the still shows
    /// every cell state at once.
    pub(super) fn scene_inbox_favourites(s: &mut AppState) {
        let ids: Vec<String> = s.visible_ids();
        for (i, id) in ids.iter().take(9).enumerate() {
            if let Some(chat) = s.chats.iter_mut().find(|c| &c.id == id) {
                chat.pinned = true;
                chat.archived = false;
                match i {
                    1 => chat.unread = 2,
                    2 => {
                        chat.unread = 1;
                        chat.mention = true;
                    }
                    3 => {
                        chat.unread = 4;
                        chat.muted = true;
                    }
                    4 => chat.unread = 1,
                    _ => {}
                }
            }
        }
        // Open a middle favourite, so the accent ring is not on the first cell.
        if let Some(open) = ids.get(2) {
            s.quiet(AppMsg::Select(open.clone()));
        }
    }

    // P3 — the composer's emoji surfaces. The picker is open in the stills so the panel, its
    // attachment to the composer and the filtered grid are reviewable; the strip/trace scripts
    // exercise the same states over time.

    pub(super) fn scene_emoji(s: &mut AppState) {
        s.quiet(AppMsg::TogglePicker);
    }

    pub(super) fn scene_emoji_search(s: &mut AppState) {
        // The draft keeps its text while the picker filters: typing goes to the panel, not the
        // message.
        s.composer.text = "see you at 7, bring".into();
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
        s.quiet(AppMsg::TogglePicker);
        s.quiet(AppMsg::PickerText("fire".into()));
    }

    pub(super) fn scene_emoji_tone(s: &mut AppState) {
        s.quiet(AppMsg::TogglePicker);
        s.quiet(AppMsg::PickerTone(3));
        s.quiet(AppMsg::PickerCategory(Some(1))); // People
    }

    pub(super) fn scene_shortcode(s: &mut AppState) {
        s.composer.text = "dinner was great — now :thu".into();
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
        s.quiet(AppMsg::ComposeChanged);
    }

    pub(super) fn scene_reply(s: &mut AppState) {
        let target = s
            .timeline
            .iter()
            .rev()
            .find(|m| !m.notice && !m.mine)
            .map(|m| {
                (
                    m.sender.clone(),
                    booplet_rune::util::one_line(&m.body, 72),
                    Some(m.id.clone()),
                )
            });
        if let Some((sender, excerpt, msg_id)) = target {
            s.quiet(AppMsg::ReplyTo {
                sender,
                excerpt,
                msg_id,
            });
            s.composer.text = "on my way".into();
            s.composer.focus = s.composer.text.len();
            s.composer.anchor = s.composer.focus;
        }
    }

    pub(super) fn scene_edit(s: &mut AppState) {
        let target = s
            .timeline
            .iter()
            .rev()
            .find(|m| m.mine && !m.notice && !m.redacted && !m.body.trim().is_empty())
            .map(|m| m.id.clone());
        if let Some(id) = target {
            s.quiet(AppMsg::EditMessage(id));
        }
    }

    pub(super) fn scene_attach(s: &mut AppState) {
        s.quiet(AppMsg::ToggleAttach);
    }

    pub(super) fn scene_attach_staged(s: &mut AppState) {
        s.quiet(AppMsg::ToggleAttach);
        s.quiet(AppMsg::StageAttach(
            booplet_rune::compose_mode::AttachKind::Photo,
        ));
        s.composer.text = "from the roof".into();
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
    }

    /// Batch B: a picked image staged with a caption (the attach row's thumbnail,
    /// name and size). The tooling run installs the fixture picker, so no dialog is
    /// ever opened.
    pub(super) fn scene_attach_photo(s: &mut AppState) {
        s.quiet(AppMsg::ToggleAttach);
        s.quiet(AppMsg::StageAttach(
            booplet_rune::compose_mode::AttachKind::Photo,
        ));
        s.composer.text = "from the roof".into();
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
    }

    /// Batch B: a picked file, showing the kind, the real name and its size.
    pub(super) fn scene_attach_file(s: &mut AppState) {
        s.quiet(AppMsg::ToggleAttach);
        s.quiet(AppMsg::StageAttach(
            booplet_rune::compose_mode::AttachKind::File,
        ));
        s.composer.text = "the notes you asked for".into();
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
    }

    pub(super) fn scene_counter(s: &mut AppState) {
        // Past `compose_mode::COUNT_AT`, so the counter is on screen; the body is a plausible
        // long message, not a wall of one character.
        s.composer.text = "Long story short: the plumber came back, the boiler is fine, and the \
leak was the radiator valve. "
            .repeat(9);
        s.composer.focus = s.composer.text.len();
        s.composer.anchor = s.composer.focus;
    }
}

#[cfg(not(feature = "live"))]
use scenes::*;

#[cfg(not(feature = "live"))]
fn scene_table() -> &'static [(&'static str, fn(&mut AppState))] {
    &[
        ("wide", scene_none),
        ("switcher", scene_switcher),
        ("new-chat", scene_new_chat),
        ("new-chat-lookup", scene_new_chat_lookup),
        ("forward", scene_forward),
        ("favourites-drag", scene_favourites_drag),
        ("history", scene_history),
        ("typing", scene_typing),
        ("stream", scene_stream),
        ("lightbox", scene_lightbox),
        ("group", scene_group),
        ("lab", scene_lab),
        ("shortcuts", scene_shortcuts),
        // P5 — the settings surface. One still per section, plus a light
        // palette on a dark window, compact density, an armed delete and the
        // recovered-store banner.
        ("settings", booplet_rune::settings_scenes::appearance),
        (
            "settings-notifications",
            booplet_rune::settings_scenes::notifications,
        ),
        ("settings-accounts", booplet_rune::settings_scenes::accounts),
        ("settings-privacy", booplet_rune::settings_scenes::privacy),
        ("settings-about", booplet_rune::settings_scenes::about),
        ("settings-accent", booplet_rune::settings_scenes::accent),
        ("settings-light", booplet_rune::settings_scenes::light),
        ("settings-compact", booplet_rune::settings_scenes::compact),
        ("settings-delete", booplet_rune::settings_scenes::delete),
        ("settings-notice", booplet_rune::settings_scenes::notice),
        ("settings-narrow", booplet_rune::settings_scenes::narrow),
        ("inbox-unread", scene_inbox_unread),
        ("inbox-pinned", scene_inbox_pinned),
        ("inbox-network", scene_inbox_network),
        ("inbox-archive", scene_inbox_archive),
        ("inbox-zero", scene_inbox_zero),
        ("inbox-disconnected", scene_inbox_disconnected),
        ("inbox-favourites", scene_inbox_favourites),
        ("inbox-compact", scene_inbox_compact),
        ("accounts", booplet_rune::wizard_scenes::accounts),
        (
            "accounts-attention",
            booplet_rune::wizard_scenes::accounts_attention,
        ),
        (
            "accounts-empty",
            booplet_rune::wizard_scenes::accounts_empty,
        ),
        ("wizard-networks", booplet_rune::wizard_scenes::networks),
        ("wizard-flows", booplet_rune::wizard_scenes::flows),
        ("wizard-qr", booplet_rune::wizard_scenes::qr),
        ("wizard-code", booplet_rune::wizard_scenes::code),
        ("wizard-form", booplet_rune::wizard_scenes::form),
        ("wizard-invalid", booplet_rune::wizard_scenes::form_invalid),
        ("wizard-cookies", booplet_rune::wizard_scenes::cookies),
        ("wizard-complete", booplet_rune::wizard_scenes::complete),
        ("wizard-signin", booplet_rune::wizard_scenes::signin),
        (
            "wizard-signin-code",
            booplet_rune::wizard_scenes::signin_code,
        ),
        ("wizard-recovery", booplet_rune::wizard_scenes::recovery),
        ("emoji", scene_emoji),
        ("emoji-search", scene_emoji_search),
        ("emoji-tone", scene_emoji_tone),
        ("shortcode", scene_shortcode),
        ("reply", scene_reply),
        ("edit", scene_edit),
        // P2 — the timeline bubble matrix. One close-up fixture per variant.
        ("timeline-media", booplet_rune::timeline_scenes::media),
        ("timeline-replies", booplet_rune::timeline_scenes::replies),
        (
            "timeline-reactions",
            booplet_rune::timeline_scenes::reactions,
        ),
        ("timeline-links", booplet_rune::timeline_scenes::links),
        ("timeline-states", booplet_rune::timeline_scenes::states),
        ("timeline-group", booplet_rune::timeline_scenes::group),
        ("timeline-heic", booplet_rune::timeline_scenes::heic),
        ("timeline-text", booplet_rune::timeline_scenes::text),
        // D2 — the message menu, reaction picker, who-reacted, source sheet
        // and the received typing indicator.
        (
            "context-menu",
            booplet_rune::timeline_menu_scenes::context_menu,
        ),
        (
            "context-menu-mine",
            booplet_rune::timeline_menu_scenes::context_menu_mine,
        ),
        (
            "reaction-picker",
            booplet_rune::timeline_menu_scenes::reaction_picker,
        ),
        (
            "reaction-picker-mine",
            booplet_rune::timeline_menu_scenes::reaction_picker_mine,
        ),
        ("reactors", booplet_rune::timeline_menu_scenes::reactors),
        ("source", booplet_rune::timeline_menu_scenes::source),
        (
            "typing-indicator",
            booplet_rune::timeline_menu_scenes::typing,
        ),
        (
            "typing-expire",
            booplet_rune::timeline_menu_scenes::typing_expire,
        ),
        ("attach", scene_attach),
        ("attach-staged", scene_attach_staged),
        ("attach-photo", scene_attach_photo),
        ("attach-file", scene_attach_file),
        ("counter", scene_counter),
        // P11 — chat info, the find bar, global search and the toast policy.
        ("info", booplet_rune::info_scenes::docked),
        ("info-group", booplet_rune::info_scenes::group),
        ("info-empty", booplet_rune::info_scenes::empty),
        ("find", booplet_rune::search_scenes::find_hits),
        ("find-none", booplet_rune::search_scenes::find_none),
        ("find-snippet", booplet_rune::search_scenes::find_snippet),
        ("search", booplet_rune::search_scenes::search_all),
        (
            "search-messages",
            booplet_rune::search_scenes::search_messages,
        ),
        ("notify", booplet_rune::search_scenes::notify),
        ("notify-muted", booplet_rune::search_scenes::notify_muted),
        // P6 — the lightbox, galleries, voice, stickers, HEIC and video.
        ("media-photo", booplet_rune::media_scenes::photo),
        ("media-gallery", booplet_rune::media_scenes::gallery),
        ("media-zoom", booplet_rune::media_scenes::zoom),
        ("media-video", booplet_rune::media_scenes::video),
        ("media-video-open", booplet_rune::media_scenes::video_open),
        ("media-voice", booplet_rune::media_scenes::voice),
        ("media-stickers", booplet_rune::media_scenes::stickers),
        ("media-heic", booplet_rune::media_scenes::heic),
        (
            "media-sticker-full",
            booplet_rune::media_scenes::sticker_full,
        ),
    ]
}

#[cfg(feature = "live")]
fn scene_table() -> &'static [(&'static str, fn(&mut AppState))] {
    &[]
}

/// The name Rune's single-instance socket/pipe is bound to. Reverse-DNS, as
/// the launcher and the desktop entry identify the app.
const INSTANCE_ID: &str = "org.booplet.Booplet";

/// What this launch is, decided before anything touches the store or a session.
#[derive(Debug, PartialEq, Eq)]
enum Launch {
    /// `--snap`/`--scene`/…: never claims the instance and never opens a store.
    Headless,
    /// The one process: run the app.
    First,
    /// A later launch the running instance accepted; this process exits 0.
    Handoff,
    /// `--reopen` with nothing to hand off to (the lock belongs to a QA run):
    /// exit 1 without opening the store.
    ReopenNoInstance,
}

/// The single-instance half of close-to-tray, pulled out so it has no D-Bus or
/// window in its test.
fn launch_decision(headless: bool, reopen: bool, first: bool) -> Launch {
    match (headless, reopen, first) {
        (true, _, _) => Launch::Headless,
        (false, false, true) => Launch::First,
        (false, false, false) => Launch::Handoff,
        (false, true, true) => Launch::ReopenNoInstance,
        (false, true, false) => Launch::Handoff,
    }
}

/// Whether this launch asked to start in the tray (`--hidden`, or its alias
/// `--start-minimized`). The XDG autostart entry passes `--hidden`; a person
/// may type either. Rune ignores arguments it does not own, so the flag needs
/// no registration there. The start itself is guarded by the tray policy
/// ([`booplet_rune::app::AppState::start_hidden`]): a login without a tray host
/// starts visible (booplet-dj1).
fn start_hidden_requested(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter()
        .any(|arg| arg == "--hidden" || arg == "--start-minimized")
}

fn main() {
    // Headless tooling is built around mock scenes; a live build must never run
    // one, because it would open the real session instead. Refuse before the
    // window (and the backend) exists.
    #[cfg(feature = "live")]
    if booplet_rune::settings::tooling_run() {
        eprintln!(
            "booplet-rune: headless tooling runs need a non-live build (build without \
             --features live)"
        );
        std::process::exit(2);
    }
    // A real window — not `--snap`/`--strip`/`--trace`/`--script`/`--scene`
    // and not a usage request — adopts the pre-rename data dirs and session
    // secret before any UI state, settings or backend is read. Tooling must
    // stay pure, so it never gets here. This is the explicit call site;
    // `Config::from_env` itself is pure.
    let usage_request = std::env::args()
        .skip(1)
        .any(|arg| arg == "-h" || arg == "--help");
    let reopen_request = std::env::args().skip(1).any(|arg| arg == "--reopen");
    // A login (the XDG autostart entry) asks for the tray instead of a window.
    // Only a real launch reads it: a tooling run must stay offscreen.
    let start_hidden = start_hidden_requested(std::env::args().skip(1));

    // One process per app, before anything opens the store or a session: a
    // second launch hands its arguments to the running instance, which shows
    // its window (Rune's reopen path) and exits 0 from this process. That is
    // what makes close-to-tray safe — the launcher's live lock is held by the
    // running app, so the second launch must never treat it as fatal before
    // the handoff.
    let headless = usage_request || booplet_rune::settings::tooling_run();
    let first = !headless && rune::single_instance(INSTANCE_ID);
    match launch_decision(headless, reopen_request, first) {
        Launch::Headless | Launch::First => {}
        Launch::Handoff => {
            // The running instance got the launch and re-showed its window.
            std::process::exit(0);
        }
        Launch::ReopenNoInstance => {
            // No instance answered: the lock is held by something else (a QA
            // live run, another build) and there is no window to raise.
            eprintln!(
                "booplet-rune: another process holds the store, but no running \
                 Booplet instance answered a reopen"
            );
            std::process::exit(1);
        }
    }

    if !headless && let Ok(config) = booplet_core::config::Config::from_env() {
        booplet_core::migrate::run_blocking(&config);
    }
    // Wayland `app_id` / X11 `WM_CLASS`: matches `booplet.desktop`, so the
    // compositor attaches the launcher's icon and window rules.
    rune::set_app_id("booplet");
    // The frame the window last closed at (booplet-4da). Read *before* Rune
    // builds the window, because the spec's size is fixed at construction;
    // headless tooling never reads the developer's store.
    let frame = if headless {
        None
    } else {
        booplet_core::config::Config::from_env()
            .ok()
            .map(|config| booplet_rune::settings::Settings::launch_frame(&config))
    };
    let size = frame.map_or((1340.0, 900.0), |frame| (frame.width, frame.height));
    booplet_rune::mac::run(
        AppSpec::<AppState> {
            scenes: scene_table(),
            on_key: Some(on_key),
            poll: Some(poll),
            // P8: the window's wake handle goes to the live backend (event-driven
            // sync instead of a 500 ms poll) and to Rune's image decoder (a decoded
            // media blob paints without a further request).
            setup: Some(|s: &mut AppState, waker: rune::Waker| s.attach_waker(waker)),
            min_size: Some(booplet_rune::settings::MIN_WINDOW),
            ..AppSpec::new("Booplet · Rune", size, AppState::app, view::view)
        },
        frame,
        // `headless` never reaches `run` with a window, but keep the flag honest:
        // a tooling run is not a login.
        start_hidden && !headless,
    );
}

#[cfg(test)]
mod tests {
    use super::{Launch, launch_decision, start_hidden_requested};

    #[test]
    fn a_headless_run_never_claims_the_instance() {
        // `--snap` while the app is open must not hand off; it renders its own
        // frame and exits. The `first` argument is irrelevant there.
        assert_eq!(launch_decision(true, false, true), Launch::Headless);
        assert_eq!(launch_decision(true, true, false), Launch::Headless);
    }

    #[test]
    fn a_hidden_launch_is_recognised_by_either_spelling() {
        assert!(start_hidden_requested(["--hidden".to_string()]));
        assert!(start_hidden_requested([
            "--reopen".to_string(),
            "--start-minimized".to_string()
        ]));
        assert!(!start_hidden_requested(["--reopen".to_string()]));
        assert!(!start_hidden_requested(Vec::new()));
        // A value that merely starts with the flag is not the flag.
        assert!(!start_hidden_requested(["--hiddenx".to_string()]));
    }

    #[test]
    fn the_first_launch_runs_and_a_later_one_hands_off() {
        assert_eq!(launch_decision(false, false, true), Launch::First);
        assert_eq!(launch_decision(false, false, false), Launch::Handoff);
    }

    #[test]
    fn a_reopen_hands_off_or_reports_no_running_instance() {
        // The running app takes it (the normal close-to-tray second launch).
        assert_eq!(launch_decision(false, true, false), Launch::Handoff);
        // The lock is held by a QA run: no instance, so the launcher fails.
        assert_eq!(launch_decision(false, true, true), Launch::ReopenNoInstance);
    }
}
