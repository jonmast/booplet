//! The long-running classic `/sync` loop (booplet-8zm).
//!
//! One sync-stream generation at a time, with restart/backoff. The token lives
//! in the matrix-sdk store, so a restart resumes incrementally; the first
//! response of every generation is catch-up and produces no arrivals.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use matrix_sdk::ruma::OwnedRoomId;
use tracing::{debug, warn};

use super::*;
use crate::util::now_ms;

impl ClassicRoomList {
    /// Long-running classic sync with restart/backoff. The token is persisted by
    /// matrix-sdk, so a restart resumes incrementally.
    pub async fn run<F>(mut self, mut emit: F)
    where
        F: FnMut(RoomListEvent) + Send,
    {
        // Subscribing the event cache is what makes this stream's events
        // durable: it retains them per room (~60 MB on a 245-room account) and
        // feeds every room's live timeline. The app subscribes before starting
        // this loop; doing it here too keeps any other caller of `run` correct.
        let _ = self.client.event_cache().subscribe();
        let mut backoff = Duration::from_secs(1);
        let mut first_batch = true;
        let mut last_warning: Option<Instant> = None;
        // Keys imported while the process runs: backup download or a forward
        // from another verified own device.
        let mut key_stream = self.client.encryption().room_keys_received_stream().await;

        loop {
            let settings = self.settings();
            // A stream generation starts with catch-up: everything in its first
            // response was sent while this process was not listening (cold
            // start, warm start after the app was closed, a reconnect after a
            // network drop or a server error), so it is not a new message and
            // must never notify. `arrivals_from` is the local time we went live;
            // a later response whose arrival is older than that is backlog the
            // server split across several responses.
            let mut baseline = true;
            let mut live_since_ms = 0;
            // Clone the client (Arc) so the stream's borrow does not block the
            // mutable row-list updates inside the loop.
            let client = self.client.clone();
            let mut stream = Box::pin(client.sync_stream(settings).await);
            let mut progressed = false;
            loop {
                // Room keys can arrive from the key backup or from another
                // verified own device (secret forwarding / m.room_key_request)
                // while /sync long-polls. Retry the affected UTD previews as
                // soon as they land instead of waiting for the next sync.
                let key_next = async {
                    match key_stream.as_mut() {
                        Some(keys) => keys.next().await,
                        None => {
                            futures_util::future::pending::<()>().await;
                            None
                        }
                    }
                };
                tokio::select! {
                    result = stream.next() => match result {
                        Some(Ok(response)) => {
                            progressed = true;
                            backoff = Duration::from_secs(1);
                            let outcome = self.handle_response(&response).await;
                            let catch_up = baseline;
                            if baseline {
                                baseline = false;
                                live_since_ms = now_ms();
                            }
                            if outcome.needs_reconcile {
                                let mut diffs = self.reconcile_store().await;
                                if !diffs.is_empty() {
                                    self.persist();
                                    emit(RoomListEvent::Diffs(std::mem::take(&mut diffs)));
                                }
                            }
                            if !outcome.diffs.is_empty() {
                                self.persist();
                                emit(RoomListEvent::Diffs(outcome.diffs));
                            }
                            if let Some(inventory) = outcome.inventory {
                                emit(RoomListEvent::Accounts(inventory));
                            }
                            // Arrivals last: the row each one names is already in
                            // the UI, so a click has somewhere to go.
                            let arrivals = live_arrivals(
                                outcome.arrivals,
                                catch_up,
                                live_since_ms,
                            );
                            if !arrivals.is_empty() {
                                emit(RoomListEvent::Arrived(arrivals));
                            }
                            if first_batch {
                                first_batch = false;
                                self.fill_previews(&mut emit).await;
                            }
                        }
                        Some(Err(e)) => {
                            let suppressed = last_warning.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
                            if !suppressed {
                                warn!(%e, "classic /sync error; retrying with backoff");
                                emit(RoomListEvent::Warning(format!(
                                    "sync error ({e}); retrying in {}s",
                                    backoff.as_secs()
                                )));
                                last_warning = Some(Instant::now());
                            }
                            break;
                        }
                        None => break,
                    },
                    keys = key_next => {
                        let Some(Ok(keys)) = keys else {
                            // The import stream ended or lagged; keep syncing.
                            if keys.is_none() {
                                key_stream = None;
                            }
                            continue;
                        };
                        let mut rooms: Vec<OwnedRoomId> =
                            keys.into_iter().map(|key| key.room_id).collect();
                        rooms.sort();
                        rooms.dedup();
                        if !rooms.is_empty() {
                            let diffs = self.retry_utd_previews(&rooms).await;
                            if !diffs.is_empty() {
                                emit(RoomListEvent::Diffs(diffs));
                            }
                        }
                    }
                }
            }
            if !progressed {
                debug!("classic sync stream ended without a response; restarting");
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }

    /// Fill previews for inbox rows that have no message in their sync window.
    ///
    /// Runs after the first sync batch: the first screen is fetched immediately,
    /// then the rest in small batches with bounded concurrency. Progress is
    /// persisted (`preview_checked`), so this only happens once per room; later
    /// starts cost no history requests. Doing it before the long-running sync
    /// loop keeps `/sync` long-polls from being cancelled mid-request.
    async fn fill_previews<F>(&mut self, emit: &mut F)
    where
        F: FnMut(RoomListEvent),
    {
        let first = self.prefetch_previews(self.options.preview_rows).await;
        if !first.is_empty() {
            emit(RoomListEvent::Diffs(first));
        }
        loop {
            let diffs = self.prefetch_previews(16).await;
            if diffs.is_empty() {
                break;
            }
            emit(RoomListEvent::Diffs(diffs));
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    pub(super) fn persist(&self) {
        if let Err(e) = save_cache(&self.cache, &self.model.snapshot()) {
            debug!(%e, "could not persist the inbox row cache");
        }
    }
}
