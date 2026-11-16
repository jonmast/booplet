//! The composer's outgoing path on a live account (P12), gated twice.
//!
//! The account is read-only by policy. A live send needs **both** halves of the
//! gate: `AppState::can_compose` only answers true when the (off by default)
//! `live-send` cargo feature is compiled in *and* the backend reports an
//! outgoing path, and this module is the single call site that reaches the
//! backend. Without the feature the functions below compile to `false` and the
//! Matrix send code is not part of the build at all.
//!
//! The typed surface is text plus an optional reply — nothing else. There is no
//! function here for an edit, a redaction, a reaction, a receipt, a typing
//! notification or account data, and `scripts/check-readonly.sh` fails the
//! build if one appears anywhere outside `ui-model`'s `live_send` module.
//!
//! On a live-send build the local echo is matrix-sdk-ui's, not ours: the SDK
//! appends the pending bubble and moves it `Sending → Sent → Failed`, and the
//! live adapter already streams those rows to the UI. `AppState` therefore does
//! not create a second copy; it only updates the inbox preview and lets the
//! timeline row carry the state.

use beeper_lite_ui_model::backend::Backend;

/// The `live-send` feature is compiled in. False by default.
pub const ENABLED: bool = cfg!(feature = "live-send");

/// Whether an outgoing message's local echo comes from the backend's own
/// timeline (a live-send Matrix timeline) rather than from this app.
pub fn echo_from_timeline(backend: &dyn Backend) -> bool {
    ENABLED && backend.echoes_via_timeline()
}

/// Hand a typed body (optionally as a reply to `reply_to`) to the backend.
///
/// Returns false when there is no outgoing path: a default build, or a
/// live-send build with no timeline open for that room. The caller keeps the
/// draft and says so, rather than pretending the message went out.
pub fn submit(backend: &dyn Backend, chat_id: &str, body: &str, reply_to: Option<&str>) -> bool {
    #[cfg(feature = "live-send")]
    {
        backend.send_with_reply(chat_id, body, reply_to)
    }
    #[cfg(not(feature = "live-send"))]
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
    #[cfg(feature = "live-send")]
    {
        backend.retry_send(chat_id, txn_id, body, reply_to)
    }
    #[cfg(not(feature = "live-send"))]
    {
        let _ = (backend, chat_id, txn_id, body, reply_to);
        false
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    use beeper_lite_ui_model::backend::{Backend, BackendEvent};
    use beeper_lite_ui_model::model::{Chat, Msg, Network};
    use rune::Tx;

    use super::{ENABLED, echo_from_timeline, retry, submit};
    use crate::app::{AppMsg, AppState};

    /// A backend that *would* send, so the test proves the feature gate rather
    /// than a backend's own refusal. It records what the UI handed it.
    #[derive(Default)]
    struct GateBackend {
        sent: Arc<Mutex<Vec<(String, String, Option<String>)>>>,
        retried: Arc<Mutex<Vec<(String, String)>>>,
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
    }

    fn state_over(backend: GateBackend) -> (AppState, Arc<Mutex<Vec<(String, String, Option<String>)>>>) {
        let sent = backend.sent.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        state.composer.focused = true;
        state.composer.replace_text("hello live");
        (state, sent)
    }

    #[test]
    fn the_feature_gate_is_off_unless_live_send_is_compiled() {
        assert_eq!(ENABLED, cfg!(feature = "live-send"));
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
        assert_eq!(state.timeline.len(), before, "no local echo on a live backend");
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

    #[cfg(feature = "live-send")]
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
        state.update(AppMsg::Send, &mut Tx::default());
        let sent = sent.lock().map(|s| s.clone()).unwrap_or_default();
        assert_eq!(sent.first().map(|s| s.1.as_str()), Some("hi there"));
        assert_eq!(
            sent.first().and_then(|s| s.2.as_deref()),
            Some("$original"),
            "the composer's reply mode becomes the Matrix reply relation"
        );
        assert!(
            state.timeline.is_empty(),
            "a live-send build waits for the SDK's own echo"
        );
    }

    #[test]
    fn a_refused_live_send_puts_the_draft_back() {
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
            state.toasts.iter().any(|t| t.text.contains("back in the composer")),
            "the refusal is explained"
        );
    }

    #[test]
    fn a_failed_live_echo_retries_through_the_gated_call_site() {
        let (mut state, _sent) = state_over(GateBackend::default());
        let mut tx = Tx::default();
        let mut failed = Msg::new("txn-1", "You", "nope", true, 0);
        failed.tick = beeper_lite_ui_model::model::Tick::Failed;
        state.timeline = vec![failed];
        state.update(AppMsg::Retry("txn-1".into()), &mut tx);
        let tick = state.timeline.first().map(|m| m.tick);
        if ENABLED {
            assert_eq!(tick, Some(beeper_lite_ui_model::model::Tick::Sending));
        } else {
            assert_eq!(
                tick,
                Some(beeper_lite_ui_model::model::Tick::Failed),
                "a default build cannot retry a live send"
            );
        }
    }
}
