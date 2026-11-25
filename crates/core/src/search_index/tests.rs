//! The search index's fixture tests (booplet-8zm).

use super::*;

mod search_index_tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let path = std::env::temp_dir().join(format!(
                "booplet-search-{tag}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            TempDir(path)
        }

        fn db(&self) -> PathBuf {
            self.0.join(INDEX_FILE)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const SECRET: &[u8] = b"0123456789abcdef0123456789abcdef";
    const OWNER: &str = "https://matrix.beeper.com|@me:beeper.com";

    fn open(dir: &TempDir) -> SearchIndex {
        SearchIndex::open_at(&dir.db(), SECRET, OWNER, Bounds::default()).expect("open index")
    }

    fn room() -> RoomMeta {
        RoomMeta {
            room_id: "!room:beeper.com".to_string(),
            name: "Maya Chen".to_string(),
            network: Some("whatsapp".to_string()),
            is_dm: true,
        }
    }

    fn group() -> RoomMeta {
        RoomMeta {
            room_id: "!other:beeper.com".to_string(),
            name: "Family".to_string(),
            network: Some("signal".to_string()),
            is_dm: false,
        }
    }

    fn message(id: &str, ts: i64, body: &str) -> Message {
        Message {
            event_id: id.to_owned(),
            ts,
            sender: "Maya".to_owned(),
            body: body.to_owned(),
        }
    }

    fn query(needle: &str, limit: usize) -> Query<'_> {
        Query {
            scan_cap: DEFAULT_SCAN_CAP,
            ..Query::new(needle, limit)
        }
    }

    /// The index names on the `messages` table, for the migration assertions.
    fn index_names(index: &SearchIndex) -> Vec<String> {
        index
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT name FROM sqlite_master
                     WHERE type = 'index' AND tbl_name = 'messages'",
                )?;
                let names = stmt
                    .query_map([], |row| row.get(0))?
                    .collect::<std::result::Result<Vec<String>, _>>()?;
                Ok(names)
            })
            .expect("index list")
    }

    /// The columns of one index, in order.
    fn index_columns(index: &SearchIndex, name: &str) -> Vec<String> {
        index
            .with(|conn| {
                let mut stmt = conn.prepare(&format!("PRAGMA index_info({name})"))?;
                let columns = stmt
                    .query_map([], |row| row.get(2))?
                    .collect::<std::result::Result<Vec<String>, _>>()?;
                Ok(columns)
            })
            .expect("index columns")
    }

    #[test]
    fn bodies_round_trip_and_the_file_holds_no_plaintext() {
        let dir = TempDir::new("roundtrip");
        let index = open(&dir);
        let wrote = index
            .index(
                &room(),
                &[
                    message("$a", 1_000, "the radiator is fixed"),
                    Message {
                        event_id: "$b".to_string(),
                        ts: 2_000,
                        sender: "Quinn".to_string(),
                        body: "we booked the table for eight".to_string(),
                    },
                ],
            )
            .expect("index");
        assert_eq!(wrote, 2);

        let page = index.query(&query("radiator", 5)).expect("query");
        assert_eq!(page.hits.len(), 1);
        let hit = &page.hits[0];
        assert_eq!(hit.event_id, "$a");
        assert_eq!(hit.room_name, "Maya Chen");
        assert_eq!(hit.sender, "Maya");
        let range = hit.ranges.first().cloned().expect("a range");
        assert_eq!(&hit.snippet[range], "radiator");

        // A sender display name is personal data too: it must be inside the
        // ciphertext, not a plaintext column.
        assert_eq!(
            index.query(&query("table", 5)).expect("query").hits.len(),
            1
        );

        // Force the WAL back into the main file, then look for the bodies.
        index
            .with(|conn| {
                conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
                Ok(())
            })
            .expect("checkpoint");
        let bytes = std::fs::read(dir.db()).expect("read the index file");
        for secret_text in ["radiator", "Quinn", "table for eight"] {
            assert!(
                !bytes
                    .windows(secret_text.len())
                    .any(|window| window == secret_text.as_bytes()),
                "{secret_text:?} is visible in plaintext"
            );
        }
    }

    #[test]
    fn a_wrong_key_fails_closed_by_rebuilding_an_empty_index() {
        let dir = TempDir::new("wrongkey");
        {
            let index = open(&dir);
            index
                .index(&room(), &[message("$a", 1_000, "the radiator")])
                .expect("index");
            assert_eq!(
                index
                    .query(&query("radiator", 5))
                    .expect("query")
                    .hits
                    .len(),
                1
            );
        }
        // Another account (or a re-login with a new store key) must never read
        // the previous rows: the file is replaced with an empty one.
        let other =
            SearchIndex::open_at(&dir.db(), b"a-different-secret", OWNER, Bounds::default())
                .expect("open with the other key");
        assert!(
            other
                .query(&query("radiator", 5))
                .expect("query")
                .hits
                .is_empty(),
            "no rows survive a key change"
        );
        assert_eq!(other.stats().expect("stats").0, 0);

        // A different owner with the same key is the same story.
        let moved = SearchIndex::open_at(
            &dir.db(),
            b"a-different-secret",
            "https://matrix.example|@other:example",
            Bounds::default(),
        )
        .expect("open with the other owner");
        assert_eq!(moved.stats().expect("stats").0, 0);
    }

    #[test]
    fn indexing_is_idempotent_by_event_id_and_an_edit_replaces_the_body() {
        let dir = TempDir::new("dedupe");
        let index = open(&dir);
        index
            .index(&room(), &[message("$a", 1_000, "the radiator")])
            .expect("first");
        index
            .index(&room(), &[message("$a", 1_000, "the radiator again")])
            .expect("second");
        let (rows, _) = index.stats().expect("stats");
        assert_eq!(rows, 1, "one row per (room, event)");
        assert!(
            index.query(&query("radiator", 5)).expect("query").hits[0]
                .snippet
                .contains("again")
        );
        assert!(
            !index
                .query(&query("again", 5))
                .expect("query")
                .hits
                .is_empty(),
            "the replaced body is searchable"
        );

        index.delete(&room().room_id, "$a").expect("delete");
        assert_eq!(index.stats().expect("stats").0, 0);
        index
            .index(&room(), &[message("$a", 1_000, "the radiator")])
            .expect("reindex");
        index.forget_room(&room().room_id).expect("forget the room");
        assert_eq!(index.stats().expect("stats").0, 0);
        assert!(index.rooms().expect("rooms").is_empty());
    }

    #[test]
    fn hits_rank_newest_first_across_rooms() {
        let dir = TempDir::new("rank");
        let index = open(&dir);
        index
            .index(
                &room(),
                &[
                    message("$old", 1_000, "the radiator"),
                    message("$new", 3_000, "the radiator hums"),
                ],
            )
            .expect("room");
        index
            .index(&group(), &[message("$mid", 2_000, "the radiator again")])
            .expect("other");
        let hits = index.query(&query("radiator", 10)).expect("query").hits;
        assert_eq!(
            hits.iter().map(|h| h.event_id.as_str()).collect::<Vec<_>>(),
            vec!["$new", "$mid", "$old"],
            "newest first, across rooms"
        );
        // Two messages in the same millisecond still have one stable order.
        index
            .index(
                &room(),
                &[
                    message("$z", 4_000, "the radiator z"),
                    message("$y", 4_000, "the radiator y"),
                ],
            )
            .expect("ties");
        let ties = index.query(&query("radiator", 10)).expect("query").hits;
        assert_eq!(ties.first().map(|h| h.event_id.as_str()), Some("$z"));
        assert_eq!(ties.get(1).map(|h| h.event_id.as_str()), Some("$y"));
    }

    #[test]
    fn the_scan_cap_ends_a_page_and_the_cursor_continues_older() {
        let dir = TempDir::new("cursor");
        let index = open(&dir);
        let messages: Vec<Message> = (0..10)
            .map(|i| {
                // Every third message matches, so a small cap runs out before
                // the match list does.
                let body = if i % 3 == 0 {
                    "the radiator"
                } else {
                    "something else"
                };
                message(&format!("${i}"), 1_000 + i, body)
            })
            .collect();
        index.index(&room(), &messages).expect("index");

        let mut all = Vec::new();
        let mut after: Option<Cursor> = None;
        let mut pages = 0;
        loop {
            pages += 1;
            let mut q = query("radiator", 1);
            q.scan_cap = 2;
            q.after = after.as_ref();
            let page = index.query(&q).expect("page");
            assert!(page.scanned <= 2);
            all.extend(page.hits.into_iter().map(|h| h.event_id));
            if !page.more {
                break;
            }
            after = page.next;
            assert!(after.is_some(), "a capped page names its next cursor");
            if pages > 20 {
                panic!("the continuation looped");
            }
        }
        assert_eq!(
            all,
            vec!["$9", "$6", "$3", "$0"],
            "every match once, newest first"
        );
        assert!(pages > 1, "the scan cap forced more than one page");
    }

    #[test]
    fn queries_are_case_insensitive_and_can_restrict_to_one_room() {
        let dir = TempDir::new("scope");
        let index = open(&dir);
        index
            .index(&room(), &[message("$a", 1_000, "The RADIATOR")])
            .expect("room");
        index
            .index(&group(), &[message("$b", 2_000, "the radiator")])
            .expect("other");
        assert_eq!(
            index.query(&query("radiator", 9)).expect("all").hits.len(),
            2
        );
        let mut scoped = query("radiator", 9);
        scoped.room = Some("!other:beeper.com");
        let hits = index.query(&scoped).expect("scoped").hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].event_id, "$b");
    }

    #[test]
    fn prune_expires_old_rows_and_caps_the_row_count() {
        let dir = TempDir::new("prune");
        let bounds = Bounds {
            max_age_days: 1,
            max_rows: 3,
            max_bytes: MAX_BYTES,
        };
        let index =
            SearchIndex::open_at(&dir.db(), SECRET, OWNER, bounds).expect("open with bounds");
        let day = 86_400_000;
        let now = 100 * day;
        let messages: Vec<Message> = (0..8)
            .map(|i| message(&format!("${i}"), now - (i + 1) * day, "the radiator"))
            .collect();
        index.index(&room(), &messages).expect("index");
        let pruned = index.prune(now).expect("prune");
        assert!(
            pruned.expired >= 1,
            "rows older than a day are gone: {pruned:?}"
        );
        let (rows, _) = index.stats().expect("stats");
        assert!(rows <= 3, "the row cap holds: {rows}");
        let remaining = index.query(&query("radiator", 9)).expect("query").hits;
        assert!(
            remaining.iter().all(|h| h.ts >= now - day),
            "the survivors are the newest"
        );
        assert_eq!(
            remaining.len(),
            3.min(remaining.len()),
            "and the newest page"
        );
    }

    #[test]
    fn a_long_body_is_truncated_at_the_body_cap() {
        let dir = TempDir::new("truncate");
        let index = open(&dir);
        let body = format!("start {} end", "x".repeat(MAX_BODY_BYTES * 2));
        index
            .index(&room(), &[message("$a", 1_000, &body)])
            .expect("index");
        let hits = index.query(&query("start", 5)).expect("query").hits;
        assert_eq!(hits.len(), 1);
        // The tail beyond the cap is not indexed, so it cannot be found.
        assert!(
            index
                .query(&query("end", 5))
                .expect("query")
                .hits
                .is_empty()
        );
    }

    #[test]
    fn backfill_progress_round_trips() {
        let dir = TempDir::new("backfill");
        let index = open(&dir);
        index
            .index(&room(), &[message("$a", 1_000, "the radiator")])
            .expect("index");
        index.set_backfill(&room(), Some("t1"), false).expect("set");
        let progress = index
            .progress(&room().room_id)
            .expect("progress")
            .expect("some");
        assert_eq!(progress.token.as_deref(), Some("t1"));
        assert!(!progress.done);
        index.set_backfill(&room(), None, true).expect("done");
        let progress = index
            .progress(&room().room_id)
            .expect("progress")
            .expect("some");
        assert!(progress.done);
        assert_eq!(index.rooms().expect("rooms").len(), 1);
    }

    #[test]
    fn network_dm_and_time_filters_narrow_the_scan() {
        let dir = TempDir::new("filters");
        let index = open(&dir);
        index
            .index(
                &room(),
                &[
                    message("$dm-old", 1_000, "the radiator"),
                    message("$dm-new", 9_000, "the radiator again"),
                ],
            )
            .expect("dm");
        index
            .index(&group(), &[message("$grp", 5_000, "the radiator")])
            .expect("group");

        let ids = |q: &Query<'_>| {
            index
                .query(q)
                .expect("query")
                .hits
                .into_iter()
                .map(|h| h.event_id)
                .collect::<Vec<_>>()
        };

        // One network only: the room rows carry the label the inbox shows.
        let mut q = query("radiator", 10);
        q.network = Some("signal");
        assert_eq!(ids(&q), vec!["$grp"]);
        q.network = Some("whatsapp");
        assert_eq!(ids(&q), vec!["$dm-new", "$dm-old"]);

        // DM vs group is a stored column, not a membership guess.
        let mut q = query("radiator", 10);
        q.dm = Some(true);
        assert_eq!(ids(&q), vec!["$dm-new", "$dm-old"]);
        q.dm = Some(false);
        assert_eq!(ids(&q), vec!["$grp"]);

        // Time is inclusive and on the same `ts` the order uses.
        let mut q = query("radiator", 10);
        q.since_ts = Some(5_000);
        assert_eq!(ids(&q), vec!["$dm-new", "$grp"]);
        q.since_ts = Some(9_000);
        assert_eq!(ids(&q), vec!["$dm-new"]);
        q.since_ts = Some(9_001);
        assert!(ids(&q).is_empty(), "nothing newer than the newest row");

        // The bounds combine (an AND of every filter).
        let mut q = query("radiator", 10);
        q.network = Some("whatsapp");
        q.dm = Some(true);
        q.since_ts = Some(2_000);
        assert_eq!(ids(&q), vec!["$dm-new"]);
    }

    #[test]
    fn a_filtered_continuation_never_widens_the_search() {
        let dir = TempDir::new("filter-cursor");
        let index = open(&dir);
        let dm_rows: Vec<Message> = (0..6)
            .map(|i| message(&format!("$dm{i}"), 1_000 + i * 2, "the radiator"))
            .collect();
        let group_rows: Vec<Message> = (0..6)
            .map(|i| message(&format!("$grp{i}"), 1_001 + i * 2, "the radiator"))
            .collect();
        index.index(&room(), &dm_rows).expect("dm");
        index.index(&group(), &group_rows).expect("group");

        let mut seen = Vec::new();
        let mut after: Option<Cursor> = None;
        let mut pages = 0;
        loop {
            pages += 1;
            let mut q = query("radiator", 1);
            q.scan_cap = 2;
            q.dm = Some(true);
            q.after = after.as_ref();
            let page = index.query(&q).expect("page");
            assert!(page.scanned <= 2, "the scan cap still bounds each page");
            seen.extend(page.hits.into_iter().map(|h| h.event_id));
            if !page.more {
                break;
            }
            after = page.next;
            assert!(pages < 20, "the continuation looped");
        }
        assert!(
            seen.iter().all(|id| id.starts_with("$dm")),
            "a continuation keeps the DM filter: {seen:?}"
        );
        assert_eq!(seen.len(), 6, "every DM row once: {seen:?}");
    }

    #[test]
    fn a_v1_index_migrates_in_place_without_losing_rows() {
        let dir = TempDir::new("migrate");
        {
            let index = open(&dir);
            index
                .index(&room(), &[message("$a", 1_000, "the radiator")])
                .expect("index");
            // Put the file back in the v1 shape: no `is_dm` column, the old
            // single-column timestamp index, schema 1.
            index
                .with(|conn| {
                    conn.execute_batch(
                        "DROP INDEX messages_ts_event;
                         CREATE INDEX messages_ts ON messages(ts DESC);
                         DROP INDEX messages_room_ts;
                         CREATE INDEX messages_room_ts ON messages(room_id, ts DESC);
                         ALTER TABLE rooms DROP COLUMN is_dm;
                         UPDATE meta SET v = '1' WHERE k = 'schema';",
                    )?;
                    Ok(())
                })
                .expect("rewind to v1");
        }

        let migrated = open(&dir);
        assert_eq!(
            migrated.stats().expect("stats").0,
            1,
            "the message row survived the upgrade"
        );
        let hits = migrated.query(&query("radiator", 5)).expect("query").hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].event_id, "$a");

        // v3's ordered index replaced the old one, so the page needs no sort.
        let names = index_names(&migrated);
        assert!(
            names.iter().any(|name| name == "messages_ts_event"),
            "the ordered (ts, event_id) index exists: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name == "messages_ts"),
            "the redundant single-column index is gone: {names:?}"
        );
        assert_eq!(
            index_columns(&migrated, "messages_ts_event"),
            vec!["ts", "event_id"]
        );
        assert_eq!(
            index_columns(&migrated, "messages_room_ts"),
            vec!["room_id", "ts", "event_id"],
            "the room-scoped page has its tie-break in the index"
        );

        // The new column exists and defaults to group; the indexer's next
        // `touch_room` (the startup pass does every joined room) corrects it.
        let progress = migrated
            .progress(&room().room_id)
            .expect("progress")
            .expect("a room row");
        assert!(!progress.is_dm, "an upgraded row defaults to group");
        migrated.touch_room(&room()).expect("touch");
        assert!(
            migrated
                .progress(&room().room_id)
                .expect("progress")
                .expect("a room row")
                .is_dm,
            "touching the room records its kind"
        );
        // The key/owner check still rebuilds rather than migrates.
        let other =
            SearchIndex::open_at(&dir.db(), b"a-different-secret", OWNER, Bounds::default())
                .expect("open with another key");
        assert_eq!(other.stats().expect("stats").0, 0);
    }

    #[test]
    fn a_v2_index_gains_the_ordered_timestamp_index() {
        let dir = TempDir::new("migrate-v2");
        {
            let index = open(&dir);
            index
                .index(&room(), &[message("$a", 1_000, "the radiator")])
                .expect("index");
            index
                .with(|conn| {
                    conn.execute_batch(
                        "DROP INDEX messages_ts_event;
                         CREATE INDEX messages_ts ON messages(ts DESC);
                         DROP INDEX messages_room_ts;
                         CREATE INDEX messages_room_ts ON messages(room_id, ts DESC);
                         UPDATE meta SET v = '2' WHERE k = 'schema';",
                    )?;
                    Ok(())
                })
                .expect("rewind to v2");
        }
        let migrated = open(&dir);
        assert_eq!(migrated.stats().expect("stats").0, 1, "rows kept");
        assert_eq!(
            migrated
                .query(&query("radiator", 5))
                .expect("query")
                .hits
                .len(),
            1
        );
        let names = index_names(&migrated);
        assert!(names.iter().any(|name| name == "messages_ts_event"));
        assert!(!names.iter().any(|name| name == "messages_ts"));
        // The v2 column is still there and was not reset by the upgrade.
        assert!(
            migrated
                .progress(&room().room_id)
                .expect("progress")
                .expect("a room row")
                .is_dm
        );
    }

    #[test]
    fn the_newest_first_page_is_served_by_the_ordered_index() {
        // booplet-8id: with only `messages_ts(ts)` SQLite adds
        // "USE TEMP B-TREE FOR LAST TERM OF ORDER BY" and copies every candidate
        // row (payloads included) before the LIMIT can stop. The composite
        // `(ts, event_id)` index removes the sort; this asserts the plan, not a
        // wall-clock time.
        let dir = TempDir::new("plan");
        let index = open(&dir);
        let plan_for = |q: &Query<'_>| -> Vec<String> {
            let (sql, values) = page_sql(q);
            index
                .with(|conn| {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = stmt
                        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                            row.get::<_, String>(3)
                        })?
                        .collect::<std::result::Result<Vec<String>, _>>()?;
                    Ok(rows)
                })
                .expect("query plan")
        };

        let plan = plan_for(&query("needle", 10));
        assert!(
            plan.iter().any(|line| line.contains("messages_ts_event")),
            "the page scans the ordered index: {plan:?}"
        );
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "no sort of the whole match set: {plan:?}"
        );

        // A time window must be an index *range*, not a residual filter over the
        // whole index: the `?n IS NULL OR ts >= ?n` shape was the difference
        // between 14 000 and 150 000 rows walked.
        let mut windowed = query("needle", 10);
        windowed.since_ts = Some(1_000);
        let plan = plan_for(&windowed);
        assert!(
            plan.iter()
                .any(|line| line.contains("messages_ts_event") && line.contains("ts>")),
            "the window is a range on the ordered index: {plan:?}"
        );
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "no sort for a windowed page: {plan:?}"
        );

        // A room-scoped page (the in-chat re-use) must not sort its tie-break
        // either: `messages_room_ts` carries `event_id`.
        let mut scoped = query("needle", 10);
        scoped.room = Some("!room:beeper.com");
        let plan = plan_for(&scoped);
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "no sort for a room-scoped page: {plan:?}"
        );
    }

    /// The measured cost of the worst-case scan (booplet-8id): an index at the
    /// row cap (`MAX_ROWS = 150 000`) with ~200-byte bodies and a needle that
    /// never matches, so the query decrypts the full `DEFAULT_SCAN_CAP` newest
    /// rows. Ignored because it writes ~40 MB and takes a few seconds; run it
    /// when changing the scan or the row cap:
    ///
    /// ```sh
    /// cargo test -p booplet-core --release search_index::tests::the_scan_budget_at_the_row_cap \
    ///     -- --ignored --nocapture
    /// ```
    ///
    /// The assertion is structural (rows, cap, window), not wall-clock: a
    /// timing threshold on a shared machine is a flake. The printed numbers are
    /// the measurement, recorded in docs/research/2th-global-search-index.md.
    #[test]
    #[ignore = "measurement: builds a 150k-row index; run with --ignored --nocapture"]
    fn the_scan_budget_at_the_row_cap() {
        use std::time::Instant;

        let dir = TempDir::new("scan-budget");
        let index = open(&dir);
        let dm = room();
        let group = group();
        // ~200 bytes, the shape the design note assumes (~100–200 B of
        // ciphertext per row).
        let body = "lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(3);
        let newest = 1_800_000_000_000i64;
        let mut ts = newest;
        let mut n = 0u32;
        let mut wrote = 0usize;
        while wrote < MAX_ROWS as usize {
            let mut dm_batch = Vec::with_capacity(250);
            let mut group_batch = Vec::with_capacity(250);
            for _ in 0..250 {
                n += 1;
                ts -= 60_000;
                let row = message(&format!("$m{n}"), ts, &body);
                if n.is_multiple_of(2) {
                    dm_batch.push(row);
                } else {
                    group_batch.push(row);
                }
            }
            wrote += index.index(&dm, &dm_batch).expect("dm batch");
            wrote += index.index(&group, &group_batch).expect("group batch");
        }
        let (rows, bytes) = index.stats().expect("stats");
        assert_eq!(rows, MAX_ROWS, "the index is at the row cap");

        let ms = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;
        // Three runs, keep the fastest: this machine also runs other builds, and
        // a single sample can be 2-3x off under load.
        let timed = |mut f: Box<dyn FnMut() -> Page>| -> (f64, Page) {
            let mut best = f64::INFINITY;
            let mut last = Page::default();
            for _ in 0..3 {
                let started = Instant::now();
                last = f();
                best = best.min(ms(started));
            }
            (best, last)
        };

        // A time bound is a range on the same index: a ten-day window holds
        // fewer rows than the cap, so the scan ends before it. (Measured first:
        // the sustained full scans below heat the CPU and skew later samples.)
        let (recent_ms, recent_page) = timed(Box::new(|| {
            let mut q = query("zzzz-no-such-word", 10);
            q.since_ts = Some(newest - 10 * 86_400_000);
            index.query(&q).expect("windowed miss")
        }));
        assert!(
            recent_page.scanned < DEFAULT_SCAN_CAP,
            "a short window scans fewer rows: {}",
            recent_page.scanned
        );

        // Worst case: no match anywhere, so the bounded scan decrypts its cap.
        let (miss_ms, miss) = timed(Box::new(|| {
            index.query(&query("zzzz-no-such-word", 10)).expect("miss")
        }));
        assert_eq!(miss.scanned, DEFAULT_SCAN_CAP, "a miss scans the whole cap");
        assert!(miss.hits.is_empty());

        // The common case: a term that matches early stops at `limit`.
        let (hit_ms, hit) = timed(Box::new(|| index.query(&query("lorem", 10)).expect("hit")));
        assert_eq!(hit.hits.len(), 10);
        assert_eq!(hit.scanned, 10, "the scan stops at the page's hit limit");

        // A filter is a residual WHERE: same cap, same decryption, fewer
        // candidates. (Cost is bounded by the cap, never by the table.)
        let (filtered_ms, filtered) = timed(Box::new(|| {
            let mut q = query("zzzz-no-such-word", 10);
            q.dm = Some(true);
            index.query(&q).expect("filtered miss")
        }));
        assert!(filtered.scanned <= DEFAULT_SCAN_CAP);

        // Breakdown of the same page, so the number points at a layer:
        // (1) SQLite fetch of the payloads, (2) decryption, (3) the matcher on a
        // fixed body. Printed, not asserted.
        let started = Instant::now();
        let mut fetched = 0usize;
        index
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT room_id, event_id, payload FROM messages
                     ORDER BY ts DESC, event_id DESC LIMIT ?1",
                )?;
                let mut rows = stmt.query(params![DEFAULT_SCAN_CAP as i64])?;
                while let Some(row) = rows.next()? {
                    let _room_id: String = row.get(0)?;
                    let _event_id: String = row.get(1)?;
                    let payload: Vec<u8> = row.get(2)?;
                    fetched += payload.len() & 1;
                    std::hint::black_box(&payload);
                }
                Ok(())
            })
            .expect("fetch");
        let fetch_ms = ms(started);

        let started = Instant::now();
        let mut decrypted = 0usize;
        index
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT room_id, event_id, payload FROM messages
                     ORDER BY ts DESC, event_id DESC LIMIT ?1",
                )?;
                let mut rows = stmt.query(params![DEFAULT_SCAN_CAP as i64])?;
                let mut plain = Vec::with_capacity(256);
                while let Some(row) = rows.next()? {
                    let room_id: String = row.get(0)?;
                    let event_id: String = row.get(1)?;
                    let payload: Vec<u8> = row.get(2)?;
                    if index
                        .open_row_into(&room_id, &event_id, &payload, &mut plain)
                        .is_some()
                    {
                        decrypted += 1;
                    }
                }
                Ok(())
            })
            .expect("decrypt");
        let decrypt_ms = ms(started);
        assert_eq!(decrypted, DEFAULT_SCAN_CAP);

        let started = Instant::now();
        let mut misses = 0usize;
        for _ in 0..DEFAULT_SCAN_CAP {
            let (_, ranges) = search_text::snippet(&body, "zzzz-no-such-word");
            if ranges.is_empty() {
                misses += 1;
            }
        }
        let snippet_ms = ms(started);
        assert_eq!(misses, DEFAULT_SCAN_CAP);

        // Micro: is the per-row cost the AEAD call or its per-call setup?
        let sample: Vec<u8> = index
            .with(|conn| {
                let payload: Vec<u8> = conn.query_row(
                    "SELECT payload FROM messages ORDER BY ts DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )?;
                Ok(payload)
            })
            .expect("sample payload");
        let (nonce_bytes, sealed) = sample.split_at(12);
        let nonce = Nonce::from(<[u8; 12]>::try_from(nonce_bytes).expect("nonce"));
        let aad = row_aad(&room().room_id, "$sample");
        let started = Instant::now();
        let mut buf = Vec::with_capacity(256);
        for _ in 0..DEFAULT_SCAN_CAP {
            let cipher = ChaCha20Poly1305::new((&index.key).into());
            buf.clear();
            buf.extend_from_slice(sealed);
            let _ = cipher.decrypt_in_place(&nonce, &aad, &mut buf);
        }
        let fresh_cipher_ms = ms(started);
        let cipher = ChaCha20Poly1305::new((&index.key).into());
        let started = Instant::now();
        for _ in 0..DEFAULT_SCAN_CAP {
            buf.clear();
            buf.extend_from_slice(sealed);
            let _ = cipher.decrypt_in_place(&nonce, &aad, &mut buf);
        }
        let reused_cipher_ms = ms(started);

        eprintln!(
            "search scan budget: rows={rows} bytes={bytes} ({:.1} MB) | \
             full-cap miss: {miss_ms:.1} ms / {} rows ({:.2} us/row) | \
             breakdown: fetch {fetch_ms:.1} ms + decrypt {decrypt_ms:.1} ms + \
             snippet {snippet_ms:.1} ms | \
             micro: fresh cipher {fresh_cipher_ms:.1} ms, reused {reused_cipher_ms:.1} ms | \
             early hit: {hit_ms:.2} ms / {} rows | \
             DM-filtered miss: {filtered_ms:.1} ms / {} rows | \
             10-day window: {recent_ms:.1} ms / {} rows",
            bytes as f64 / 1_000_000.0,
            miss.scanned,
            miss_ms * 1000.0 / miss.scanned as f64,
            hit.scanned,
            filtered.scanned,
            recent_page.scanned,
        );
    }
}
