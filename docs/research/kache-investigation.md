# Kache size investigation — why the cache dir is ~10 GB despite a 4 GiB cap

*Report-only investigation, 2026-11-14/15 (times below are UTC unless marked EST; local = UTC−5). Nothing was deleted or reconfigured.*

> **Status 2026-11-22:** the recommended fix is still unapplied. `du -sh ~/.cache/kache` = 8.1 G,
> `local_max_size` is still `"4GiB"`, and `index.db` has grown to 3,520,311,296 B (≈ 3.3 GiB, up
> from 0.88 GiB), outside the cap as described below. `du -sh beeper-lite/target` = 1.6 G;
> `df -h /` = 11 G free (95 % used).

## TL;DR diagnosis

The cap **is** configured and **is** active: `[cache] local_max_size = "4GiB"` in
`~/.config/kache/config.toml`, loaded by the daemon (verified: `kache stats` reports a
4,294,967,296-byte limit). But the number the cap governs is **registered blob bytes in
the store index**, not the size of `~/.cache/kache`, and two classes of bytes sit outside
its reach:

1. **`index.db` (924,303,360 B ≈ 882 MiB) plus WAL/logs/events (~25 MB) are not counted
   at all** — the cap only covers stored blob bytes.
2. **Blobs that are hardlinked into `target/` directories are counted but are
   deliberately not evictable** (default `gc_evict_shared = false`; kache keeps entries
   whose eviction would free zero disk). Those held bytes alone measured **3.7 → 5.0 GiB**
   — at or above the entire cap — and only `kache clean` of the stale targets releases
   them.

On top of that, during active builds the *evictable* (private) portion also overshot badly
(peak registered **9.1 GiB / 227 %**, dir apparent **9.97 GiB**) because eviction attempts
kept failing on a locked SQLite index (**476 + 72 `gc: skipping eviction … database is
locked`** warnings) and the 6-hour sweeps reported `0 entries evicted, 0 B freed` while
over budget. One LRU sweep finally succeeded mid-investigation (store dropped 9.1 →
3.9 GiB in minutes) and then refilled to 5.3 GiB / 131 % within ~30 minutes of building.

Finally, part of the perceived 10 GB is **double counting**: 3.7–5.0 GiB of the cache
dir's blocks are the *same inodes* as files under `/home/jon/beeper-lite/target` (and two
worktree targets). Kache's unique footprint at peak was **6.29 GiB** (incl. the 0.88 GiB
index.db); deleting the cache dir while the targets live would only have freed that.

**Recommended fix (not applied):** run `kache clean --tracked --stale 14d --dry-run`,
review, then run it for real (kache's own `stats` suggests exactly this), followed by
`kache gc`. Keep `local_max_size = "4GiB"`; lower it to `"3GiB"` only if the goal is a
total directory ≤ 4 GB (the index sits outside the cap). Details in
[Recommended actions](#recommended-actions-not-applied).

---

## 1. What kache is here, and how it is installed

| Item | Value |
| --- | --- |
| Binary | `/home/jon/.local/bin/kache` (`which kache` → same path, not a symlink) |
| Format | ELF 64-bit static-pie, stripped, 17,909,008 bytes, mtime 2026-09-07 16:30 |
| Version | `kache 0.18.0` (daemon epoch `1788813049` = 2026-09-07 20:30 UTC) |
| Provenance | `kache doctor`: "built from a source tarball"; **not** Nix, **not** home-manager, **not** cargo-install |
| Wiring | `~/.cargo/config.toml` → `rustc-wrapper = "kache"` (with explanatory comment) |
| Daemon | `/home/jon/.local/bin/kache daemon run`, PID 165068, started Sat Nov 14 01:07:47 2026 EST |
| Service | **No systemd unit** — `kache daemon` reports "Service: not installed"; `journalctl --user -u '*kache*'` has no data. On-demand daemon only. |

Install-method checks performed:

- `grep -rn kache /etc/nixos ~/.config/home-manager ~/.config/nixpkgs` → no matches;
  `~/.config/home-manager` does not exist; `nix profile list` contains only
  `home-manager-path`.
- No `~/.cargo/bin/` (so no `cargo install kache` into the default CARGO_HOME).
- `grep kache` in shell history shows only `/tmp/opencode/kache-minio-remote.sh` (since
  deleted), `kache daemon`, `kache gc`.
- `grep kache ~/.local/share/chezmoi` → no matches (binary was hand-placed).

### Upstream / docs

- Repository: **https://github.com/kunobi-ninja/kache** (Apache-2.0, ~1.4 k stars) —
  "Zero-copy, content-addressed Rust build cache for Rust, C/C++ and more."
- Docs: **https://ninja.kunobi.com/docs/kache** — most relevant pages:
  [Storage and cleanup](https://ninja.kunobi.com/docs/kache/getting-started/storage),
  [Configuration](https://ninja.kunobi.com/docs/kache/getting-started/configuration).
- ⚠️ **Version skew:** upstream README advertises **v2.1.1**; this machine runs
  **0.18.0** (Sep 7 2026 build). Doc details below were cross-checked against strings in
  the installed binary: `gc_evict_shared`, `KACHE_GC_EVICT_SHARED`,
  `local_max_size`, `KACHE_MAX_SIZE`, "left in place because clones still hold their
  blocks" are present in 0.18.0; `count_held_in_max_size`, `index_auto_compact`,
  `auto-gc-backoff` are **absent** (those v2 features do not apply here).

## 2. The configured cap — exact setting and where it comes from

`~/.config/kache/config.toml` (file dated 2026-10-18, backups `config.toml.bak.20261018-*`
show the same `local_max_size` was set that day):

```toml
[cache]
# Diogenes runs tight on disk (211G root, frequently >90% used), so the store is
# capped well below kache's default (5% of disk = ~10.5GiB here). An explicit
# size always wins over the computed default. Raise once headroom allows.
local_max_size = "4GiB"

[cache.remote]
type = "s3"
bucket = "kache"
endpoint = "http://192.168.1.186:9000"
...
```

Environment / override audit — **no override exists**:

- Daemon process env (`/proc/165068/environ`): only `KACHE_ACTIVE=1`; **no**
  `KACHE_MAX_SIZE`, **no** `KACHE_CONFIG`.
- No `KACHE_*` variables in `~/.bashrc`, `~/.zshrc`, `~/.profile`, `~/.bash_profile`,
  `~/.zshenv`, and none in the current environment.
- `~/.config/kache/kache.env` contains only MinIO/S3 credentials (`KACHE_BUCKET`, …) —
  no size setting.
- No `/etc/kache/config.toml` (host config layer absent), no project `.kache.toml`
  anywhere under `~/beeper-lite*`.
- `kache stats --json` → `disk.store_limit_bytes: 4294967296` (= 4 GiB) and the daemon log
  compares against `max 4294967296` → **the 4 GiB value in force is the file's**.

Upstream semantics (docs, Configuration page): *"`KACHE_MAX_SIZE` | `cache.local_max_size`
| … **Registered blob bytes allowed before GC.** An explicit size always wins."* Default
without an explicit limit would be 5 % of the volume (≈ 10.5 GiB on this 211 G disk,
matching the config comment).

## 3. Precise measurements

The system was live during the investigation (31 `build-started` sessions in the log), so
two snapshots are given.

### Snapshot A — peak, 2026-11-15 03:31 UTC (22:31 EST), before a successful eviction

| Metric | Value |
| --- | --- |
| `du -sh ~/.cache/kache` (allocated) | **11 G** (11 GiB blocks) |
| `du -sh --apparent-size` / `du -sb` | **10 G** → 10,701,454,897 B (9.97 GiB) |
| `du -sh` store | 9.2 G; apparent 9,742,931,873 B (9.07 GiB) |
| `index.db` | 924,303,360 B (881.5 MiB), fully allocated (1,805,312 × 512 = same), + `index.db-wal` 14,094,552 B |
| `kache stats` Store line | **9.1 GiB / 4.0 GiB (1750 entries, 227 %)** |
| `kache stats` On disk line | **5.4 GiB private; 3.7 GiB cloned into target/** |

Hardlink split over the whole cache dir (task item 3):

```
find ~/.cache/kache -type f -links 1   → 16,998 files, 6.29 GiB   (unique to kache)
find ~/.cache/kache -type f -links +1  →  1,498 files, 3.68 GiB   (shared with target/)
```

- 6.29 GiB unique = ~5.4 GiB private store blobs (matches stats' "5.4 GiB private") +
  0.86 GiB index.db + ~20 MB events/logs.
- The 3.68 GiB shared set was verified by inode: sampled shared inodes resolve to
  `/home/jon/beeper-lite/target/debug/deps/…`. Shared-inode counts per target:
  `beeper-lite/target` **1,136**, `beeper-lite-wt/anomaly-ui/target` **362**,
  `beeper-lite-wt/gpui/target` **2** (= 1,500 ≈ the 1,498 shared files, small race).
- Target side of the double count: `find beeper-lite/target -type f -links +1` →
  1,466 files / **4.45 GiB**; `du -sh beeper-lite/target` = 6.1 G.
- `kache clean --dry-run`: "Found 3 target/ directories (10.2 GiB total, 5.0 GiB cached)
  … Dry run: estimated to free 5.2 GiB".

**Kache's unique contribution to disk at peak: 6.29 GiB** (the other 3.68 GiB of the
~10 GiB dir is shared with `target/` and would survive deleting the cache dir).

### Snapshot B — after a successful LRU eviction, 03:42–04:14 UTC

- 03:42: `Store: 3.9 GiB / 4.0 GiB (833 entries, 98 %)` — an eviction run landed between
  snapshots A and B (log's last `running LRU eviction` line is 03:34:22 UTC, store
  9.81 GB); `du` dir fell to 4.9 G.
- 04:14: builds refilled it: `Store: 5.3 GiB / 4.0 GiB (1113 entries, 131 %)`,
  `On disk: 263.0 MiB private; 5.0 GiB cloned into target/`, dir `du -sh` = 6.3 G,
  split now `links=1 → 1.15 GiB` / `links>1 → 5.01 GiB`.

So the store oscillates: private bytes get evicted down to near zero, then restores +
hardlink seeding push the registered size straight back over the cap, with the
**held-by-target** floor (now 5.0 GiB) permanently above the 4 GiB line.

## 4. GC behaviour observed

Daemon log: `~/.cache/kache/kache.log` (+ `daemon.log`, `auto-gc.log`, `gc_stats.json`).

### Runs

- **6-hour periodic sweeps** (`periodic GC sweep starting` → `gc complete`):
  05:50 → `0 entries evicted, 0 B freed`; 06:07 → 0; **12:07 → 2 entries evicted,
  180.7 MB freed**; 18:07 → 0; 00:07 → `0 entries evicted, 0 B freed` (693 ms).
  `gc_stats.json`: `last_run 2026-11-15T00:07:49Z, entries_evicted 0, bytes_freed 0,
  disk_bytes_reclaimed 0`.
- **Build-time / LRU eviction**: **7,028** lines of
  `store size X > max 4294967296, running LRU eviction`, X from 4.31 GB up to a max of
  **14,667,459,754 B (13.7 GB)** — i.e. the daemon repeatedly *sees* the overage and
  *tries* to evict (log line example, 03:34:22 UTC):
  `store size 9810974681 > max 4294967296, running LRU eviction`.

### Errors / why attempts often free nothing

- **`gc: skipping eviction of <hash>: database is locked: Error code 5/517: database is
  locked`** — **476** occurrences in `kache.log` (plus **72** in `auto-gc.log`), heavily
  clustered in build hours (223 in hour 21 UTC, 172 in hour 02 UTC). Builds hold the
  SQLite index write lock, so concurrent eviction skips entries. This is contention by
  design (WAL), not corruption — but it means private bytes pile up while builds run.
- The eviction that *did* run (≈03:34–03:42 UTC) proves the pipeline works when the lock
  is free: 9.1 GiB / 1750 entries → 3.9 GiB / 833 entries in one pass.
- Remote (MinIO `192.168.1.186:9000`) LIST/GET timeouts degrade prefetch
  (`remote direction degraded … cooldown_secs=45`, `prefetch: … CANCELLED`) — unrelated to
  local size, noted for completeness.
- No systemd/journal logs exist (service not installed).

### Cap-counting semantics (docs + binary, cross-checked)

From the upstream Storage page:

> "`cache.local_max_size` measures blob bytes registered in Kache's store.
> … **GC compares the limit with eligible registered blob bytes. Blobs retained by targets
> can keep the reported cache above its budget because evicting their entries would not
> release the disk space.** `kache stats` reports that split in `On disk`."

> "By default, GC keeps an entry when removing its last store name would reclaim zero
> bytes. … It also means the registered store size can remain above `local_max_size` until
> the target output is removed. `kache gc` reports these entries as unreclaimable."

- **Counts:** registered blob bytes (deduplicated per blob, *including* blobs shared with
  targets). Not `du`, not unique-only, not apparent directory size.
- **Excludes:** `index.db`/WAL, logs, `events.jsonl`, `transfers.jsonl` — confirmed:
  `stats --json` `store_bytes = disk_private_bytes + cloned_into_targets_bytes` exactly,
  with no index term.
- **Trigger:** sweep at >110 % of cap, evict down to 90 % (build hint ≤ every 5 min,
  after-upload, 6-hour sweep). 0.18.0 lacks v2's `auto-gc-backoff.json`/`count_held_in_max_size`
  (strings absent), so the `gc_evict_shared = false` "held bytes are unreclaimable" policy
  is the operative one — and it exists in this binary ("left in place because clones still
  hold their blocks. Inspect stale outputs with `kache clean --tracked --stale 14d
  --dry-run`, then run `kache gc` again.").
- kache itself recommends the fix in `stats --json` → `next`:
  `kache clean --tracked --stale 14d --dry-run` — *"tracked build outputs still hold
  blocks; cleaning stale target directories is what frees disk"*.

## 5. Why it exceeds the cap — ranked causes

1. **Category mismatch (by design):** the 4 GiB cap governs *registered blob bytes*, not
   the directory. `index.db` alone is 882 MiB outside the cap; logs/WAL add ~40 MB.
2. **Hardlink-held bytes ≥ the cap (main structural cause):** blobs cloned into
   `beeper-lite/target` + 2 worktree targets measured **3.7 → 5.0 GiB**. GC will not evict
   them (`gc_evict_shared` default false; eviction would free no disk). While those
   targets exist and hold ≥ 4 GiB, the registered store *cannot* report ≤ 100 %.
3. **Eviction starvation during builds:** 476 + 72 `database is locked` skips and
   6-hour sweeps reporting `0 freed` while at 160 %+ let the *private* portion reach
   5.4 GiB (9.1 GiB registered, 227 %) — the moment the ~10 GB dir was observed. A sweep
   later succeeded and instantly dropped ~5 GiB of private bytes, confirming cause 3 was
   in play on top of causes 1–2.
4. **Double counting in the mental math:** kache's unique footprint at peak was 6.29 GiB;
   3.68 GiB of the dir's blocks are shared with `target/` (verified by inode). A naive
   `du ~/.cache/kache + du …/target` counts those inodes twice.
5. Not the cause: misconfiguration (cap is read correctly), missing GC (it runs
   constantly), Nix/home-manager overrides (none exist), a systemd service misfire (there
   is no service).

## 6. Recommended actions (not applied)

Ordered by disk payoff:

1. **Free the held blocks** (this is the real 5 GiB):
   ```
   kache clean --tracked --stale 14d --dry-run      # review
   kache clean --tracked --stale 14d --yes          # kache suggests exactly this
   kache gc                                         # now the held blobs become evictable
   ```
   Dry-run already estimates **~5.2 GiB** reclaimable across the 3 target dirs.
2. **Keep the cap as-is** (`local_max_size = "4GiB"`) — it is correctly configured and
   will be respected for the evictable portion. Understand the floor: registered size can
   never sit below *held-by-target* bytes while those targets live.
3. **If the goal is total dir ≤ 4 GB:** lower to `local_max_size = "3GiB"` — the 0.88 GiB
   index.db (plus WAL/logs) never counts toward the cap.
4. **Only if namespace enforcement matters more than cache hits:**
   `gc_evict_shared = true` (or `KACHE_GC_EVICT_SHARED=1`) lets GC drop held entries —
   but it frees **no disk** while targets keep the blocks and forces recompiles; kache's
   docs warn about exactly this trade-off. Not recommended here; step 1 is strictly
   better.
5. **Manual sweep when idle:** `kache gc` with no build running avoids the
   `database is locked` skip storm (skips during builds are expected, not a bug).
6. **Consider upgrading** `0.18.0 → v2.1.1` (upstream): adds index auto-compaction
   (index.db at 882 MiB for ~1 750 entries is chunky), GC backoff bookkeeping, and
   `count_held_in_max_size` for explicit accounting.

## Appendix — key commands/evidence

```console
$ which kache && kache --version
/home/jon/.local/bin/kache
kache 0.18.0

$ kache stats          # (03:31 UTC snapshot)
Store:      9.1 GiB / 4.0 GiB (1750 entries, 227%)
On disk:    5.4 GiB private; 3.7 GiB cloned into target/

$ kache stats --json | sed -n '/disk/,/}/p'
"disk": { "store_bytes": 4216038807, "store_limit_bytes": 4294967296,
          "disk_private_bytes": 193941519, "cloned_into_targets_bytes": 4022097288,
          "cloned_coverage": "partial" }

$ du -sh ~/.cache/kache; du -sh --apparent-size ~/.cache/kache
11G     /home/jon/.cache/kache
10G     /home/jon/.cache/kache

$ find ~/.cache/kache -type f -links 1 | wc -l   # → 16,998 files, 6.29 GiB
$ find ~/.cache/kache -type f -links +1 | wc -l  #  →  1,498 files, 3.68 GiB

$ grep -c 'running LRU eviction' ~/.cache/kache/kache.log      # 7028
$ grep -c 'skipping eviction'   ~/.cache/kache/kache.log      # 476 (+72 in auto-gc.log)
$ grep 'gc complete' ~/.cache/kache/kache.log | tail
… 2026-11-14T18:07:48Z gc complete: 0 entries evicted, 0 B freed …
… 2026-11-15T00:07:49Z gc complete: 0 entries evicted, 0 B freed …

$ cat ~/.cache/kache/gc_stats.json
{"last_run":"2026-11-15T00:07:49…","entries_evicted":0,"bytes_freed":0,
 "disk_bytes_reclaimed":0,"blobs_removed":0,"duration_ms":693}

$ kache clean --dry-run
Found 3 target/ directories (10.2 GiB total, 5.0 GiB cached)
Dry run: estimated to free 5.2 GiB (… shared, sparse, or duplicate)
```
