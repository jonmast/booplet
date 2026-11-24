//! The UI's one call site for every live account write, gated twice.
//!
//! A live write needs **both** halves of the gate: `AppState::can_write` only
//! answers true when the (off by default) `live-write` cargo feature is
//! compiled in *and* the backend reports a write path, and this module is the
//! single call site that reaches the backend. Without the feature the functions
//! below compile to `false` and the Matrix write code is not part of the build
//! at all.
//!
//! The typed surface covers everything the UI offers: text and replies, one
//! attachment with its caption, a forwarded copy (same media blob, no upload),
//! the user's own reaction toggle, edits and
//! redactions of your own messages, read receipts/markers, typing notices, the
//! Beeper inbox writes (archive, pin, low priority, mute, mark unread) and
//! leaving a room. Nothing here names a Matrix API: the live-write transport is
//! `ui-model::live_write`, and `scripts/check-readonly.sh` fails the build if a
//! mutating SDK call appears outside that module.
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

/// Hand a composed message (with any `@` mention pills) to the backend.
///
/// The pills travel as byte ranges on the body, so the live transport can build
/// the same `formatted_body`/`m.mentions` pair every bridge expects, and the
/// mock, a read-only build or a backend without a rich path still receives the
/// plain body with the display names. Returns false when there is no outgoing
/// path, and the caller keeps the draft.
pub fn submit_outgoing(
    backend: &dyn Backend,
    chat_id: &str,
    outgoing: &booplet_ui_model::Outgoing,
) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.send_outgoing(chat_id, outgoing)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, outgoing);
        false
    }
}

/// Forward a message's sanitized content into another chat.
///
/// The content is the source event's own media blob and body (see
/// `booplet_ui_model::forward`), so a live forward makes one `send` request and
/// no upload. The picker has already checked the target's capabilities and this
/// build's write gate; the transport re-reads the room's event before sending.
pub fn submit_forward(
    backend: &dyn Backend,
    chat_id: &str,
    content: &booplet_ui_model::forward::ForwardContent,
) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.forward(chat_id, content)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, content);
        false
    }
}

/// Retry the failed local echo `txn_id` in place (same transaction id).
/// `outgoing` is the row's own content (body, mention pills and reply target),
/// for the fallback that re-queues when the SDK cannot unwedge the parked event;
/// the fallback carries the pills, so a mention is not silently downgraded.
pub fn retry(
    backend: &dyn Backend,
    chat_id: &str,
    txn_id: &str,
    outgoing: &booplet_ui_model::Outgoing,
) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.retry_send(chat_id, txn_id, outgoing)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, txn_id, outgoing);
        false
    }
}

/// Hand one staged attachment (plus the composer's caption) to the backend.
///
/// The UI never reads the file here: a live backend reads it on its own task and
/// checks the server's `m.upload.size` there, before any upload request. The
/// caption is an [`Outgoing`](booplet_ui_model::Outgoing), so an `@` mention in
/// it travels as pill ranges and reaches the transport's rich shape. A default
/// build compiles the whole hand-off out and answers `false`, so the staged row
/// survives and the read-only toast is the only outcome.
pub fn submit_attachment(
    backend: &dyn Backend,
    chat_id: &str,
    staged: &Staged,
    caption: Option<&booplet_ui_model::Outgoing>,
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
            caption: caption.cloned(),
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

/// Mark a chat read through `event_id` (receipt, read marker and clearing
/// `m.marked_unread`). `private` sends `m.read.private`, the receipt that only
/// this account's own devices see. Only a live-write build has this hand-off.
pub fn mark_read(backend: &dyn Backend, chat_id: &str, event_id: &str, private: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.mark_read(chat_id, event_id, private)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, event_id, private);
        false
    }
}

/// Send or stop a typing notice. Best effort: a default build has no hand-off
/// and the UI stays receive-only.
pub fn set_typing(backend: &dyn Backend, chat_id: &str, typing: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_typing(chat_id, typing)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, typing);
        false
    }
}

/// Save an edit of this account's own message `msg_id`.
///
/// `outgoing` is the edited draft (body plus mention pill ranges), so a mention
/// typed or kept in the edit keeps its rich `formatted_body`/`m.mentions` pair
/// inside `m.new_content`.
pub fn submit_edit(
    backend: &dyn Backend,
    chat_id: &str,
    msg_id: &str,
    outgoing: &booplet_ui_model::Outgoing,
) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.edit(chat_id, msg_id, outgoing)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, msg_id, outgoing);
        false
    }
}

/// Redact this account's own message `msg_id`.
pub fn submit_delete(backend: &dyn Backend, chat_id: &str, msg_id: &str) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.redact(chat_id, msg_id)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, msg_id);
        false
    }
}

/// Archive (`archived = true`) or move back to the Inbox.
pub fn submit_archive(backend: &dyn Backend, chat_id: &str, archived: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_archived(chat_id, archived)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, archived);
        false
    }
}

/// Pin or unpin a chat.
pub fn submit_pin(backend: &dyn Backend, chat_id: &str, pinned: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_pinned(chat_id, pinned)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, pinned);
        false
    }
}

/// Set one favourite's `m.favourite` tag order (booplet-8af).
pub fn submit_favourite_order(backend: &dyn Backend, chat_id: &str, order: f64) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_favourite_order(chat_id, order)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, order);
        false
    }
}

/// Move a chat into or out of low priority.
pub fn submit_low_priority(backend: &dyn Backend, chat_id: &str, low_priority: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_low_priority(chat_id, low_priority)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, low_priority);
        false
    }
}

/// Mute or unmute a chat.
pub fn submit_mute(backend: &dyn Backend, chat_id: &str, muted: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_muted(chat_id, muted)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, muted);
        false
    }
}

/// Mark a chat unread (`m.marked_unread`).
pub fn submit_mark_unread(backend: &dyn Backend, chat_id: &str, unread: bool) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.set_marked_unread(chat_id, unread)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id, unread);
        false
    }
}

/// Leave a room.
pub fn submit_leave(backend: &dyn Backend, chat_id: &str) -> bool {
    #[cfg(feature = "live-write")]
    {
        backend.leave_room(chat_id)
    }
    #[cfg(not(feature = "live-write"))]
    {
        let _ = (backend, chat_id);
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

    /// The retried sends the fake backend was handed: `(chat, txn, content)`.
    type Retried = Arc<Mutex<Vec<(String, String, booplet_ui_model::Outgoing)>>>;
    /// The edits the fake backend was handed: `(chat, message id, content)`.
    type Edits = Arc<Mutex<Vec<(String, String, booplet_ui_model::Outgoing)>>>;
    /// One text send the fake backend was handed: `(chat, body, pills, reply_to)`.
    /// Both outgoing methods record here, so a test asserts on the shape the
    /// composer's real send path produces (`send_outgoing`), not only on the
    /// reply helper's. Pills are byte ranges on the body.
    type Sent = (
        String,
        String,
        Vec<booplet_core::mentions::PillRange>,
        Option<String>,
    );

    /// A backend that *would* send, so the test proves the feature gate rather
    /// than a backend's own refusal. It records what the UI handed it.
    #[derive(Default)]
    struct GateBackend {
        sent: Arc<Mutex<Vec<Sent>>>,
        retried: Retried,
        attachments: Arc<Mutex<Vec<AttachmentRequest>>>,
        retried_attachments: Arc<Mutex<Vec<(String, String)>>>,
        reactions: Arc<Mutex<Vec<(String, String, String)>>>,
        archived: Arc<Mutex<Vec<(String, bool)>>>,
        pinned: Arc<Mutex<Vec<(String, bool)>>>,
        muted: Arc<Mutex<Vec<(String, bool)>>>,
        marked_unread: Arc<Mutex<Vec<(String, bool)>>>,
        edits: Edits,
        redactions: Arc<Mutex<Vec<(String, String)>>>,
        reads: Arc<Mutex<Vec<(String, String, bool)>>>,
        typing: Arc<Mutex<Vec<(String, bool)>>>,
        leaves: Arc<Mutex<Vec<String>>>,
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
                sent.push((
                    chat_id.into(),
                    body.into(),
                    Vec::new(),
                    reply_to.map(str::to_owned),
                ));
            }
            true
        }
        fn send_outgoing(&self, chat_id: &str, outgoing: &booplet_ui_model::Outgoing) -> bool {
            if let Ok(mut sent) = self.sent.lock() {
                sent.push((
                    chat_id.into(),
                    outgoing.body.clone(),
                    outgoing.pills.clone(),
                    outgoing.reply_to.clone(),
                ));
            }
            true
        }
        fn retry_send(
            &self,
            chat_id: &str,
            txn_id: &str,
            outgoing: &booplet_ui_model::Outgoing,
        ) -> bool {
            if let Ok(mut retried) = self.retried.lock() {
                retried.push((chat_id.into(), txn_id.into(), outgoing.clone()));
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

        fn set_archived(&self, chat_id: &str, archived: bool) -> bool {
            if let Ok(mut list) = self.archived.lock() {
                list.push((chat_id.into(), archived));
            }
            true
        }

        fn set_pinned(&self, chat_id: &str, pinned: bool) -> bool {
            if let Ok(mut list) = self.pinned.lock() {
                list.push((chat_id.into(), pinned));
            }
            true
        }

        fn set_muted(&self, chat_id: &str, muted: bool) -> bool {
            if let Ok(mut list) = self.muted.lock() {
                list.push((chat_id.into(), muted));
            }
            true
        }

        fn set_marked_unread(&self, chat_id: &str, unread: bool) -> bool {
            if let Ok(mut list) = self.marked_unread.lock() {
                list.push((chat_id.into(), unread));
            }
            true
        }

        fn edit(&self, chat_id: &str, msg_id: &str, outgoing: &booplet_ui_model::Outgoing) -> bool {
            if let Ok(mut list) = self.edits.lock() {
                list.push((chat_id.into(), msg_id.into(), outgoing.clone()));
            }
            true
        }

        fn redact(&self, chat_id: &str, msg_id: &str) -> bool {
            if let Ok(mut list) = self.redactions.lock() {
                list.push((chat_id.into(), msg_id.into()));
            }
            true
        }

        fn mark_read(&self, chat_id: &str, event_id: &str, private: bool) -> bool {
            if let Ok(mut list) = self.reads.lock() {
                list.push((chat_id.into(), event_id.into(), private));
            }
            true
        }

        fn set_typing(&self, chat_id: &str, typing: bool) -> bool {
            if let Ok(mut list) = self.typing.lock() {
                list.push((chat_id.into(), typing));
            }
            true
        }

        fn leave_room(&self, chat_id: &str) -> bool {
            if let Ok(mut list) = self.leaves.lock() {
                list.push(chat_id.into());
            }
            true
        }
    }

    fn state_over(backend: GateBackend) -> (AppState, Arc<Mutex<Vec<Sent>>>) {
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
        let outgoing = booplet_ui_model::Outgoing::plain("hello", None);
        if !ENABLED {
            assert!(!submit(&backend, "room-a", "hello", None));
            assert!(!retry(&backend, "room-a", "txn-1", &outgoing));
            assert!(!echo_from_timeline(&backend));
        } else {
            assert!(submit(&backend, "room-a", "hello", None));
            assert!(retry(&backend, "room-a", "txn-1", &outgoing));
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
            assert_eq!(sent.first().and_then(|s| s.3.as_deref()), None);
            assert!(
                sent.first().is_some_and(|s| s.2.is_empty()),
                "a plain send carries no mention pills"
            );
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
            sent.first().and_then(|s| s.3.as_deref()),
            Some("$original"),
            "the composer's reply mode becomes the Matrix reply relation"
        );
        assert!(
            state.timeline.is_empty(),
            "a live-write build waits for the SDK's own echo"
        );
    }

    /// The composer's real send path (`send_outgoing`) carries mention pills
    /// through the gate. The fake records them, so a future change to the
    /// composer cannot silently drop an `@` mention while the reply tests stay
    /// green.
    #[test]
    fn a_mention_send_carries_its_pills_through_the_gate() {
        let backend = GateBackend::default();
        let sent = backend.sent.clone();
        let outgoing = booplet_ui_model::Outgoing::with_mentions(
            "hi @Maya",
            vec![booplet_core::mentions::PillRange {
                start: 3,
                end: 8,
                user_id: "@maya:example.org".into(),
            }],
            None,
        );
        let accepted = super::submit_outgoing(&backend, "room-a", &outgoing);
        assert_eq!(accepted, ENABLED, "the live send path is feature-gated");
        let sent = sent.lock().map(|s| s.clone()).unwrap_or_default();
        assert_eq!(sent.len(), usize::from(ENABLED));
        if ENABLED {
            let row = sent.first().expect("the live build handed it over");
            assert_eq!(row.1, "hi @Maya");
            assert_eq!(row.2, outgoing.pills);
            assert_eq!(row.3, None);
        }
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
            Some(&booplet_ui_model::Outgoing::plain("a caption", None)),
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
            assert_eq!(
                request.caption.as_ref().map(|c| c.body.as_str()),
                Some("a caption")
            );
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

    /// Inbox actions take the same gate as sending: a `live` build without
    /// `live-write` refuses with one toast, the write build hands the change to
    /// the backend and updates the row.
    #[test]
    fn a_live_inbox_action_takes_the_write_gate() {
        let backend = GateBackend::default();
        let archived = backend.archived.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        let id = state.selected.clone();

        state.update(AppMsg::Archive(id), &mut Tx::default());

        let seen = archived.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(seen.len(), usize::from(ENABLED));
        assert_eq!(
            state.chats[0].archived, ENABLED,
            "the row follows the write only when it went out"
        );
        if ENABLED {
            assert_eq!(seen[0], ("room-a".to_string(), true));
        } else {
            assert!(
                state
                    .toasts
                    .iter()
                    .any(|t| t.text.contains("Read-only account")),
                "the refusal explains itself"
            );
        }
    }

    /// Opening a chat marks it read through its newest server event once the
    /// reader has stayed there for the debounce: the receipt hand-off exists only
    /// in the write build, and only while the window is focused and at the end.
    #[test]
    fn opening_a_live_chat_marks_it_read_only_in_the_write_build() {
        let backend = GateBackend::default();
        let reads = backend.reads.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        let id = state.selected.clone();
        state.chats[0].unread = 4;
        state.chats[0].mention = true;

        let mut tx = Tx::default();
        state.update(
            AppMsg::Backend(BackendEvent::TimelineReset {
                chat_id: id,
                rows: vec![
                    Msg::new("$m1", "Maya", "one", false, 1),
                    Msg::new("$m2", "Maya", "two", false, 2),
                ],
            }),
            &mut tx,
        );
        assert!(
            seen_reads(&reads).is_empty(),
            "the debounce holds every receipt"
        );
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        assert!(
            seen_reads(&reads).is_empty(),
            "one frame is not the debounce"
        );
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);

        let seen = seen_reads(&reads);
        assert_eq!(seen.len(), usize::from(ENABLED));
        if ENABLED {
            assert_eq!(seen[0], ("room-a".to_string(), "$m2".to_string(), false));
            assert_eq!(
                state.chats[0].unread, 0,
                "the badge agrees with the receipt"
            );
            assert!(!state.chats[0].mention);
        } else {
            assert_eq!(state.chats[0].unread, 4, "a read-only build sends nothing");
        }
    }

    /// When a receipt settles: past the debounce deadline.
    const READ_AFTER_DEBOUNCE: f64 = 1.0;

    /// The receipts `GateBackend` was handed: `(chat, event, private)`.
    type Reads = Arc<Mutex<Vec<(String, String, bool)>>>;

    fn seen_reads(reads: &Reads) -> Vec<(String, String, bool)> {
        reads.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// A state with one live chat open and its page loaded, focused at the end.
    fn opened(rows: Vec<Msg>) -> (AppState, Reads) {
        let backend = GateBackend::default();
        let reads = backend.reads.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        let id = state.selected.clone();
        state.chats[0].unread = 3;
        state.update(
            AppMsg::Backend(BackendEvent::TimelineReset { chat_id: id, rows }),
            &mut Tx::default(),
        );
        (state, reads)
    }

    fn page() -> Vec<Msg> {
        (1..=6)
            .map(|i| Msg::new(format!("$m{i}"), "Maya", "hello", false, i))
            .collect()
    }

    #[test]
    fn no_receipt_while_the_window_is_unfocused_or_hidden() {
        // The window is unfocused (another application is in front).
        let (mut state, reads) = opened(page());
        let mut tx = Tx::default();
        state.set_window_focused(false, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        assert!(
            seen_reads(&reads).is_empty(),
            "an open chat behind another window has not been read"
        );

        // Focus comes back: now the marker goes out.
        state.set_window_focused(true, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 3.0, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 4.0, &mut tx);
        assert_eq!(seen_reads(&reads).len(), usize::from(ENABLED));

        // Hidden to the tray (the close-to-tray policy) is not read either.
        let (mut state, reads) = opened(page());
        state.set_window_visible(false, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        assert!(
            seen_reads(&reads).is_empty(),
            "a hidden window must not mark chats read"
        );
    }

    #[test]
    fn losing_focus_during_the_debounce_cancels_the_receipt() {
        let (mut state, reads) = opened(page());
        let mut tx = Tx::default();
        // The page arrival scheduled the marker; focus drops before it is due.
        state.set_window_focused(false, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.set_window_focused(true, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 3.0, &mut tx);
        assert_eq!(
            seen_reads(&reads).len(),
            usize::from(ENABLED),
            "exactly the one marker after focus came back"
        );
    }

    #[test]
    fn a_scrolled_up_timeline_is_not_marked_read_until_the_reader_returns() {
        let (mut state, reads) = opened(page());
        // 300 points above the end: the reader is reading history.
        state.scroll_at.set([100.0, 400.0]);
        let mut tx = Tx::default();
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        assert!(
            seen_reads(&reads).is_empty(),
            "the newest message is below the fold"
        );

        // Reaching the bottom (the "Latest" pill, End, or a new message while
        // pinned) starts the debounce again.
        state.scroll_at.set([400.0, 400.0]);
        state.poll(READ_AFTER_DEBOUNCE * 3.0, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 4.0, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 5.0, &mut tx);
        assert_eq!(seen_reads(&reads).len(), usize::from(ENABLED));
    }

    #[test]
    fn a_marker_never_repeats_or_moves_backwards() {
        let (mut state, reads) = opened(page());
        let mut tx = Tx::default();
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        let first = seen_reads(&reads);
        assert_eq!(first.len(), usize::from(ENABLED));

        // A tick-only batch and a cache-repair page name the same newest event.
        state.update(
            AppMsg::Backend(BackendEvent::TimelineChanges {
                chat_id: "room-a".into(),
                changes: vec![booplet_ui_model::live_diff::TimelineChange::Replace(page())],
            }),
            &mut tx,
        );
        state.poll(READ_AFTER_DEBOUNCE * 3.0, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 4.0, &mut tx);
        assert_eq!(
            seen_reads(&reads).len(),
            first.len(),
            "the same newest event is never reported twice"
        );

        // An older page prepended above does not move the marker back.
        state.update(
            AppMsg::Backend(BackendEvent::TimelinePrepend {
                chat_id: "room-a".into(),
                rows: vec![Msg::new("$old", "Maya", "older", false, 0)],
            }),
            &mut tx,
        );
        state.poll(READ_AFTER_DEBOUNCE * 5.0, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 6.0, &mut tx);
        assert_eq!(seen_reads(&reads).len(), first.len());
    }

    /// A chat that is read here no longer needs its desktop note (48e): the
    /// receipt and the withdraw are one act.
    #[test]
    fn marking_a_chat_read_withdraws_its_desktop_note() {
        use crate::notify::SharedRecorder;

        let (mut state, reads) = opened(page());
        let recorder = SharedRecorder::default();
        state.desktop = Box::new(recorder.clone());
        let mut tx = Tx::default();
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        assert_eq!(seen_reads(&reads).len(), usize::from(ENABLED));
        assert_eq!(
            recorder.withdrawn().len(),
            usize::from(ENABLED),
            "a read chat takes its note back; a read-only build has no note of ours"
        );
        if ENABLED {
            assert_eq!(recorder.withdrawn()[0], "room-a");
        }
    }

    #[test]
    fn the_receipts_toggle_sends_a_private_marker() {
        let (mut state, reads) = opened(page());
        state.settings.privacy.read_receipts = false;
        let mut tx = Tx::default();
        state.poll(READ_AFTER_DEBOUNCE, &mut tx);
        state.poll(READ_AFTER_DEBOUNCE * 2.0, &mut tx);
        let seen = seen_reads(&reads);
        assert_eq!(seen.len(), usize::from(ENABLED));
        if ENABLED {
            assert!(
                seen[0].2,
                "receipts off must send m.read.private, not m.read"
            );
        }
    }

    /// Editing your own message is a real write in the write build and a refusal
    /// everywhere else.
    #[test]
    fn a_live_edit_takes_the_write_gate() {
        let backend = GateBackend::default();
        let edits = backend.edits.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        state.timeline = vec![Msg::new("$e1", "You", "frist", true, 0)];

        let mut tx = Tx::default();
        state.update(AppMsg::EditMessage("$e1".into()), &mut tx);
        if !ENABLED {
            assert!(
                state.toasts.iter().any(|t| t.text.contains("cannot edit")),
                "a read-only build refuses before the composer"
            );
            return;
        }
        assert!(state.mode.is_some(), "the composer enters edit mode");
        state.composer.replace_text("fixed");
        state.update(AppMsg::Submit, &mut tx);

        let seen = edits.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "room-a");
        assert_eq!(seen[0].1, "$e1");
        assert_eq!(seen[0].2.body, "fixed");
        assert!(
            seen[0].2.pills.is_empty(),
            "a plain edit carries no mention"
        );
    }

    /// An edit keeps the row's existing mention: entering edit mode re-seeds the
    /// pill, and saving hands the transport the same body plus range, so
    /// `m.new_content` gets the rich shape instead of the bare display name.
    #[test]
    fn an_edit_that_keeps_a_mention_carries_its_pill() {
        use booplet_ui_model::model::Mention;

        let backend = GateBackend::default();
        let edits = backend.edits.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        let mut msg = Msg::new("$e2", "You", "Hi Alice, ping", true, 0);
        msg.mentions = vec![Mention {
            start: 3,
            end: 8,
            user_id: "@alice:example.org".into(),
            mine: false,
        }];
        state.timeline = vec![msg];

        let mut tx = Tx::default();
        state.update(AppMsg::EditMessage("$e2".into()), &mut tx);
        if !ENABLED {
            return;
        }
        assert!(
            state
                .composer
                .pills()
                .any(|(_, id)| id == "@alice:example.org"),
            "the edit composer restores the pill"
        );
        state.update(AppMsg::Submit, &mut tx);

        let seen = edits.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(seen.len(), 1);
        let outgoing = &seen[0].2;
        assert_eq!(outgoing.body, "Hi Alice, ping");
        assert_eq!(outgoing.user_ids(), vec!["@alice:example.org"]);
        assert_eq!(
            outgoing.pills,
            vec![booplet_core::mentions::range(3, 8, "@alice:example.org")]
        );
    }

    /// A failed mention send retries with its pills: the fallback re-queues the
    /// row's own content through the rich path, not the bare display name.
    #[test]
    fn a_failed_mention_echo_retries_with_its_pill() {
        use booplet_ui_model::model::Mention;

        let backend = GateBackend::default();
        let retried = backend.retried.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        let mut failed = Msg::new("txn-mention", "You", "Hi Alice", true, 0);
        failed.tick = booplet_ui_model::model::Tick::Failed;
        failed.mentions = vec![Mention {
            start: 3,
            end: 8,
            user_id: "@alice:example.org".into(),
            mine: false,
        }];
        state.timeline = vec![failed];

        state.update(AppMsg::Retry("txn-mention".into()), &mut Tx::default());

        let seen = retried.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(seen.len(), usize::from(ENABLED));
        if ENABLED {
            assert_eq!(seen[0].0, "room-a");
            assert_eq!(seen[0].1, "txn-mention");
            assert_eq!(seen[0].2.body, "Hi Alice");
            assert_eq!(seen[0].2.user_ids(), vec!["@alice:example.org"]);
        }
    }

    /// The attachment caption is the composer's draft, pills included.
    #[test]
    fn an_attachment_caption_carries_the_composer_pills() {
        use std::path::PathBuf;

        use crate::compose_mode::{AttachKind, Staged};

        let backend = GateBackend::default();
        let attachments = backend.attachments.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        state.composer.replace_text("Hi ");
        state.composer.insert_pill("@alice:example.org", "Alice");
        state.staged = Some(Staged {
            kind: AttachKind::File,
            name: "notes.txt".into(),
            size: 5,
            path: Some(PathBuf::from("/tmp/notes.txt")),
            bytes: None,
            photo: None,
            preview: None,
        });

        state.update(AppMsg::Submit, &mut Tx::default());

        let requests = attachments.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(requests.len(), usize::from(ENABLED));
        if ENABLED {
            let caption = requests[0].caption.as_ref().expect("the caption travels");
            assert_eq!(caption.body, "Hi Alice");
            assert_eq!(caption.user_ids(), vec!["@alice:example.org"]);
        }
    }

    /// Deleting your own message hands a redaction to the backend; the row waits
    /// for the server's echo instead of pretending locally.
    #[test]
    fn a_live_delete_hands_a_redaction_to_the_backend() {
        let backend = GateBackend::default();
        let redactions = backend.redactions.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        state.timeline = vec![Msg::new("$d1", "You", "oops", true, 0)];

        state.update(AppMsg::DeleteLocally("$d1".into()), &mut Tx::default());

        let seen = redactions.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(seen.len(), usize::from(ENABLED));
        if ENABLED {
            assert_eq!(seen[0], ("room-a".to_string(), "$d1".to_string()));
            assert!(!state.timeline[0].redacted, "the server echo owns the row");
        } else {
            assert!(!state.timeline[0].redacted);
            assert!(
                state
                    .toasts
                    .iter()
                    .any(|t| t.text.contains("Read-only account"))
            );
        }
    }

    /// A typed draft sends a typing notice only in the write build, and at most
    /// once per refresh window.
    #[test]
    fn a_live_draft_sends_typing_only_in_the_write_build() {
        let backend = GateBackend::default();
        let typing = backend.typing.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);

        state.composer.replace_text("hello");
        state.update(AppMsg::DraftChanged, &mut Tx::default());
        state.update(AppMsg::DraftChanged, &mut Tx::default());

        let seen = typing.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(
            seen.len(),
            usize::from(ENABLED),
            "one notice per refresh window, none on a read-only build"
        );
        if ENABLED {
            assert_eq!(seen[0], ("room-a".to_string(), true));
        }
    }

    /// One Send with several staged files hands every one to the backend; the
    /// caption rides the first and the rest follow as their own media events.
    #[test]
    fn a_single_send_carries_every_staged_attachment() {
        use std::path::PathBuf;

        use crate::compose_mode::{AttachKind, Staged};

        fn staged(name: &str) -> Staged {
            Staged {
                kind: AttachKind::File,
                name: name.into(),
                size: 5,
                path: Some(PathBuf::from(format!("/tmp/{name}"))),
                bytes: None,
                photo: None,
                preview: None,
            }
        }

        let backend = GateBackend::default();
        let attachments = backend.attachments.clone();
        let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
        state.composer.replace_text("two files");
        state.staged = Some(staged("one.txt"));
        state.staged_more.push(staged("two.txt"));

        state.update(AppMsg::Submit, &mut Tx::default());

        let requests = attachments.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(requests.len(), 2 * usize::from(ENABLED));
        if ENABLED {
            assert_eq!(
                requests[0].caption.as_ref().map(|c| c.body.as_str()),
                Some("two files")
            );
            assert_eq!(requests[0].name, "one.txt");
            assert_eq!(requests[1].caption, None, "only the first carries it");
            assert_eq!(requests[1].name, "two.txt");
            assert_ne!(requests[0].txn, requests[1].txn, "one echo per file");
            assert!(state.staged.is_none() && state.staged_more.is_empty());
        } else {
            assert_eq!(
                state.staged.as_ref().map(|s| s.name.as_str()),
                Some("one.txt"),
                "a read-only build keeps every file staged"
            );
            assert_eq!(state.staged_more.len(), 1);
        }
    }
}
