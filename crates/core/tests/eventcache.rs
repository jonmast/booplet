#![recursion_limit = "256"]
//! The two event-cache invariants every process that shares the store relies on:
//!
//! 1. a `/sync` that advances the persisted token also leaves its events in the
//!    event cache (so a `booplet` run can never hide an app's messages), and
//! 2. a room with an empty cache gets its pagination token up front, so opening
//!    it does not wait matrix-sdk's 3 s `prev_batch` timeout.

use std::time::Duration;

use booplet_core::eventcache;
use futures_util::StreamExt;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::ruma::{event_id, room_id, user_id};
use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::{TimelineBuilder, TimelineFocus, TimelineItem};

fn apply(
    items: &mut matrix_sdk_ui::eyeball_im::Vector<std::sync::Arc<TimelineItem>>,
    diff: matrix_sdk_ui::eyeball_im::VectorDiff<std::sync::Arc<TimelineItem>>,
) {
    use matrix_sdk_ui::eyeball_im::VectorDiff;
    match diff {
        VectorDiff::Append { values } => items.extend(values),
        VectorDiff::Clear => items.clear(),
        VectorDiff::PushFront { value } => items.insert(0, value),
        VectorDiff::PushBack { value } => items.push_back(value),
        VectorDiff::PopFront => {
            items.pop_front();
        }
        VectorDiff::PopBack => {
            items.pop_back();
        }
        VectorDiff::Insert { index, value } => items.insert(index, value),
        VectorDiff::Set { index, value } => {
            if index < items.len() {
                items.set(index, value);
            }
        }
        VectorDiff::Remove { index } => {
            if index < items.len() {
                items.remove(index);
            }
        }
        VectorDiff::Truncate { length } => items.truncate(length),
        VectorDiff::Reset { values } => *items = values,
    }
}

fn event_ids(
    items: &matrix_sdk_ui::eyeball_im::Vector<std::sync::Arc<TimelineItem>>,
) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| item.as_event()?.event_id().map(ToString::to_string))
        .collect()
}

/// A `booplet` diagnostic syncs and exits immediately. The next process (the app)
/// must still see the events the diagnostic pulled in, because they are in the
/// event cache the app's timelines read from.
#[tokio::test]
async fn sync_once_retaining_leaves_the_events_in_the_cache() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_room_state_encryption().plain().mount().await;

    let room_id = room_id!("!retain:example.org");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@alice:example.org"));
    let builder = JoinedRoomBuilder::new(room_id)
        .add_timeline_event(
            factory
                .text_msg("older")
                .event_id(event_id!("$older"))
                .server_ts(1_700_000_000_000u64)
                .into_raw_sync(),
        )
        .add_timeline_event(
            factory
                .text_msg("newest")
                .event_id(event_id!("$newest"))
                .server_ts(1_700_000_001_000u64)
                .into_raw_sync(),
        );
    server
        .mock_sync()
        .ok(|response| {
            response.add_joined_room(builder);
        })
        .mount()
        .await;

    // A `booplet` command: sync once, retain, exit.
    let response = eventcache::sync_once_retaining(&client, SyncSettings::default())
        .await
        .expect("retaining sync");
    assert_eq!(response.rooms.joined.len(), 1);

    let retention = eventcache::retain_events(&client, &response).await;
    assert_eq!(retention.rooms, 1, "{retention:?}");
    assert!(retention.complete(), "{retention:?}");

    // Nothing else runs: the events are already readable from the cache.
    let (cache, _handle) = client
        .event_cache()
        .room(room_id)
        .await
        .expect("room cache");
    let events = cache.events().await.expect("cached events");
    let ids: Vec<String> = events
        .iter()
        .filter_map(|event| event.event_id().map(ToString::to_string))
        .collect();
    assert!(ids.contains(&"$older".to_owned()), "ids={ids:?}");
    assert!(ids.contains(&"$newest".to_owned()), "ids={ids:?}");

    // ... and the app's next timeline (after a fresh start, no history fetch)
    // shows them.
    let room = client.get_room(room_id).expect("room");
    let timeline = TimelineBuilder::new(&room)
        .with_focus(TimelineFocus::Live {
            hide_threaded_events: false,
        })
        .build()
        .await
        .expect("timeline");
    let (items, _stream) = timeline.subscribe().await;
    let ids = event_ids(&items);
    assert!(
        ids.iter().any(|id| id == "$newest"),
        "the app's timeline must show the retained newest event, got {ids:?}"
    );
}

/// The empty-cache room (the 223 of 245 the app had): without a seeded token the
/// first back-pagination waits 3 s for a `prev_batch` that never comes. With the
/// seed it is one round-trip.
#[tokio::test]
async fn seed_pagination_makes_the_first_page_immediate() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_room_state_encryption().plain().mount().await;

    let room_id = room_id!("!seed:example.org");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@alice:example.org"));
    let builder = JoinedRoomBuilder::new(room_id)
        .add_timeline_event(factory.text_msg("hello").into_raw_sync());

    // A room known from a sync that did *not* retain anything (the state the
    // store was in for most rooms after the event cache was first subscribed).
    server
        .mock_sync()
        .ok(|response| {
            response.add_joined_room(builder);
        })
        .mount()
        .await;
    client
        .sync_once(SyncSettings::default())
        .await
        .expect("plain sync");
    client.event_cache().subscribe().expect("subscribe");
    let room = client.get_room(room_id).expect("room");
    let (cache, _handle) = client.event_cache().room(room_id).await.expect("cache");
    assert!(cache.events().await.expect("events").is_empty());

    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory
                .text_msg("newest")
                .event_id(event_id!("$newest"))
                .server_ts(1_700_000_010_000u64),
        ]))
        .mount()
        .await;

    let started = std::time::Instant::now();
    assert!(
        eventcache::seed_from_history(&client, &room)
            .await
            .expect("seed"),
        "an empty cache must be seeded"
    );
    let seeded = started.elapsed();

    let timeline = TimelineBuilder::new(&room)
        .with_focus(TimelineFocus::Live {
            hide_threaded_events: false,
        })
        .build()
        .await
        .expect("timeline");
    let (mut items, mut stream) = timeline.subscribe().await;
    let started = std::time::Instant::now();
    let hit_start = timeline.paginate_backwards(30).await.expect("pagination");
    let elapsed = started.elapsed();
    // The whole point: the cache now has the page without waiting 3 s.
    assert!(!cache.events().await.expect("events").is_empty());
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while items.is_empty() && tokio::time::Instant::now() < deadline {
        deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(diffs)) => {
                for diff in diffs {
                    apply(&mut items, diff);
                }
            }
            _ => break,
        }
    }
    assert!(!items.is_empty(), "the seeded page must reach the timeline");
    assert!(
        elapsed < Duration::from_secs(1),
        "the first page took {elapsed:?} (seeded in {seeded:?}); without the seed it waits 3 s for a prev_batch"
    );

    // The token is used up: a second seed must not do anything.
    assert!(
        !eventcache::seed_from_history(&client, &room)
            .await
            .expect("second seed"),
        "a room with cached events is not seeded again"
    );
}

/// `/messages?dir=b` returns its chunk **newest first**. Seeding feeds that
/// page straight into the event cache's room update, which expects a sync
/// timeline in chronological order, so the page must be reversed first. Without
/// the reversal a seeded room shows its newest page upside down: later
/// timestamps above earlier ones, and the true newest rows scrolled off the top
/// (the live "17:37 above 17:36 / newer messages missing" report).
#[tokio::test]
async fn seeded_history_keeps_the_server_page_in_chronological_order() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_room_state_encryption().plain().mount().await;

    let room_id = room_id!("!seed-order:example.org");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@alice:example.org"));
    let event = |body: &'static str, id, ts: u64| {
        let id: matrix_sdk::ruma::OwnedEventId = id;
        factory.text_msg(body).event_id(&id).server_ts(ts)
    };

    // A room the store knows about but whose event cache is still empty.
    let builder = JoinedRoomBuilder::new(room_id).add_timeline_event(
        event(
            "state only",
            event_id!("$state").to_owned(),
            1_700_000_000_000,
        )
        .into_raw_sync(),
    );
    server
        .mock_sync()
        .ok(|response| {
            response.add_joined_room(builder);
        })
        .mount()
        .await;
    client
        .sync_once(SyncSettings::default())
        .await
        .expect("plain sync");
    client.event_cache().subscribe().expect("subscribe");
    let room = client.get_room(room_id).expect("room");

    // `dir=b`: the newest event comes first in the chunk.
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            event("newest", event_id!("$newest").to_owned(), 1_700_000_030_000),
            event("middle", event_id!("$middle").to_owned(), 1_700_000_020_000),
            event("oldest", event_id!("$oldest").to_owned(), 1_700_000_010_000),
        ]))
        .mount()
        .await;

    assert!(
        eventcache::seed_from_history(&client, &room)
            .await
            .expect("seed"),
        "an empty cache must be seeded"
    );

    let (cache, _handle) = client.event_cache().room(room_id).await.expect("cache");
    let ids: Vec<String> = cache
        .events()
        .await
        .expect("cached events")
        .iter()
        .filter_map(|event| event.event_id().map(ToString::to_string))
        .collect();
    assert_eq!(
        ids,
        ["$oldest", "$middle", "$newest"],
        "a dir=b page is newest-first and must be reversed into the cache"
    );

    // The timeline the user sees must be ascending too.
    let timeline = TimelineBuilder::new(&room)
        .with_focus(TimelineFocus::Live {
            hide_threaded_events: false,
        })
        .build()
        .await
        .expect("timeline");
    let (items, _stream) = timeline.subscribe().await;
    assert_eq!(
        event_ids(&items),
        ["$oldest", "$middle", "$newest"],
        "a seeded timeline renders oldest-to-newest"
    );
}
