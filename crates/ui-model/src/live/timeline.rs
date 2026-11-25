//! One open room: the build ticket, the matrix-sdk-ui timeline stream and the
//! event-cache repairs (booplet-wz9).
//!
//! `run_timeline` owns the room's loop: it publishes the cached rows at once,
//! seeds an empty cache from one `/messages` page, repairs a stale tail and
//! turns SDK diffs into the UI's incremental changes.

use super::*;

/// The shared slots one room build publishes into: its open timeline and the
/// composer's `@` picker member cache.
pub(crate) struct RoomSlots {
    pub(crate) open: Arc<Mutex<Option<OpenTimeline>>>,
    pub(crate) members: Arc<Mutex<(String, Vec<Member>)>>,
}

/// The generation counter plus this build's number: a build publishes only while
/// it is still the newest request.
pub(crate) struct BuildTicket {
    pub(crate) generation: Arc<AtomicU64>,
    pub(crate) build: u64,
}

impl BuildTicket {
    fn current(&self) -> bool {
        self.generation.load(Ordering::SeqCst) == self.build
    }
}

pub(crate) async fn run_timeline(
    client: matrix_sdk::Client,
    room_id: String,
    mut ctx: MapContext,
    events: Events,
    slots: RoomSlots,
    ticket: BuildTicket,
    focus: Option<String>,
) -> Result<()> {
    let RoomSlots {
        open: open_slot,
        members: members_slot,
    } = slots;
    let id = RoomId::parse(&room_id).context("parsing the room id")?;
    let Some(room) = client.get_room(&id) else {
        if let Some(target) = focus {
            // Do not leave the UI in "loading around that message" forever.
            events.send(BackendEvent::TimelineContext {
                chat_id: room_id,
                target,
                rows: Vec::new(),
            });
        }
        return Ok(());
    };
    let label = room_label(&room_id);
    let opened_at = std::time::Instant::now();
    let current = || ticket.current();

    // Ephemeral typing (receiving only). The list is user ids; a name comes from
    // the room's joined-member store, and an id the client cannot name is left
    // out rather than drawn as `@user:server`. The guard keeps the handler
    // alive for as long as this room's loop runs.
    let (_typing_guard, mut typing_rx) = room.subscribe_to_typing_notifications();
    let member_names = member_names(&room).await;
    // The composer's `@` picker can open as soon as the chat does; publish the
    // same member store it would ask for (the fetch is local, no request).
    let members = room_member_list(&room, &ctx.me).await;
    if let Ok(mut slot) = members_slot.lock() {
        *slot = (room_id.clone(), members.clone());
    }
    events.send(BackendEvent::Members {
        chat_id: room_id.clone(),
        members,
    });
    // Reaction senders are user ids; the same member store names them for the
    // "who reacted" list. Unknown ids fall back to their localpart in the mapper.
    ctx.names = member_names.clone();

    // What the event cache can hand a live timeline *before* this open. Only a
    // non-empty cache can have a stale tail, and a context window is not the
    // tail: it fetches its own `/context` rows.
    let cached_tail = if focus.is_none() {
        cache_tail(&client, &id).await
    } else {
        None
    };
    if !current() {
        trace(format_args!("{label}: superseded before it opened"));
        return Ok(());
    }
    let timeline = open_timeline(&room, focus.as_deref()).await?;
    // The user moved on while this room was building: a live matrix-sdk-ui
    // timeline keeps working from the event cache, so the room's own build must
    // not take the slot (that would cancel the timeline the user is reading).
    if !current() {
        trace(format_args!(
            "{label}: superseded after building in {:?}; not publishing",
            opened_at.elapsed()
        ));
        return Ok(());
    }
    // Publish the timeline before the first page so a scroll during the initial
    // fill can page history (the UI's "older" request targets it by room).
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    if let Ok(mut slot) = open_slot.lock() {
        *slot = Some(OpenTimeline {
            room_id: room_id.clone(),
            timeline: timeline.clone(),
            cancel: cancel_tx,
            focus: focus.clone(),
            #[cfg(feature = "live-write")]
            outgoing: Default::default(),
        });
    }
    let (mut items, mut stream) = timeline.subscribe().await;
    // Local echoes already in the cache (a reopened room with a pending send)
    // get their retry handles registered with the first page.
    note_echoes(&open_slot, &room_id, items.iter());
    trace(format_args!(
        "{label}: opened with {} source items in {:?}",
        items.len(),
        opened_at.elapsed()
    ));

    let inputs: Vec<_> = items.iter().map(|item| decode_item(item, &ctx)).collect();
    let (mut window, _) = TimelineWindow::from_inputs(ctx.clone(), inputs);
    let mut at_start = false;
    if !current() {
        trace(format_args!("{label}: superseded before the first page"));
        return Ok(());
    }
    // Counts only: what the room holds decides whether probe 8 can use it, and a
    // count is not private content.
    trace_media_summary(&label, &window.rows());
    // Publish what the cache already holds (booplet-wm1). This used to wait for
    // `fill_initial` to collect a screenful, so a room whose cache was empty but
    // whose `/messages` page was slow showed nothing for seconds even though the
    // UI was ready. Everything below fills the pane in the background and sends
    // incremental prepends.
    if let Some(target) = focus.clone() {
        // A context window: the UI shows a "back to latest" banner, and the
        // target is rung by its id.
        if !events.send(BackendEvent::TimelineContext {
            chat_id: room_id.clone(),
            target,
            rows: window.rows(),
        }) {
            return Ok(());
        }
    } else {
        if !events.send(BackendEvent::TimelineReadPosition {
            chat_id: room_id.clone(),
            read_through: window.read_through(),
        }) {
            return Ok(());
        }
        if !events.send(BackendEvent::TimelineReset {
            chat_id: room_id.clone(),
            rows: window.rows(),
        }) {
            return Ok(());
        }
    }
    // No cached timeline and therefore no pagination token: matrix-sdk would
    // wait 3 s for a `prev_batch`. Seed the newest page from history *after* the
    // first paint; the page reaches the open timeline through the same event
    // cache diff stream as any other back-pagination. A chat switch cancels the
    // request instead of leaving it to finish unseen.
    if cached_tail.is_none() && focus.is_none() {
        tokio::select! {
            _ = &mut cancel_rx => return Ok(()),
            _ = seed_history(&client, &room, &label) => {}
        }
    }
    // A live reply carries only its target's event id until somebody asks the
    // timeline for the details; without this request every quote drew "…".
    let mut reply_retries = ReplyRetries::new();
    ask_for_reply_details(&timeline, window.msgs(), &mut reply_retries);

    // A live matrix-sdk-ui timeline can only paginate *backwards*, so anything
    // the event cache missed at the tail is invisible forever. Compare the
    // cache tail with the server (one read-only `/messages` page) and rebuild
    // from the newest page when the store is behind. Old rows stay on screen
    // until the repaired snapshot arrives.
    if let Some(cached) = cached_tail {
        let server_newest = remote_tail(&room).await;
        trace(format_args!(
            "{label}: tail check: cache {} events, newest {}, order {}; server newest {}",
            cached.count,
            clock(cached.newest),
            if cached.inverted {
                "INVERTED"
            } else {
                "ascending"
            },
            server_newest.map_or_else(|| "-".to_owned(), clock)
        ));
        let stale = stale_tail(cached.newest, server_newest);
        if cached.inverted || stale.is_some() {
            match stale {
                Some(server_newest) => trace(format_args!(
                    "{label}: STALE TAIL: server is {} ms ahead; clearing the event cache",
                    server_newest - cached.newest
                )),
                // A cache seeded by the old `dir=b` path has the right newest
                // event in the wrong order, so the timestamp probe alone can
                // never see it. Clear it the same way.
                None => trace(format_args!(
                    "{label}: INVERTED CACHE: the chunk's adjacent pairs mostly descend; clearing the event cache"
                )),
            }
            // `forget_room` leaves a state entry behind in matrix-sdk 0.19 and
            // later `event_cache().room()` calls fail; the documented
            // "clear everything, keep the handles" path is the safe repair.
            match client.event_cache().clear_all_rooms().await {
                Ok(()) => {
                    drain_until_cleared(&mut stream, &mut window, &mut items, &ctx).await;
                    seed_history(&client, &room, &label).await;
                    let late = drain_quiet(&mut stream, &mut window, &mut items, &ctx).await;
                    trace(format_args!(
                        "{label}: repaired: {late} late batches, {} rows",
                        window.visible_len()
                    ));
                    // The repair is only useful if the rebuilt cache is ordered;
                    // say so instead of leaving the next open to discover it.
                    if let Some(after) = cache_tail(&client, &id).await {
                        trace(format_args!(
                            "{label}: repaired cache: {} events, order {}",
                            after.count,
                            if after.inverted {
                                "INVERTED"
                            } else {
                                "ascending"
                            }
                        ));
                    }
                    trace_media_summary(&label, &window.rows());
                    if !events.send(BackendEvent::TimelineReadPosition {
                        chat_id: room_id.clone(),
                        read_through: window.read_through(),
                    }) {
                        return Ok(());
                    }
                    if !events.send(BackendEvent::TimelineReset {
                        chat_id: room_id.clone(),
                        rows: window.rows(),
                    }) {
                        return Ok(());
                    }
                    ask_for_reply_details(&timeline, window.msgs(), &mut reply_retries);
                }
                Err(e) => trace(format_args!(
                    "{label}: could not clear the event cache: {e}"
                )),
            }
        }
    }

    let mut fill_tick = tokio::time::interval(std::time::Duration::from_millis(400));
    fill_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut cancel_rx => break,
            _ = fill_tick.tick() => {
                // Safety net for a timeline that was still empty when built:
                // keep asking for history until the pane can fill a viewport.
                // A context window is not filled: it is visibly a window.
                if focus.is_none() && !at_start && window.visible_len() < INITIAL_VISIBLE_TARGET {
                    match timeline.paginate_backwards(30).await {
                        Ok(hit_start) => {
                            trace(format_args!(
                                "{label}: fill paginated: hit_start={hit_start}, {} rows",
                                window.visible_len()
                            ));
                            at_start = hit_start;
                        }
                        Err(e) => trace(format_args!("{label}: back-pagination failed: {e}")),
                    }
                }
                // A failed (or unresolved) quote-detail request is retried on
                // this tick, which respects the retry's 30 s backoff; without
                // it a transient failure pinned "…" until the room reopened.
                ask_for_reply_details(&timeline, window.msgs(), &mut reply_retries);
            }
            typing = typing_rx.recv() => {
                // A sync's `m.typing` list replaces the previous one. Lagged
                // updates are dropped: the next list is authoritative anyway.
                if let Ok(ids) = typing {
                    let names: Vec<String> = ids
                        .iter()
                        .filter_map(|id| member_names.get(id.as_str()).cloned())
                        .collect();
                    if !events.send(BackendEvent::Typing {
                        chat_id: room_id.clone(),
                        names,
                    }) {
                        return Ok(());
                    }
                }
            }
            batch = stream.next() => {
                match batch {
                    Some(diffs) => {
                        note_echo_diff(&open_slot, &room_id, &diffs);
                        let mut changes = Vec::new();
                        for diff in diffs {
                            apply_source(&mut window, &mut items, diff, &ctx, &mut changes);
                        }
                        if !changes.is_empty() {
                            if !events.send(BackendEvent::TimelineChanges {
                                chat_id: room_id.clone(),
                                changes,
                            }) {
                                return Ok(());
                            }
                            ask_for_reply_details(
                                &timeline,
                                window.msgs(),
                                &mut reply_retries,
                            );
                        }
                    }
                    None => break,
                }
            }
        }
    }
    Ok(())
}

/// Remember the `SendHandle` behind each local echo in `items`, keyed by the
/// transaction id the UI's row uses. The handle is the SDK's own (exposed by the
/// echo), so a retry re-queues exactly the event the user sees.
#[cfg(feature = "live-write")]
pub(crate) fn note_echoes<'a>(
    open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    room_id: &str,
    items: impl Iterator<Item = &'a Arc<TimelineItem>>,
) {
    let mut found = Vec::new();
    for item in items {
        let Some(event) = item.as_event() else {
            continue;
        };
        if !event.is_local_echo() {
            continue;
        }
        let Some(txn) = event.transaction_id() else {
            continue;
        };
        let Some(handle) = event.local_echo_send_handle() else {
            continue;
        };
        found.push((txn.to_string(), handle));
    }
    if found.is_empty() {
        return;
    }
    if let Ok(mut slot) = open_slot.lock()
        && let Some(open) = slot.as_mut()
        && open.room_id == room_id
    {
        for (txn, handle) in found {
            open.outgoing.insert(&txn, handle);
        }
    }
}

#[cfg(not(feature = "live-write"))]
pub(crate) fn note_echoes<'a>(
    _open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    _room_id: &str,
    _items: impl Iterator<Item = &'a Arc<TimelineItem>>,
) {
}

/// The same for a stream batch, before it is applied.
#[cfg(feature = "live-write")]
pub(crate) fn note_echo_diff(
    open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    room_id: &str,
    diffs: &[VectorDiff<Arc<TimelineItem>>],
) {
    for diff in diffs {
        match diff {
            VectorDiff::Append { values } | VectorDiff::Reset { values } => {
                note_echoes(open_slot, room_id, values.iter());
            }
            VectorDiff::PushFront { value }
            | VectorDiff::PushBack { value }
            | VectorDiff::Insert { value, .. }
            | VectorDiff::Set { value, .. } => {
                note_echoes(open_slot, room_id, std::iter::once(value));
            }
            _ => {}
        }
    }
}

#[cfg(not(feature = "live-write"))]
pub(crate) fn note_echo_diff(
    _open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    _room_id: &str,
    _diffs: &[VectorDiff<Arc<TimelineItem>>],
) {
}

/// Tell the UI a walk ended before it could start (no session, no room). The
/// find bar then says how far it got instead of waiting on a batch that will
/// never come.
pub(crate) fn end_search(events: &Events, request: &crate::search_history::Request) {
    events.send(BackendEvent::HistoryBatch(crate::search_history::Batch {
        search_id: request.id,
        chat_id: request.chat_id.clone(),
        hits: Vec::new(),
        scanned: 0,
        at_start: false,
        done: true,
    }));
}

/// Answer a media request the backend cannot run (no client or room yet) with
/// an empty, finished batch, so the panel's "Load more" row cannot sit in a
/// loading state forever.
pub(crate) fn end_media_walk(events: &Events, request: &crate::media_history::Request) {
    events.send(BackendEvent::MediaBatch(crate::media_history::Batch {
        id: request.id,
        chat_id: request.chat_id.clone(),
        tiles: Vec::new(),
        next: None,
        scanned: 0,
        at_start: true,
        done: true,
    }));
}

/// The room's joined members by user id, for display names the event itself
/// does not carry (reaction senders, a `/messages` row's sender, an index row's
/// sender).
pub(crate) async fn member_names(room: &matrix_sdk::Room) -> HashMap<String, String> {
    room.members_no_sync(RoomMemberships::JOIN)
        .await
        .map(|members| {
            members
                .into_iter()
                .map(|member| {
                    let name = member
                        .display_name()
                        .map(str::to_owned)
                        .unwrap_or_else(|| member.user_id().localpart().to_owned());
                    (member.user_id().to_string(), name)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The room's joined members, for the composer's `@` picker and the info panel's
/// roster.
///
/// Read-only: the local member store first, then the SDK's `/members` fetch when
/// the store is still empty (a freshly joined room). Every joined member is
/// returned, this account included and marked [`Member::is_me`]: the panel shows
/// the full roster, while the `@` picker filters self out (you cannot mention
/// yourself).
pub(crate) async fn room_member_list(room: &matrix_sdk::Room, me: &str) -> Vec<Member> {
    let mut members = room
        .members_no_sync(RoomMemberships::JOIN)
        .await
        .unwrap_or_default();
    if members.is_empty() {
        members = room
            .members(RoomMemberships::JOIN)
            .await
            .unwrap_or_default();
    }
    member_rows(members, me)
}

/// The room's **complete** joined members, for the info panel's roster
/// (booplet-rb8).
///
/// Unlike [`room_member_list`] this always asks the SDK for `/members` (a read)
/// instead of trusting the lazily filled local store: classic sync loads only
/// the senders it has seen, and a room with 40 people can hold five names. It
/// paginates internally, so a large room costs several requests once, when the
/// panel is opened and the store is short.
pub(crate) async fn room_member_list_full(room: &matrix_sdk::Room, me: &str) -> Vec<Member> {
    let known = room
        .members_no_sync(RoomMemberships::JOIN)
        .await
        .unwrap_or_default();
    let members = room.members(RoomMemberships::JOIN).await.unwrap_or(known);
    member_rows(members, me)
}

/// Map SDK members to the plain [`Member`] the UI keeps, self first.
pub(crate) fn member_rows(members: Vec<matrix_sdk::room::RoomMember>, me: &str) -> Vec<Member> {
    let mut out: Vec<Member> = members
        .into_iter()
        .map(|member| {
            let name = member
                .display_name()
                .map(str::to_owned)
                .unwrap_or_else(|| member.user_id().localpart().to_owned());
            let is_me = member.user_id().as_str() == me;
            Member {
                user_id: member.user_id().to_string(),
                name,
                avatar: member
                    .avatar_url()
                    .map(|mxc| Avatar::plain(mxc.to_string())),
                is_me,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_me
            .cmp(&a.is_me)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.user_id.cmp(&b.user_id))
    });
    out
}

/// Map one `/messages` event to a row for the history walks (the find bar's
/// text search and the info panel's shared media).
///
/// `/messages` already decrypts when it can, so an encrypted room is read
/// exactly like a plain one. Only original room messages are candidates: a
/// membership change, a reaction or a redaction has nothing to find, and an
/// undecryptable event is skipped rather than sent to the UI as an empty row.
pub(crate) fn message_event_row(
    event: &matrix_sdk::deserialized_responses::TimelineEvent,
    ctx: &MapContext,
) -> Option<Msg> {
    use matrix_sdk::ruma::events::{
        AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
    };
    let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
        SyncMessageLikeEvent::Original(message),
    )) = event.kind.raw().deserialize().ok()?
    else {
        return None;
    };
    let content = serde_json::to_value(&message.content).ok()?;
    let sender_id = message.sender.to_string();
    let input = EventInput {
        event_id: message.event_id.to_string(),
        sender_name: ctx.names.get(&sender_id).cloned(),
        sender_id: sender_id.clone(),
        avatar: None,
        own: sender_id == ctx.me,
        timestamp_ms: u64::from(message.origin_server_ts.0) as i64,
        kind: Kind::Message {
            content,
            edited: false,
        },
        send_state: SendState::None,
        read_by_others: false,
        reactions: Vec::new(),
        reply: None,
    };
    live_map::map_event(&input, ctx, &HashMap::new()).row
}

/// Fill an empty room cache from the end of its history in one read-only
/// `/messages` round-trip.
pub(crate) async fn seed_history(
    client: &matrix_sdk::Client,
    room: &matrix_sdk::Room,
    label: &str,
) {
    match booplet_core::eventcache::seed_from_history(client, room).await {
        Ok(true) => trace(format_args!("{label}: seeded the newest history page")),
        Ok(false) => {}
        Err(e) => trace(format_args!("{label}: could not seed history: {e}")),
    }
}

/// What the event cache can hand a live timeline before this open.
pub(crate) struct CacheTail {
    /// Newest cached `origin_server_ts` in ms.
    newest: i64,
    /// How many events the cache holds (a count is not private content).
    count: usize,
    /// The cache's first event is newer than its last one: its linked chunk is
    /// stored newest-first. The seed path used to feed a `dir=b` page through
    /// unreversed (fixed in `core::eventcache`), and caches written by that
    /// build stay inverted on disk until they are rebuilt. A live timeline can
    /// only paginate backwards, so the repair has to start here.
    inverted: bool,
}

/// The cache's newest timestamp, count and whether its order is inverted, or
/// `None` when empty.
pub(crate) async fn cache_tail(client: &matrix_sdk::Client, room_id: &RoomId) -> Option<CacheTail> {
    let (cache, _handle) = client.event_cache().room(room_id).await.ok()?;
    let events = cache.events().await.ok()?;
    let times: Vec<i64> = events
        .iter()
        .filter_map(|event| event.timestamp_raw())
        .map(|ts| u64::from(ts.0) as i64)
        .collect();
    let newest = times.iter().copied().max()?;
    Some(CacheTail {
        newest,
        count: events.len(),
        inverted: cache_is_inverted(&times),
    })
}

/// A linked chunk stored newest-first.
///
/// The old reversed seed put *nearly every* adjacent pair in descending order.
/// A single late or backfilled event at the tail (a bridge replay) makes one
/// descending pair in an otherwise ascending cache, and one pair in the middle
/// is the same shape; neither is the seed defect. Requiring a strict majority
/// of adjacent pairs to descend keeps the repair for a genuinely reversed
/// cache while a normal sync tail no longer clears every room.
pub(crate) fn cache_is_inverted(times: &[i64]) -> bool {
    let mut pairs = 0usize;
    let mut descending = 0usize;
    for pair in times.windows(2) {
        if pair[0] == pair[1] {
            continue;
        }
        pairs += 1;
        if pair[0] > pair[1] {
            descending += 1;
        }
    }
    descending > 0 && descending * 2 > pairs
}

/// The server's newest timestamp when the cache genuinely lost a batch.
///
/// The probe and the cache can hold the *same* newest event with a sub-second
/// difference: a live sync may land while the `/messages` page is in flight, and
/// the two paths round differently. Only a real gap means the store dropped a
/// batch (the incident this repairs was ~9,900 s). Repairing clears every room's
/// event cache and costs a reseed plus a full refill, so jitter must never
/// trigger it.
pub(crate) fn stale_tail(cached_newest: i64, server_newest: Option<i64>) -> Option<i64> {
    const TAIL_SLACK_MS: i64 = 2_000;
    server_newest.filter(|server| *server > cached_newest + TAIL_SLACK_MS)
}

/// Newest event timestamp according to the server. One read-only `/messages`
/// page; no token is consumed and nothing is written.
pub(crate) async fn remote_tail(room: &matrix_sdk::Room) -> Option<i64> {
    let mut options = MessagesOptions::new(Direction::Backward);
    options.limit = UInt::from(TAIL_PROBE_EVENTS);
    match room.messages(options).await {
        Ok(messages) => messages
            .chunk
            .iter()
            .filter_map(|event| event.timestamp_raw())
            .map(|ts| u64::from(ts.0) as i64)
            .max(),
        Err(e) => {
            trace(format_args!("tail probe failed: {e}"));
            None
        }
    }
}

pub(crate) async fn drain_until_cleared<S>(
    stream: &mut S,
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    ctx: &MapContext,
) where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<TimelineItem>>>> + Unpin,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(750);
    while window.source_len() > 0 {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(diffs)) => {
                for diff in diffs {
                    apply_source(window, items, diff, ctx, &mut Vec::new());
                }
            }
            _ => break,
        }
    }
}

pub(crate) async fn drain_quiet<S>(
    stream: &mut S,
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    ctx: &MapContext,
) -> usize
where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<TimelineItem>>>> + Unpin,
{
    let started = tokio::time::Instant::now();
    let mut batches = 0usize;
    while started.elapsed() < std::time::Duration::from_secs(3) {
        match tokio::time::timeout(std::time::Duration::from_millis(300), stream.next()).await {
            Ok(Some(diffs)) => {
                batches += 1;
                for diff in diffs {
                    apply_source(window, items, diff, ctx, &mut Vec::new());
                }
            }
            _ => break,
        }
    }
    batches
}

/// Apply one source diff to the mirror and the window, appending the visible
/// changes to `out`.
pub(crate) fn apply_source(
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    diff: VectorDiff<Arc<TimelineItem>>,
    ctx: &MapContext,
    out: &mut Vec<TimelineChange>,
) {
    // Keep the raw vector mirror in step; it is only used for visibility and
    // pagination bookkeeping, so an out-of-range diff is ignored rather than
    // panicking on a source we do not own.
    match &diff {
        VectorDiff::Append { values } => items.extend(values.iter().cloned()),
        VectorDiff::Clear => items.clear(),
        VectorDiff::PushFront { value } => items.insert(0, value.clone()),
        VectorDiff::PushBack { value } => items.push_back(value.clone()),
        VectorDiff::PopFront => {
            let _ = items.pop_front();
        }
        VectorDiff::PopBack => {
            let _ = items.pop_back();
        }
        VectorDiff::Insert { index, value } => {
            if *index <= items.len() {
                items.insert(*index, value.clone());
            }
        }
        VectorDiff::Set { index, value } => {
            if *index < items.len() {
                items.set(*index, value.clone());
            }
        }
        VectorDiff::Remove { index } => {
            if *index < items.len() {
                items.remove(*index);
            }
        }
        VectorDiff::Truncate { length } => items.truncate((*length).min(items.len())),
        VectorDiff::Reset { values } => *items = values.clone(),
    }
    let source = decode_diff(diff, ctx);
    out.extend(window.apply(source));
}

/// Convert matrix-sdk-ui's diff into the plain source diff the shared window
/// understands.
pub(crate) fn decode_diff(
    diff: VectorDiff<Arc<TimelineItem>>,
    ctx: &MapContext,
) -> SourceDiff<EventInput> {
    let decode = |item: &Arc<TimelineItem>| decode_item(item, ctx);
    match diff {
        VectorDiff::Append { values } => SourceDiff::Append {
            values: values.iter().map(decode).collect(),
        },
        VectorDiff::Clear => SourceDiff::Clear,
        VectorDiff::PushFront { value } => SourceDiff::PushFront {
            value: decode(&value),
        },
        VectorDiff::PushBack { value } => SourceDiff::PushBack {
            value: decode(&value),
        },
        VectorDiff::PopFront => SourceDiff::PopFront,
        VectorDiff::PopBack => SourceDiff::PopBack,
        VectorDiff::Insert { index, value } => SourceDiff::Insert {
            index,
            value: decode(&value),
        },
        VectorDiff::Set { index, value } => SourceDiff::Set {
            index,
            value: decode(&value),
        },
        VectorDiff::Remove { index } => SourceDiff::Remove { index },
        VectorDiff::Truncate { length } => SourceDiff::Truncate { length },
        VectorDiff::Reset { values } => SourceDiff::Reset {
            values: values.iter().map(decode).collect(),
        },
    }
}

// ---------------------------------------------------------------------------
// SDK item → plain event
// ---------------------------------------------------------------------------
