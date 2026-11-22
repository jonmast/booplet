//! The composer's outgoing path on a live account (P12), gated twice.
//!
//! The account is read-only by policy. A live send needs **both** halves of the
//! gate: `AppState::can_compose` only answers true when the (off by default)
//! `live-write` cargo feature is compiled in *and* the backend reports an
//! outgoing path, and this module is the single call site that reaches the
//! backend. Without the feature the functions below compile to `false` and the
//! Matrix send code is not part of the build at all.
//!
//! The typed surface is text, an optional reply, one staged attachment with its
//! caption, and the user's own reaction toggle — nothing else. There is no
//! function here for an edit, a raw redaction, a receipt, a typing notification
//! or account data, and `scripts/check-readonly.sh` fails the build if a
//! forbidden API appears anywhere else. The upload path itself is
//! `ui-model::live_write`'s typed `send_attachment`, and the reaction path is
//! that module's `react`; this file only hands them plain data and the gate.
//!
//! On a live-write build the local echo is matrix-sdk-ui's, not ours: the SDK
//! appends the pending bubble and moves it `Sending → Sent → Failed`, and the
//! live adapter already streams those rows to the UI. `AppState` therefore does
//! not create a second copy; it only updates the inbox preview and lets the
//! timeline row carry the state.

use booplet_ui_model::backend::Backend;

use crate::compose_mode::Staged;

/// The `live-write` feature is compiled in. False by default.
pub const ENABLED: bool = cfg!(feature = "live-write");

/// Whether an outgoing message's local echo comes from the backend's own
/// timeline (a live-write Matrix timeline) rather than from this app.
pub fn echo_from_timeline(backend: &dyn Backend) -> bool {
    ENABLED && backend.echoes_via_timeline()
}

/// Hand a typed body (optionally as a reply to `reply_to`) to the backend.
///
/// Returns false when there is no outgoing path: a default build, or a
/// live-write build with no timeline open for that room. The caller keeps the
/// draft and says so, rather than pretending the message went out.
pub fn submit(backend: &dyn Backend, chat_id: &str, body: &str, reply_to: Option<&str>) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.send_with_reply(chat_id, body, reply_to)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, body, reply_to);
        false
    }
}

/// Retry the failed local echo `txn_id` in place (same transaction id).
/// `body`/`reply_to` are the row's content, for the fallback that re-queues
/// when the SDK cannot unwedge the parked event.
pub fn retry(
    backend: &dyn Backend,
    chat_id: &str,
    txn_id: &str,
    body: &str,
    reply_to: Option<&str>,
) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.retry_send(chat_id, txn_id, body, reply_to)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, txn_id, body, reply_to);
        false
    }
}

/// Hand one staged attachment (plus the composer's caption) to the backend.
///
/// The UI never reads the file here: a live backend reads it on its own task and
/// checks the server's `m.upload.size` there, before any upload request. A
/// default build compiles the whole hand-off out and answers `false`, so the
/// staged row survives and the read-only toast is the only outcome.
pub fn submit_attachment(
    backend: &dyn Backend,
    chat_id: &str,
    staged: &Staged,
    caption: Option<&str>,
    reply_to: Option<&str>,
    txn: &str,
) -> bool {
    #[cfg(feature = "live-write")]
    {
        let request = booplet_ui_model::backend::AttachmentRequest {
            chat_id: chat_id.to_owned(),
            name: staged.name.clone(),
            mime: staged.mime().to_owned(),
            path: staged.path.clone(),
            bytes: staged.bytes.clone(),
            caption: caption.map(str::to_owned),
            reply_to: reply_to.map(str::to_owned),
            txn: txn.to_owned(),
        };
        backend.send_attachment(request)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, staged, caption, reply_to, txn);
        false
    }
}

/// Retry a failed upload in place. The queue holds the bytes and caption, so
/// this names the echo's transaction id and nothing else.
pub fn retry_attachment(backend: &dyn Backend, chat_id: &str, txn_id: &str) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.retry_attachment(chat_id, txn_id)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, txn_id);
        false
    }
}

/// Toggle the account's own reaction `emoji` on `msg_id` on a live-write build.
///
/// The backend does the lookup and the write inside `ui-model::live_write`: an
/// `m.reaction` annotation when the account has not reacted, or a redaction of
/// exactly its own reaction event. A default build compiles this hand-off out,
/// so a live account stays reaction-read-only there; the mock applies its
/// reaction locally in `AppState` and never reaches this function.
pub fn submit_reaction(backend: &dyn Backend, chat_id: &str, msg_id: &str, emoji: &str) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.react(chat_id, msg_id, emoji)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, msg_id, emoji);
        false
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    use booplet_ui_model::backend::{AttachmentRequest, Backend, BackendEvent};
    use booplet_ui_model::model::{Chat, Msg, Network};
    use rune::Tx;

    use super::{ENABLED, echo_from_timeline, retry, submit};
    use crate::app::{AppMsg, AppState};

    /// A backend that *would* send, so the test proves the feature gate rather
    /// than a backend's own refusal. It records what the UI handed it.
    #[derive(Default)]
    struct GateBackend {
        sent: Arc<Mutex<Vec<(String, String, Option<String>)>>>,
        retried: Arc<Mutex<Vec<(String, String)>>>,
        attachments: Arc<Mutex<Vec<AttachmentRequest>>>,
        retried_attachments: Arc<Mutex<Vec<(String, String)>>>,
        reactions: Arc<Mutex<Vec<(String, String, String)>>>,
    }

    impl Backend for GateBackend {
        fn label(&self) -> &str {
            "gate"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn can_send(&self) -> bool {
            true
        }
        fn echoes_via_timeline(&self) -> bool {
            true
        }
        fn chats(&self) -> Vec<Chat> {
            vec![Chat::empty("room-a", "Room A", Network::Other)]
        }
        fn open_chat(&self, _: &str) -> Vec<Msg> {
            Vec::new()
        }
        fn send_with_reply(&self, chat_id: &str, body: &str, reply_to: Option<&str>) -> bool {
            if let Ok(mut sent) = self.sent.lock() {
                sent.push((chat_id.into(), body.into(), reply_to.map(str::to_owned)));
            }
            true
        }
        fn retry_send(
            &self,
            chat_id: &str,
            txn_id: &str,
            _body: &str,
            _reply_to: Option<&str>,
        ) -> bool {
            if let Ok(mut retried) = self.retried.lock() {
                retried.push((chat_id.into(), txn_id.into()));
            }
            true
        }

        fn send_attachment(&self, request: AttachmentRequest) -> bool {
            if let Ok(mut attachments) = self.attachments.lock() {
                attachments.push(request);
            }
            true
        }

        fn retry_attachment(&self, chat_id: &str, txn_id: &str) -> bool {
            if let Ok(mut retried) = self.retried_attachments.lock() {
                retried.push((chat_id.into(), txn_id.into()));
            }
            true
        }

        fn react(&self, chat_id: &str, msg_id: &str, emoji: &str) -> bool {
            if let Ok(mut reactions) = self.reactions.lock() {
                reactions.push((chat_id.into(), msg_id.into(), emoji.into()));
            }
            true
        }
    }

    fn state_over(
        backend: GateBackend,
    ) -> (AppState, Arc<Mutex<Vec<(String, String, Option<String>)>>>) {
        let sent = backend.sent.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        state.composer.focused = true;
        state.composer.replace_text("hello live");
        (state, sent)
    }

    #[test]
    fn the_feature_gate_is_off_unless_live_write_is_compiled() {
        assert_eq!(ENABLED, cfg!(feature = "live-write"));
        let backend = GateBackend::default();
        if !ENABLED {
            assert!(!submit(&backend, "room-a", "hello", None));
            assert!(!retry(&backend, "room-a", "txn-1", "hello", None));
            assert!(!echo_from_timeline(&backend));
        } else {
            assert!(submit(&backend, "room-a", "hello", None));
            assert!(retry(&backend, "room-a", "txn-1", "hello", None));
            assert!(echo_from_timeline(&backend));
        }
    }

    /// The second gate: a live backend that *says* it can send still cannot,
    /// because `can_compose` also checks the cargo feature.
    #[test]
    fn a_live_backend_cannot_compose_without_the_feature() {
        let (mut state, sent) = state_over(GateBackend::default());
        assert_eq!(state.can_compose(), ENABLED);
        let mut tx = Tx::default();
        let before = state.timeline.len();
        state.update(AppMsg::Send, &mut tx);
        assert_eq!(
            state.timeline.len(),
            before,
            "no local echo on a live backend"
        );
        assert_eq!(
            state.composer.text.is_empty(),
            ENABLED,
            "the draft is kept only on refusal"
        );
        let sent = sent.lock().map(|s| s.clone()).unwrap_or_default();
        assert_eq!(
            sent.len(),
            usize::from(ENABLED),
            "the live send call site is compiled out by default"
        );
        if ENABLED {
            assert_eq!(sent.first().map(|s| s.1.as_str()), Some("hello live"));
            assert_eq!(sent.first().and_then(|s| s.2.as_deref()), None);
        } else {
            assert!(
                state.toasts.iter().any(|t| t.text.contains("cannot send")),
                "a refused send says so"
            );
        }
    }

    /// Reactions are the same gate as text: a live account reacts only when the
    /// `live-write` feature compiled an outgoing path.
    #[test]
    fn a_reaction_toggle_takes_the_same_gate_as_text() {
        use booplet_ui_model::model::Reaction;

        let backend = GateBackend::default();
        let reactions = backend.reactions.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        assert_eq!(state.can_react(), ENABLED);
        let mut msg = Msg::new("$r1", "Maya", "hello", false, 0);
        msg.reactions = vec![Reaction::new("👍", 1, false)];
        state.timeline = vec![msg];
        let chat_id = state.selected.clone();

        state.update(
            AppMsg::React {
                chat_id,
                msg_id: "$r1".into(),
                emoji: "👍".into(),
            },
            &mut Tx::default(),
        );

        let seen = reactions.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(
            seen.len(),
            usize::from(ENABLED),
            "a reaction hand-off exists only on a live-write build"
        );
        if ENABLED {
            assert_eq!(
                seen.first(),
                Some(&("room-a".to_string(), "$r1".to_string(), "👍".to_string()))
            );
            assert!(
                state.timeline[0].reactions[0].mine,
                "the pill is optimistic: the toggle shows before the server"
            );
        } else {
            assert!(
                !state.timeline[0].reactions[0].mine,
                "a live build without live-write leaves the reaction alone"
            );
            assert!(
                state
                    .toasts
                    .iter()
                    .any(|t| t.text.contains("reactions are disabled")),
                "the refused toggle says the account is read-only"
            );
        }
    }

    /// A refused live reaction must not leave the optimistic pill on screen.
    #[cfg(feature = "live-write")]
    #[test]
    fn a_failed_reaction_rolls_back_and_explains_itself() {
        use booplet_ui_model::model::Reaction;

        let (mut state, _sent) = state_over(GateBackend::default());
        let chat_id = state.selected.clone();
        let mut other = Msg::new("$r1", "Maya", "hello", false, 0);
        other.reactions = vec![Reaction::new("👍", 1, false)];
        // An own reaction on a second row, for the remove direction.
        let mut own = Msg::new("$r2", "Maya", "hello again", false, 0);
        let mut mine = Reaction::new("❤️", 2, true);
        mine.senders = vec!["You".into(), "Maya".into()];
        own.reactions = vec![mine];
        state.timeline = vec![other, own];

        let mut tx = Tx::default();
        state.update(
            AppMsg::React {
                chat_id: chat_id.clone(),
                msg_id: "$r1".into(),
                emoji: "👍".into(),
            },
            &mut tx,
        );
        assert!(state.timeline[0].reactions[0].mine, "optimistic add");
        state.update(
            AppMsg::Backend(BackendEvent::ReactionRejected {
                chat_id: chat_id.clone(),
                msg_id: "$r1".into(),
                emoji: "👍".into(),
            }),
            &mut tx,
        );
        assert_eq!(
            state.timeline[0].reactions[0].count, 1,
            "a refused add is rolled back"
        );
        assert!(
            state.timeline[0].reactions[0]
                .senders
                .iter()
                .all(|n| n != "You")
        );
        assert!(
            state
                .toasts
                .iter()
                .any(|t| t.text.contains("Could not add your reaction")),
            "the failure is explained: {:?}",
            state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );

        state.update(
            AppMsg::React {
                chat_id: chat_id.clone(),
                msg_id: "$r2".into(),
                emoji: "❤️".into(),
            },
            &mut tx,
        );
        assert!(!state.timeline[1].reactions[0].mine, "optimistic remove");
        state.update(
            AppMsg::Backend(BackendEvent::ReactionRejected {
                chat_id,
                msg_id: "$r2".into(),
                emoji: "❤️".into(),
            }),
            &mut tx,
        );
        assert_eq!(
            state.timeline[1].reactions[0].count, 2,
            "a refused remove restores the own reaction"
        );
        assert!(state.timeline[1].reactions[0].mine);
        assert!(
            state
                .toasts
                .iter()
                .any(|t| t.text.contains("Could not remove your reaction")),
            "the remove failure is explained"
        );
    }

    #[cfg(feature = "live-write")]
    #[test]
    fn a_reply_hands_its_target_to_the_backend_and_a_plain_send_does_not() {
        let (mut state, sent) = state_over(GateBackend::default());
        state.update(
            AppMsg::ReplyTo {
                sender: "Maya".into(),
                excerpt: "the original".into(),
                msg_id: Some("$original".into()),
            },
            &mut Tx::default(),
        );
        state.composer.replace_text("hi there");
        // Reply mode is the composer's Enter (`Submit`), which carries the quote;
        // `Send` is the plain-message hook the scripts use.
        state.update(AppMsg::Submit, &mut Tx::default());
        let sent = sent.lock().map(|s| s.clone()).unwrap_or_default();
        assert_eq!(sent.first().map(|s| s.1.as_str()), Some("hi there"));
        assert_eq!(
            sent.first().and_then(|s| s.2.as_deref()),
            Some("$original"),
            "the composer's reply mode becomes the Matrix reply relation"
        );
        assert!(
            state.timeline.is_empty(),
            "a live-write build waits for the SDK's own echo"
        );
    }

    /// booplet-5gs on the live path: the SDK owns the echo, but the UI's draft
    /// map still has to be told the text left the composer.
    #[cfg(feature = "live-write")]
    #[test]
    fn a_sent_live_message_does_not_reappear_as_a_draft() {
        let (mut state, _sent) = state_over(GateBackend::default());
        let chat_id = state.selected.clone();
        let mut tx = Tx::default();
        state.update(AppMsg::DraftChanged, &mut tx);
        assert_eq!(state.draft_text(&chat_id).as_deref(), Some("hello live"));

        state.update(AppMsg::Send, &mut tx);
        assert!(state.composer.text.is_empty(), "send clears the composer");
        assert_eq!(
            state.draft_text(&chat_id),
            None,
            "the live send also clears the stored draft"
        );

        // Leave and come back: `select` reads the draft map, which must be empty.
        state
            .chats
            .push(Chat::empty("room-b", "Room B", Network::Other));
        state.update(AppMsg::Select("room-b".into()), &mut tx);
        state.update(AppMsg::Select(chat_id.clone()), &mut tx);
        assert!(
            state.composer.text.is_empty(),
            "re-entering the chat must not restore the sent text"
        );
        assert_eq!(state.draft_text(&chat_id), None);
    }

    #[test]
    fn a_refused_live_write_puts_the_draft_back() {
        let (mut state, _sent) = state_over(GateBackend::default());
        let chat_id = state.selected.clone();
        state.composer.replace_text("");
        state.update(
            AppMsg::Backend(BackendEvent::SendRejected {
                chat_id,
                body: "hello live".into(),
            }),
            &mut Tx::default(),
        );
        assert_eq!(
            state.composer.text, "hello live",
            "a send refused before its echo must not eat the text"
        );
        assert!(
            state
                .toasts
                .iter()
                .any(|t| t.text.contains("back in the composer")),
            "the refusal is explained"
        );
    }

    #[test]
    fn a_failed_live_echo_retries_through_the_gated_call_site() {
        let (mut state, _sent) = state_over(GateBackend::default());
        let mut tx = Tx::default();
        let mut failed = Msg::new("txn-1", "You", "nope", true, 0);
        failed.tick = booplet_ui_model::model::Tick::Failed;
        state.timeline = vec![failed];
        state.update(AppMsg::Retry("txn-1".into()), &mut tx);
        let tick = state.timeline.first().map(|m| m.tick);
        if ENABLED {
            assert_eq!(tick, Some(booplet_ui_model::model::Tick::Sending));
        } else {
            assert_eq!(
                tick,
                Some(booplet_ui_model::model::Tick::Failed),
                "a default build cannot retry a live send"
            );
        }
    }

    #[test]
    fn an_attachment_hand_off_is_gated_and_carries_its_caption_and_txn() {
        use std::path::PathBuf;

        use crate::compose_mode::{AttachKind, Staged};

        let backend = GateBackend::default();
        let attachments = backend.attachments.clone();
        let retried_attachments = backend.retried_attachments.clone();
        let state = AppState::with_backend_for_test(Rc::new(backend), None);
        let staged = Staged {
            kind: AttachKind::File,
            name: "notes.txt".into(),
            size: 5,
            path: Some(PathBuf::from("/tmp/notes.txt")),
            bytes: None,
            photo: None,
            preview: None,
        };
        let accepted = super::submit_attachment(
            &*state.backend,
            "room-a",
            &staged,
            Some("a caption"),
            Some("$original"),
            "txn-1",
        );
        assert_eq!(
            accepted, ENABLED,
            "a default build compiles the upload hand-off out"
        );
        let requests = attachments.lock().map(|v| v.clone()).unwrap_or_default();
        if ENABLED {
            let request = requests.first().expect("the live build handed it over");
            assert_eq!(request.name, "notes.txt");
            assert_eq!(request.mime, "text/plain");
            assert_eq!(request.caption.as_deref(), Some("a caption"));
            assert_eq!(request.reply_to.as_deref(), Some("$original"));
            assert_eq!(request.txn, "txn-1");
            assert_eq!(
                request.path.as_deref(),
                Some(PathBuf::from("/tmp/notes.txt").as_path())
            );
        } else {
            assert!(requests.is_empty(), "no upload request on a default build");
        }
        let retried = super::retry_attachment(&*state.backend, "room-a", "txn-1");
        assert_eq!(retried, ENABLED);
        let retried = retried_attachments
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        assert_eq!(retried.len(), usize::from(ENABLED));
    }
}
