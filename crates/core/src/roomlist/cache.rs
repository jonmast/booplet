//! The warm-start inbox row cache (booplet-8zm).
//!
//! A small JSON file beside the store, versioned and migrated in place. A
//! corrupt or foreign cache is ignored rather than failing the inbox.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use super::*;
use crate::config::Config;
use crate::util::now_ms;

// ---------------------------------------------------------------------------
// Local row cache (warm start)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct CacheFile {
    pub(super) version: u32,
    pub(super) saved_at_ms: i64,
    pub(super) rows: Vec<RoomRow>,
}

pub fn cache_path(config: &Config) -> PathBuf {
    config.data_dir.join("inbox-rows-v1.json")
}

/// Read cached rows. Corrupt/old caches are ignored (and redacted to a warning).
pub fn load_cache(path: &Path) -> Vec<RoomRow> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    match serde_json::from_str::<CacheFile>(&text) {
        Ok(file) if file.version == CACHE_VERSION => file.rows,
        // v2 sorted by the newest event of *any* kind (state, membership,
        // receipts, reactions, edits). Re-key rows to the newest real message
        // we know (the preview timestamp) and re-check rows with no preview so
        // the background fill can fill them. v2/v3 preview senders are raw
        // Matrix ids; migrate them out below.
        Ok(mut file) if file.version == 2 => {
            info!("migrating the inbox row cache from v2 to v4");
            for row in &mut file.rows {
                row.ts_ms = row.preview_ts_ms.unwrap_or(0).max(0);
                if row.preview.is_none() && !row.preview_utd {
                    row.preview_checked = false;
                }
            }
            migrate_raw_sender_ids(&mut file.rows);
            file.rows
        }
        // v3 stored the raw sender id in `preview_sender`; UIs prettified its
        // localpart, which turned `@signal_<uuid>` into UUID-looking labels.
        // Move it to `preview_sender_id` and clear the display name so the
        // resolver fills a real name (or `Someone`) instead.
        Ok(mut file) if file.version == 3 => {
            info!("migrating the inbox row cache from v3 to v4");
            migrate_raw_sender_ids(&mut file.rows);
            file.rows
        }
        Ok(file) => {
            warn!(
                version = file.version,
                "ignoring inbox row cache from another version"
            );
            Vec::new()
        }
        Err(e) => {
            warn!(%e, "ignoring unreadable inbox row cache");
            Vec::new()
        }
    }
}

/// Move legacy raw sender ids out of the display-name field. A stale UUID must
/// never survive in the warm cache.
fn migrate_raw_sender_ids(rows: &mut [RoomRow]) {
    for row in rows {
        if let Some(raw) = row.preview_sender.take()
            && row.preview_sender_id.is_none()
        {
            row.preview_sender_id = Some(raw);
        }
    }
}

/// Atomically write the row cache (0600 on unix; the data dir is 0700).
pub fn save_cache(path: &Path, rows: &[RoomRow]) -> Result<()> {
    let file = CacheFile {
        version: CACHE_VERSION,
        saved_at_ms: now_ms(),
        rows: rows.to_vec(),
    };
    let json = serde_json::to_vec(&file).context("serialising inbox row cache")?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}
