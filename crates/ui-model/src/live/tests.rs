use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn room_row(avatar_url: Option<&str>, avatar_file: Option<Value>) -> RoomRow {
    // The cache row's defaults fill every other field.
    let mut value = serde_json::json!({
        "room_id": "!r:beeper.local",
        "name": "Room",
        "chat_type": "dm",
    });
    if let Some(url) = avatar_url {
        value["avatar_url"] = Value::String(url.to_owned());
    }
    if let Some(file) = avatar_file {
        value["avatar_file"] = file;
    }
    serde_json::from_value(value).expect("room row fixture")
}

#[test]
fn a_plain_chat_avatar_carries_no_key() {
    let row = room_row(Some("mxc://beeper.com/room"), None);
    let avatar = avatar_from_row(&row).expect("avatar");
    assert_eq!(avatar.mxc, "mxc://beeper.com/room");
    assert!(avatar.encrypted.is_none());
    assert_eq!(
        avatar.spec().cache_key(40),
        Avatar::plain("mxc://beeper.com/room").spec().cache_key(40),
        "the sidebar's key is the same one its fetch answers with"
    );
}

#[test]
fn an_encrypted_chat_avatar_carries_its_file() {
    let file = serde_json::json!({
        "url": "mxc://beeper.com/room-enc",
        "key": { "kty": "oct", "alg": "A256CTR", "k": "b64key", "ext": true },
        "iv": "b64iv",
        "hashes": { "sha256": "b64hash" },
        "v": "v2"
    });
    let row = room_row(Some("mxc://beeper.com/room-enc"), Some(file));
    let avatar = avatar_from_row(&row).expect("avatar");
    assert_eq!(avatar.mxc, "mxc://beeper.com/room-enc");
    let carried = avatar.encrypted.as_ref().expect("file carried");
    assert_eq!(carried.json["v"], "v2");
    assert!(avatar.spec().is_encrypted());

    // A row with no avatar at all still yields nothing.
    assert!(avatar_from_row(&room_row(None, None)).is_none());
}

#[test]
fn a_running_bridge_with_no_login_is_not_a_set_up_account() {
    // booplet-vh0: Beeper lists the cloud iMessage bridge as RUNNING for an
    // account that never linked iMessage. It must not count as set up.
    let bridge = |id: &str, state: &str| booplet_core::bridges::BridgeSummary {
        bridge_id: id.into(),
        network: id.into(),
        network_display: id.into(),
        state: state.into(),
        login_count: 0,
    };
    let inv = BridgeInventory {
        matrix: None,
        bridges: vec![
            bridge("imessagego", "RUNNING"),
            bridge("signal", "BRIDGE_UNREACHABLE"),
            bridge("whatsapp", "RUNNING"),
        ],
        accounts: vec![booplet_core::bridges::BridgeAccount {
            bridge_id: "whatsapp".into(),
            network: "whatsapp".into(),
            network_display: "WhatsApp".into(),
            login_id: "l1".into(),
            state: "CONNECTED".into(),
            display_name: None,
            username: None,
            avatar_url: None,
            user_action: None,
            message: None,
        }],
        source: Default::default(),
    };
    let accounts = accounts_from_inventory(&inv);
    let state = |net| accounts.iter().find(|a| a.network == net).unwrap().state;
    assert_eq!(state(Network::IMessage), AccountState::Unconfigured);
    assert!(!state(Network::IMessage).is_set_up());
    assert_eq!(state(Network::Signal), AccountState::Unconfigured);
    assert_eq!(state(Network::WhatsApp), AccountState::Connected);
    assert_eq!(
        crate::model::visible_networks(&[], &accounts, None),
        vec![Network::WhatsApp]
    );
}

#[test]
fn a_same_event_tail_difference_is_not_stale() {
    // Live jitter: the cache and `/messages` returned the same event with a
    // 400 ms timestamp difference. A repair would clear every room's cache.
    assert_eq!(stale_tail(1_794_776_409_000, Some(1_794_776_409_400)), None);
    assert_eq!(stale_tail(1_794_776_409_000, Some(1_794_776_411_000)), None);
}

#[test]
fn a_dropped_batch_is_stale() {
    // The stored incident: the cache was 9,907 s behind the server.
    assert_eq!(
        stale_tail(1_794_776_409_000, Some(1_794_786_316_000)),
        Some(1_794_786_316_000)
    );
    assert_eq!(stale_tail(1_000, None), None);
}

/// The idle-CPU contract: every queued event wakes the UI's poll, and a
/// backend with no events wakes nothing (no timer, no polling loop).
#[test]
fn every_queued_event_wakes_the_ui() {
    let (tx, rx) = channel();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let events = Events {
        tx,
        wake: Arc::new(Mutex::new(Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }) as WakeFn))),
    };
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    assert!(events.send(BackendEvent::Notice("a".into())));
    assert!(events.send(BackendEvent::MediaFailed { key: "k".into() }));
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        2,
        "one wake per queued event, nothing on a timer"
    );
    assert_eq!(rx.try_iter().count(), 2, "both events are queued for poll");

    // The UI went away: a send reports it instead of waking nobody forever.
    drop(rx);
    assert!(!events.send(BackendEvent::Notice("b".into())));
}

#[test]
fn a_reopened_same_room_is_not_torn_down() {
    // `request_chat` used to take the open slot, see the same room and return,
    // dropping the cancel sender: the live timeline then ended silently. The
    // decision is a peek now, so the slot (and its sender) stays.
    assert!(keeps_open_timeline("!room:x", None, "!room:x", None));
    assert!(!keeps_open_timeline("!room:x", None, "!room:y", None));
    assert!(!keeps_open_timeline(
        "!room:x",
        None,
        "!room:x",
        Some("$ev")
    ));
    assert!(!keeps_open_timeline(
        "!room:x",
        Some("$ev"),
        "!room:x",
        None
    ));
    assert!(keeps_open_timeline(
        "!room:x",
        Some("$ev"),
        "!room:x",
        Some("$ev")
    ));
}

/// A cache seeded by the old `dir=b` path has the right newest event in the
/// wrong order; the timestamp probe alone can never see it. The test looks
/// at the whole envelope, not just first-vs-last: one late event at the tail
/// must not look like a reversed cache.
#[test]
fn an_inverted_cache_envelope_is_stale() {
    assert!(cache_is_inverted(&[
        1_700_000_030_000,
        1_700_000_020_000,
        1_700_000_010_000
    ]));
    assert!(
        cache_is_inverted(&[
            1_700_000_040_000,
            1_700_000_030_000,
            1_700_000_010_000,
            1_700_000_020_000,
        ]),
        "a mostly descending envelope is still inverted even with one outlier"
    );
    assert!(!cache_is_inverted(&[
        1_700_000_010_000,
        1_700_000_030_000,
        1_700_000_060_000
    ]));
    assert!(!cache_is_inverted(&[1_700_000_030_000]));
    assert!(
        !cache_is_inverted(&[1_700_000_030_000, 1_700_000_030_000]),
        "equal timestamps in one page are not evidence of inversion"
    );
}

/// QA3 P2-3: a bridge-late event lands at the cache tail with an older
/// timestamp. An otherwise ascending cache must not be reported inverted —
/// that repair clears every room and reseeds from the newest page, which
/// cannot bring the late row back.
#[test]
fn one_old_tail_event_does_not_look_inverted() {
    // The user's shape: 17:36, 17:37 … then a replayed 17:36:30 tail event.
    let mut cache: Vec<i64> = (0..30).map(|k| 1_700_000_100_000 + k * 1_000).collect();
    cache.push(1_700_000_030_000); // older than every row above
    assert!(!cache_is_inverted(&cache));
    assert!(
        !cache_is_inverted(&[1_700_000_030_000, 1_700_000_010_000, 1_700_000_020_000]),
        "one out-of-order pair in an ascending cache is not inversion"
    );
}

/// A genuinely reversed chunk with a single outlier still repairs: the
/// majority of adjacent pairs must descend, so the old seed's defect is
/// still detected even if a sync appended one event at the tail.
#[test]
fn a_reversed_cache_with_a_tail_outlier_still_repairs() {
    let reversed: Vec<i64> = (0..30)
        .rev()
        .map(|k| 1_700_000_000_000 + k * 1_000)
        .collect();
    assert!(cache_is_inverted(&reversed));
    let mut with_tail = reversed;
    with_tail.push(1_700_000_050_000); // newest event at the tail
    assert!(cache_is_inverted(&with_tail));
}

fn reply_input_event(id: &str, target: &str, resolved: Option<(&str, &str)>) -> EventInput {
    EventInput {
        event_id: id.into(),
        sender_id: "@mel:beeper.com".into(),
        sender_name: Some("Mel".into()),
        avatar: None,
        own: false,
        timestamp_ms: 1_700_000_000_000,
        kind: Kind::Message {
            content: serde_json::json!({"msgtype": "m.text", "body": "answer"}),
            edited: false,
        },
        send_state: SendState::Sent,
        read_by_others: false,
        reactions: Vec::new(),
        reply: Some(ReplyInput {
            sender: resolved.map(|(who, _)| who.to_owned()),
            excerpt: resolved.map(|(_, body)| body.to_owned()),
            event_id: Some(target.into()),
        }),
    }
}

#[test]
fn only_unresolved_replies_are_asked_for_once() {
    let ctx = MapContext::new("@me:beeper.com", Network::WhatsApp);
    let (window, _) = TimelineWindow::from_inputs(
        ctx,
        vec![
            reply_input_event("$reply", "$target", None),
            // Already resolved: the quote has a sender and a body.
            reply_input_event("$done", "$target", Some(("Mel", "the quoted line"))),
            // A pending local echo is keyed by its transaction id, which is
            // not an event id the timeline can look up.
            reply_input_event("~!txn", "$target", None),
        ],
    );
    let candidates = reply_ids_needing_details(window.msgs());
    assert_eq!(candidates, ["$reply"]);
    let mut retries = ReplyRetries::new();
    let now = Instant::now();
    assert_eq!(
        retries.due(now, candidates.iter().map(String::as_str)),
        ["$reply"]
    );
    assert!(
        retries
            .due(now, candidates.iter().map(String::as_str))
            .is_empty(),
        "one request per row while the first is in flight"
    );
}

/// QA3 P3-5: a transient `/event` failure used to leave the row in
/// `attempted` forever, so the quote showed "…" for the session. The retry
/// is bounded: a row is asked again after a 30 s backoff, then 60 s, and
/// never after three attempts.
#[test]
fn a_failed_reply_detail_is_retried_with_backoff_and_a_cap() {
    let t0 = Instant::now();
    let mut retries = ReplyRetries::new();
    assert_eq!(retries.due(t0, ["$reply"]), ["$reply"], "first ask");
    assert!(
        retries.due(t0, ["$reply"]).is_empty(),
        "the request is in flight, not re-asked on every row render"
    );
    assert!(
        retries
            .due(t0 + Duration::from_secs(29), ["$reply"])
            .is_empty()
    );
    assert_eq!(
        retries.due(t0 + Duration::from_secs(30), ["$reply"]),
        ["$reply"],
        "the first retry waits 30 s"
    );
    assert!(
        retries
            .due(t0 + Duration::from_secs(31), ["$reply"])
            .is_empty(),
        "the next window is wider"
    );
    assert_eq!(
        retries.due(t0 + Duration::from_secs(90), ["$reply"]),
        ["$reply"],
        "the second retry waits 60 s"
    );
    assert!(
        retries
            .due(t0 + Duration::from_secs(3_600), ["$reply"])
            .is_empty(),
        "three attempts is the cap"
    );
}

/// A quote that resolved (or a row that left the window) is forgotten, so
/// the retry table cannot grow or re-ask a settled row.
#[test]
fn a_resolved_reply_is_forgotten() {
    let t0 = Instant::now();
    let mut retries = ReplyRetries::new();
    assert_eq!(retries.due(t0, ["$reply"]), ["$reply"]);
    // The next render has no unresolved row: the quote resolved.
    assert!(
        retries
            .due(t0 + Duration::from_secs(31), std::iter::empty())
            .is_empty()
    );
    assert!(retries.rows.is_empty(), "the attempt is dropped");
    // If the same row were ever unresolved again, it starts a new budget.
    assert_eq!(
        retries.due(t0 + Duration::from_secs(31), ["$reply"]),
        ["$reply"]
    );
}

#[test]
fn due_rows_are_deduped_and_ordered() {
    let t0 = Instant::now();
    let mut retries = ReplyRetries::new();
    assert_eq!(retries.due(t0, ["$b", "$a", "$b"]), ["$a", "$b"]);
}

/// The live defect: a reply whose quoted event is older than the loaded
/// page carried only the target's event id, so the UI drew "…" forever.
/// The adapter now asks `fetch_details_for_event` (one read-only GET) and
/// the timeline's follow-up diff fills the sender and the body in.
#[tokio::test]
async fn a_reply_quote_resolves_its_sender_and_body() {
    use matrix_sdk::config::SyncSettings;
    use matrix_sdk::ruma::{event_id, room_id as rid, user_id};
    use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_room_state_encryption().plain().mount().await;

    let room_id = rid!("!reply-quote:example.org");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@mel:example.org"));
    // The room is known, but its event cache is empty (the first open).
    server
        .mock_sync()
        .ok(|response| {
            response.add_joined_room(JoinedRoomBuilder::new(room_id));
        })
        .mount()
        .await;
    client
        .sync_once(SyncSettings::default())
        .await
        .expect("sync");
    client.event_cache().subscribe().expect("subscribe");
    let room = client.get_room(room_id).expect("room");

    // The newest page holds the reply only: the quoted message is older
    // than the page, exactly the live case where model B's quote was "…".
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory
                .text_msg("answer")
                .event_id(event_id!("$reply"))
                .reply_to(event_id!("$target"))
                .server_ts(1_700_000_020_000),
        ]))
        .mount()
        .await;
    // The quoted event is fetched by id when the reply asks for details.
    server
        .mock_room_event()
        .match_event_id()
        .ok(factory
            .text_msg("the quoted line")
            .event_id(event_id!("$target"))
            .server_ts(1_700_000_010_000)
            .into_event())
        .mount()
        .await;

    assert!(
        booplet_core::eventcache::seed_from_history(&client, &room)
            .await
            .expect("seed"),
        "the empty cache is seeded"
    );

    let timeline = open_timeline(&room, None).await.expect("timeline");
    let (mut items, mut stream) = timeline.subscribe().await;
    let mut ctx = MapContext::new("@me:example.org", Network::WhatsApp);
    ctx.names.insert("@mel:example.org".into(), "Mel".into());
    let inputs: Vec<_> = items.iter().map(|item| decode_item(item, &ctx)).collect();
    let (mut window, rows) = TimelineWindow::from_inputs(ctx.clone(), inputs);
    let reply = rows.iter().find(|row| row.id == "$reply").expect("row");
    assert_eq!(
        reply.reply.as_ref().map(|reply| reply.excerpt.as_str()),
        Some("…"),
        "a lazy reply starts with the placeholder"
    );

    assert_eq!(
        reply_ids_needing_details(window.msgs()),
        ["$reply"],
        "only the unresolved live reply is a candidate"
    );
    let mut retries = ReplyRetries::new();
    ask_for_reply_details(&timeline, window.msgs(), &mut retries);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(diffs)) = tokio::time::timeout_at(deadline, stream.next()).await else {
            break;
        };
        for diff in diffs {
            apply_source(&mut window, &mut items, diff, &ctx, &mut Vec::new());
        }
        let resolved = window
            .msgs()
            .find(|row| row.id == "$reply")
            .and_then(|row| row.reply.as_ref())
            .map(|reply| (reply.sender.clone(), reply.excerpt.clone()));
        if resolved
            .as_ref()
            .is_some_and(|(who, body)| who == "Mel" && body == "the quoted line")
        {
            return;
        }
    }
    panic!("the reply quote never resolved its sender and body");
}

/// booplet-wm1: an empty event cache plus a slow `/messages` page must not
/// hold the first paint. The adapter publishes the (empty) page it has at
/// once, then seeds and back-paginates in the background.
#[tokio::test]
async fn a_slow_history_page_does_not_delay_the_first_paint() {
    use matrix_sdk::config::SyncSettings;
    use matrix_sdk::ruma::{event_id, room_id as rid, user_id};
    use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_room_state_encryption().plain().mount().await;

    let room_id = rid!("!slow-history:example.org");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@mel:example.org"));
    server
        .mock_sync()
        .ok(|response| {
            response.add_joined_room(JoinedRoomBuilder::new(room_id));
        })
        .mount()
        .await;
    client
        .sync_once(SyncSettings::default())
        .await
        .expect("sync");
    client.event_cache().subscribe().expect("subscribe");

    // One history page, deliberately slower than a comfortable first paint.
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default()
            .events(vec![
                factory
                    .text_msg("cached later")
                    .event_id(event_id!("$slow"))
                    .server_ts(1_700_000_020_000),
            ])
            .end_token("older-than-slow")
            .with_delay(std::time::Duration::from_millis(1_200)))
        .mount()
        .await;

    let (tx, rx) = channel();
    let events = Events {
        tx,
        wake: Arc::new(Mutex::new(None)),
    };
    let (open, members) = (
        Arc::new(Mutex::new(None)),
        Arc::new(Mutex::new((String::new(), Vec::new()))),
    );
    let generation = Arc::new(AtomicU64::new(1));
    let ticket = BuildTicket {
        generation: generation.clone(),
        build: 1,
    };
    let started = Instant::now();
    let task = tokio::spawn(run_timeline(
        client.clone(),
        room_id.to_string(),
        MapContext::new("@me:example.org", Network::WhatsApp),
        events,
        RoomSlots { open, members },
        ticket,
        None,
    ));

    // The first reset must land while `/messages` is still in flight. Poll
    // the std channel (the backend's UI seam) rather than awaiting it.
    let first = 'reset: loop {
        while let Ok(event) = rx.try_recv() {
            if let BackendEvent::TimelineReset { rows, .. } = event {
                break 'reset rows;
            }
        }
        assert!(
            started.elapsed() < std::time::Duration::from_millis(600),
            "no first page within 600 ms; the slow history fetch blocked it"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    assert!(
        first.is_empty(),
        "the placeholder page carries what the cache had (nothing)"
    );

    // ... and the delayed page still arrives, as a background prepend.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    let mut arrived = false;
    while !arrived && tokio::time::Instant::now() < deadline {
        while let Ok(event) = rx.try_recv() {
            match event {
                BackendEvent::TimelineChanges { changes, .. } => {
                    arrived = changes.iter().any(|change| match change {
                        TimelineChange::Insert { rows, .. } | TimelineChange::Replace(rows) => {
                            rows.iter().any(|row| row.id == "$slow")
                        }
                        _ => false,
                    });
                }
                BackendEvent::TimelineReset { rows, .. } => {
                    arrived = rows.iter().any(|row| row.id == "$slow");
                }
                _ => {}
            }
        }
        if !arrived {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    task.abort();
    assert!(arrived, "the slow history page never reached the UI");
}
