# booplet-kns — persisting the send Outbox

Research 2026-11-22. matrix-sdk version is the one pinned in `Cargo.lock`
(`matrix-sdk 0.19.1`, `matrix-sdk-ui 0.19.1`, `matrix-sdk-sqlite 0.19.1`);
source paths below are from the local cargo registry, with upstream links.

## TL;DR

- **Yes — matrix-sdk already persists pending/failed sends across restarts**, in
  the same SQLite state store Booplet uses, including the bytes of a pending
  media upload (kept in the media cache until uploaded).
- The missing piece is **startup re-activation**: the SDK docs say to call
  `SendQueue::respawn_tasks_for_rooms_with_unsent_requests()` during client
  initialisation; otherwise persisted requests are only resumed when the room's
  send queue is opened for the first time. **Booplet never calls it.**
- The in-memory `Outbox` (txn → `SendHandle`) cannot and should not be
  persisted: `SendHandle` is not constructible from outside the SDK. It is
  re-derived from the timeline's local echoes, and Booplet already does that
  (`note_echoes`), so **retry-by-handle works again after a restart as soon as
  the chat is opened**.
- Recommendation: rely on SDK persistence. Add one startup call, keep the
  `Outbox` as a per-open-timeline handle cache, and (optionally) build a global
  "pending sends" list from `SendQueue::local_echoes()`.

## What the SDK persists

### Queue entries

`matrix-sdk/src/send_queue/mod.rs` module docs (lines 30-60) and
`QueueStorage`:

- every queued request is written through the state store before sending:
  `save_send_queue_request` / `push_media` (`upload.rs:250`), and dependents for
  media uploads via `save_dependent_queued_request`;
- the store can enumerate rooms with unsent work:
  `StateStore::load_rooms_with_unsent_requests` (called from
  `send_queue/mod.rs:228` and `:325`; SQLite implementation
  `matrix-sdk-sqlite-0.19.1/src/state_store.rs:2189`, table
  `send_queue_events`);
- a room's requests are reloaded by
  `load_send_queue_requests` (`matrix-sdk-sqlite-0.19.1/src/state_store.rs:2124`);
- failure/wedge status is persisted too (`update_send_queue_request_status`,
  `send_queue/mod.rs:1544`), so a failed send comes back as failed rather than
  as a fresh send.

Upstream: <https://github.com/matrix-org/matrix-rust-sdk/blob/main/crates/matrix-sdk/src/send_queue/mod.rs>

### Media bytes for a pending upload

`send_queue/upload.rs::cache_media` (line 419) stores the file in the media
cache with `IgnoreMediaRetentionPolicy::Yes` ("Make sure that the file is stored
until it has been uploaded"), and only then queues the upload request. So after
a restart the queue still has the bytes for a picked/pasted attachment; it does
not need the original path.

This matters for Booplet because `live_send::send_attachment` reads the file
into memory and hands the bytes to the SDK — after queueing, the SDK owns them
(<https://github.com/matrix-org/matrix-rust-sdk/blob/main/crates/matrix-sdk/src/send_queue/upload.rs#L419-L485>).

### What is *not* persisted: `SendHandle`

`SendHandle` (`send_queue/mod.rs:2798`) has private fields and its constructor
is `#[cfg(test)]`, so a client cannot rebuild a handle from a transaction id
after a restart. Handles are obtained by:
- the return value of `send` / `send_attachment` (live path), or
- `EventTimelineItem::local_echo_send_handle()`
  (`matrix-sdk-ui-0.19.1/src/timeline/event_item/mod.rs:642`), for echoes loaded
  into a timeline.

`TimelineBuilder` explicitly loads existing local echoes when a timeline is
built (`matrix-sdk-ui-0.19.1/src/timeline/builder.rs:228-240`:
`room.send_queue().subscribe()` then feeds `local_echoes` into the timeline).
That is the supported way to "recover" the outbox.

## Restart behaviour, precisely

1. **SDK, no app help:** persisted requests only resume when the room's queue is
   first opened (`Client::send_queue().for_room(...)`) — i.e. when the user
   opens that chat and Booplet builds its `Timeline`.
2. **SDK, recommended:** `SendQueue::respawn_tasks_for_rooms_with_unsent_requests()`
   (`send_queue/mod.rs:222`) loads every room that has unsent requests and
   spawns its queue, so sends resume in the background at startup. The module
   docs state this explicitly (lines 44-52): *"It is recommended to call this
   method during initialization of a client, otherwise persisted unsent events
   will only be re-sent after the send queue for the given room has been
   reopened for the first time."*
3. **Booplet today:** `crates/ui-model/src/live.rs:1468` (`note_echoes`) walks
   every timeline diff/window and registers `local_echo_send_handle()` in
   `OpenTimeline.outgoing` (`live.rs:256`); `spawn_retry` (`live.rs:386`) takes
   the handle and calls `live_send::retry`. So **in the currently opened chat**
   a failed send from a previous session is visible, has a handle, and retries
   in place with the same txn id — the acceptance criterion of the issue is
   already met *for that chat*. What is missing is (a) background resume for
   other rooms and (b) any list of pending sends outside the open chat.

Note: `SendOutbox` is cleared on room switch (`Outbox::clear` doc,
`live_send.rs:357`), which is fine because the handles belong to the dropped
timeline and are re-derived when the room is reopened.

## Recommended design

### Rely on the SDK store; do not write a second queue

A custom persisted Outbox would duplicate the SDK's state machine (ordering,
wedges, media upload dependents, dedupe by txn) and could disagree with it after
a crash. The only data Booplet could add is UI metadata (draft text, staged file
path) — and for queued sends the SDK already has the content and bytes.

### Minimum change: resume at session start

In `run_session` (or right after `build_client_inner` + restore), once, on the
live runtime:

```rust
// crates/ui-model/src/live.rs, after the client is restored
let queue = client.send_queue();
queue.respawn_tasks_for_rooms_with_unsent_requests().await;
```

`respawn_…` is a no-op if the queue is disabled; Booplet's queue is enabled by
default (`ClientBuilder` sets `SendQueueData::new(true)`,
`matrix-sdk/src/client/builder/mod.rs:724`). `retry()` already calls
`room.send_queue().set_enabled(true)` before `unwedge`, so a wedged room is
recoverable.

Effect: an image or text queued before a crash/power loss is re-sent on the next
launch without the user opening the chat; events stay in order and keep their
transaction ids, so a send that actually reached the server is de-duplicated.

### Optional: a global "Outbox" view

If the UI wants "3 messages waiting" across chats:

- `SendQueue::local_echoes()` (`send_queue/mod.rs:321`) returns
  `BTreeMap<RoomId, Vec<LocalEcho>>` for every room with unsent requests;
  `LocalEcho { transaction_id, content }` gives the serialized event content
  (so the UI can show text / image filename / caption) but **not** a handle;
- `SendQueue::subscribe()` / `subscribe_errors()` (`send_queue/mod.rs:316,347`)
  stream queue updates and send errors, giving a live pending list;
- to retry/abort one of those echoes, build the room's timeline (the same
  `TimelineBuilder` path `live.rs:1548` uses), find the item by transaction id,
  take `local_echo_send_handle()`, then `unwedge()` / `abort()`
  (`send_queue/mod.rs:2986` / `:2838`). That can be a hidden timeline; it does
  not need to be shown. Alternatively, keep the current UX: the row is retryable
  when the user opens the chat.

Sketch for a cross-room retry helper:

```rust
async fn handle_for(client: &Client, room_id: &RoomId, txn: &TransactionId) -> Option<SendHandle> {
    let room = client.get_room(room_id)?;
    let timeline = TimelineBuilder::new(&room).build().await.ok()?;
    for item in timeline.items().await {
        let Some(ev) = item.as_event() else { continue };
        if ev.transaction_id() == Some(txn) {
            return ev.local_echo_send_handle();
        }
    }
    None
}
```

(Real code should hold/reuse the timeline rather than build one per retry, and
must not `unwrap`; this is the shape, not the patch.)

### What about the staged-but-not-queued attachment?

If the process dies *before* `send_attachment` reaches the SDK, there is nothing
to persist — the composer draft/attachment is not in the SDK. That is the only
case a custom draft journal would cover, and it is a composer-draft feature, not
a send-outbox feature. The issue's acceptance ("retry in place with the same
transaction id") is satisfied without it.

## Caveats

- Persistence requires a state store with send-queue support. Booplet uses
  `sqlite_store_with_config_and_cache_path` (`crates/core/src/matrix.rs:78-88`),
  which does. A cache-only/in-memory build would silently lose the queue.
- `abort()` on an upload is supported (`abort_with_reason` cancels the pending
  media upload first, `send_queue/mod.rs:2838-2875`). Editing an upload's
  content is the only operation that returns `OperationNotImplementedYet`
  (`nyi_for_uploads`, used by `edit_raw` at `send_queue/mod.rs:2908`), so
  "retry + cancel" is fine but "edit a queued image's caption in place" is not.
- Wedged queues block later requests in the same room by design (module docs,
  `send_queue/mod.rs:30-36`). Respawn at startup will retry the wedge and fail
  again, re-wedging; the user still needs the in-chat retry. That is correct
  behaviour, not a bug.
