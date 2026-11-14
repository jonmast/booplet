//! Plain data that crosses the tokio ⇄ GTK thread boundary.
//!
//! Nothing here is a GObject: the background sync/timeline tasks build these
//! structures and send them over a `std::sync::mpsc` channel. The UI thread
//! turns them into `ChatSummary` / `TimelineItem` objects. This keeps the
//! incremental-diff contract testable without a display server.

use crate::model::{ChatData, MsgData, SendStatus};

/// A diff over the room list, mirroring `eyeball_im::VectorDiff` so the
/// `GtkListView` model can be kept in sync without rebuilding it.
#[derive(Clone, Debug)]
pub enum ChatDiff {
    Append(Vec<ChatData>),
    Clear,
    PushFront(ChatData),
    PushBack(ChatData),
    PopFront,
    PopBack,
    Insert { index: usize, value: ChatData },
    Set { index: usize, value: ChatData },
    Remove { index: usize },
    Truncate { length: usize },
    Reset(Vec<ChatData>),
}

/// Apply a batch of diffs to a plain vector. Used by the UI thread and by the
/// unit tests; returns `Err` on an index that would desynchronise the model.
#[cfg_attr(not(test), allow(dead_code))]
pub fn apply_chat_diffs(rows: &mut Vec<ChatData>, diffs: &[ChatDiff]) -> Result<(), String> {
    for diff in diffs {
        match diff {
            ChatDiff::Append(values) => rows.extend(values.iter().cloned()),
            ChatDiff::Clear => rows.clear(),
            ChatDiff::PushFront(value) => rows.insert(0, value.clone()),
            ChatDiff::PushBack(value) => rows.push(value.clone()),
            ChatDiff::PopFront => {
                if rows.is_empty() {
                    return Err("PopFront on an empty list".into());
                }
                rows.remove(0);
            }
            ChatDiff::PopBack => {
                if rows.pop().is_none() {
                    return Err("PopBack on an empty list".into());
                }
            }
            ChatDiff::Insert { index, value } => {
                if *index > rows.len() {
                    return Err(format!("Insert({index}) past len {}", rows.len()));
                }
                rows.insert(*index, value.clone());
            }
            ChatDiff::Set { index, value } => {
                let Some(slot) = rows.get_mut(*index) else {
                    return Err(format!("Set({index}) past len {}", rows.len()));
                };
                *slot = value.clone();
            }
            ChatDiff::Remove { index } => {
                if *index >= rows.len() {
                    return Err(format!("Remove({index}) past len {}", rows.len()));
                }
                rows.remove(*index);
            }
            ChatDiff::Truncate { length } => {
                if *length > rows.len() {
                    return Err(format!("Truncate({length}) past len {}", rows.len()));
                }
                rows.truncate(*length);
            }
            ChatDiff::Reset(values) => {
                rows.clear();
                rows.extend(values.iter().cloned());
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Divider,
    Notice,
    Message,
    /// A source-timeline item that is consumed by the mapper (for example
    /// `com.beeper.message_send_status`) but occupies a slot so diff indices
    /// stay aligned. The UI renders it with zero height.
    Hidden,
}

/// One source-timeline item, already mapped to UI-shaped data.
#[derive(Clone, Debug)]
pub struct RowData {
    pub kind: RowKind,
    pub label: String,
    pub message: Option<MsgData>,
    /// Stable source identifier (event id / transaction id) for this row.
    pub event_id: Option<String>,
    pub accent: bool,
}

impl RowData {
    pub fn hidden() -> Self {
        Self {
            kind: RowKind::Hidden,
            label: String::new(),
            message: None,
            event_id: None,
            accent: false,
        }
    }
}

/// A diff over the open room's timeline, mirroring `eyeball_im::VectorDiff`.
#[derive(Clone, Debug)]
pub enum TimelineDiff {
    Append(Vec<RowData>),
    Clear,
    PushFront(RowData),
    PushBack(RowData),
    PopFront,
    PopBack,
    Insert {
        index: usize,
        value: RowData,
    },
    Set {
        index: usize,
        value: RowData,
    },
    Remove {
        index: usize,
    },
    Truncate {
        length: usize,
    },
    Reset(Vec<RowData>),
    /// Delivery ticks arrived for a message that is already on screen.
    Status {
        event_id: String,
        status: SendStatus,
    },
    /// Back-pagination state changed (`true` once the start was reached).
    AtStart(bool),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Network;

    fn row(id: &str) -> ChatData {
        ChatData::new(id, format!("Chat {id}"), Network::IMessage)
    }

    fn ids(rows: &[ChatData]) -> Vec<String> {
        rows.iter().map(|r| r.id.clone()).collect()
    }

    #[test]
    fn diffs_keep_the_ui_store_in_lockstep() {
        let mut rows = Vec::new();
        apply_chat_diffs(
            &mut rows,
            &[
                ChatDiff::Reset(vec![row("a"), row("b")]),
                ChatDiff::Append(vec![row("c")]),
            ],
        )
        .unwrap();
        assert_eq!(ids(&rows), ["a", "b", "c"]);

        apply_chat_diffs(
            &mut rows,
            &[
                ChatDiff::PushFront(row("z")),
                ChatDiff::Insert {
                    index: 1,
                    value: row("d"),
                },
                ChatDiff::Set {
                    index: 2,
                    value: row("B"),
                },
                ChatDiff::Remove { index: 0 },
                ChatDiff::PushBack(row("e")),
            ],
        )
        .unwrap();
        assert_eq!(ids(&rows), ["d", "B", "b", "c", "e"]);

        apply_chat_diffs(
            &mut rows,
            &[
                ChatDiff::PopFront,
                ChatDiff::PopBack,
                ChatDiff::Truncate { length: 1 },
            ],
        )
        .unwrap();
        assert_eq!(ids(&rows), ["B"]);

        apply_chat_diffs(&mut rows, &[ChatDiff::Clear]).unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn bad_indices_are_reported_not_applied() {
        let mut rows = vec![row("a")];
        let err = apply_chat_diffs(
            &mut rows,
            &[ChatDiff::Set {
                index: 9,
                value: row("x"),
            }],
        )
        .unwrap_err();
        assert!(err.contains("Set"));
        let err = apply_chat_diffs(&mut rows, &[ChatDiff::Remove { index: 3 }]).unwrap_err();
        assert!(err.contains("Remove"));
    }
}

#[derive(Debug)]
pub enum BackendEvent {
    /// A stored session could not be restored; the UI must show onboarding.
    NeedsLogin {
        message: Option<String>,
    },
    /// A session is restored and its bridge accounts are known; build the shell.
    SessionReady {
        account_name: String,
        accounts: Vec<crate::model::AccountData>,
    },
    /// Room-list diffs, already mapped on the tokio thread.
    Chats(Vec<ChatDiff>),
    /// Later updates for rooms that are already in the list (classification,
    /// inbox flags). Applied in place, then one re-filter/re-sort is done.
    ChatUpdates(Vec<ChatData>),
    /// Bridge accounts changed.
    Accounts(Vec<crate::model::AccountData>),
    /// A decoded-at-request-size media blob is ready (raw bytes; the UI thread
    /// decodes it into a `gdk::Texture`).
    MediaReady {
        key: String,
        bytes: Vec<u8>,
    },
    MediaFailed {
        key: String,
    },
    /// A full-size (decrypted) media file was written to disk for playback.
    MediaFileReady {
        key: String,
        path: String,
    },
    /// Timeline diffs for the currently open room.
    Timeline(TimelineDiff),
    /// Non-blocking status text for the window's toast.
    Toast(String),
    /// Fatal sync problem worth surfacing (sync keeps retrying by itself).
    SyncWarning(String),
    /// Login flow events.
    Auth(AuthEvent),
}

#[derive(Clone, Debug)]
pub enum AuthEvent {
    CodeSent,
    CodeRejected(String),
    CodeFailed(String),
    /// Email + code accepted; the account needs its recovery code (or skip).
    NeedsRecovery {
        recovery_enabled: bool,
    },
    RecoveryDone {
        message: Option<String>,
    },
    RecoveryFailed(String),
    /// The client is opening (this can take a moment on a cold cache).
    Opening,
    Error(String),
}
