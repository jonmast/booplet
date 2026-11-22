# Tech stack evaluation for a lightweight Beeper-compatible desktop client

Status: research / decision input
Date: 2026-11-14
Author: research subagent
Scope: Linux/GNOME (Wayland) first, cross-platform as a secondary goal

> **Superseded on two points (2026-11-22).** UI: Rune was chosen over GTK4 (ADR 0001,
> [docs/decisions/ui-toolkit.md](../decisions/ui-toolkit.md)); the GTK app was removed on
> 2026-11-21. Sync: Beeper's SSS returns only ~12 of 245 rooms (measured 2026-11-14,
> [02-beeper-protocol.md §5](02-beeper-protocol.md)), so Booplet uses classic `/sync`, not
> `SyncService`/`RoomListService`. Still valid: the probe table (§3.2), the `/relations` gap
> (§3.3) and the memory numbers (§6).

---

## 0. TL;DR

**What was built:** Rust + `matrix-rust-sdk` with classic `/sync`, a UI-agnostic
`booplet-core`, and a Rune UI (`booplet-rune`); greenfield ("harvest, don't fork"
Fractal), AGPL-3.0-or-later.

*Original 2026-11-14 recommendation (history):* Rust + `matrix-sdk-ui` (`SyncService` +
`RoomListService` + `Timeline`) + GTK4/libadwaita via `gtk4-rs`. Both the GTK choice and
the sliding-sync premise (finding 1 below) were later reversed.

Two findings drove the original recommendation:

1. **Beeper's homeserver does support Simplified Sliding Sync (MSC4186).**
   `https://matrix.beeper.com/_matrix/client/versions` advertises
   `org.matrix.simplified_msc3575: true`, and
   `/_matrix/client/unstable/org.matrix.simplified_msc3575/sync` exists
   (401 `M_MISSING_TOKEN` without a token; 405 `M_UNRECOGNIZED` on GET).
   `matrix-sdk` gates its sliding-sync code on *exactly* that flag, so
   `SyncService`/`RoomListService` are usable against Beeper. This is the single
   most important architectural fact in this document: it makes the "O(1) room
   list, fast cold start, 4000-room account" design available to us.
2. **Fractal — the user's current client — is sync-v2-based** (`client.sync_stream()`
   in `src/session/mod.rs`), with a hand-rolled room list. That is the root cause
   of its behaviour on 500+ room bridge-heavy accounts. Forking Fractal means
   inheriting the exact architecture we are trying to escape.

The realistic target is **~180–280 MB RSS idle with ~500 rooms, cold start under
~1.5 s, and flat UI cost regardless of room count** — versus 1–3 GB for Beeper
Desktop (Electron) and ~200–350 MB for Fractal today (which additionally pays a
slow initial sync).

Caveat up front: Beeper's `hungryserv`/`roomserv` is *not* a fully compliant
homeserver (Beeper says so itself), and probing found **`/relations` is missing**
— which affects thread back-pagination in `matrix-sdk`. Details and mitigations
in §3.3 and §9.

---

## 1. Method

* Read primary sources: `matrix-rust-sdk` source (sparse clone), Fractal source
  (shallow clone), gomuks source (shallow clone), Beeper developer docs,
  `beeper/bridge-manager` README, hungryserv talk, MSC4186 thread, issue trackers.
* **Probed Beeper's homeserver directly** (`curl`, unauthenticated) to distinguish
  "route missing" (404/405 `M_UNRECOGNIZED`) from "needs auth" (401
  `M_MISSING_TOKEN`). Results in §3.2. This is the only reliable way to know what
  a third-party client can rely on without an account.
* **Measured** one runtime baseline locally: gomuks v26.10 backend, idle, zero
  accounts → `VmRSS 30.8 MB`, 12 threads (§6).
* Everything else about RAM is a **model**, not a measurement, anchored on
  published framework baselines (§6). Numbers marked "est." are estimates; treat
  them as ±40 %.

Limitation: no Beeper credentials were available, so no end-to-end sync/E2EE test
was run. §10 is the spike plan that closes that gap before committing.

---

## 2. What "Beeper clone" actually requires

Beeper is not just "a Matrix client with a nice UI". The parts that matter for a
clone, in rough priority order:

| Requirement | Where it comes from | Difficulty |
|---|---|---|
| Multi-network rooms in one list, grouped/typed by network | Beeper product model | Low (Matrix rooms + `com.beeper.*` state) |
| Reactions, replies, edits, redactions | Matrix | Low, `matrix-sdk-ui` covers |
| Media (images, video, files, voice notes) with encrypted media | Matrix `m.encrypted` + `beeper:image:encryption` | Medium |
| Read receipts / delivery ticks per network | Matrix receipts + `com.beeper.message_send_status` | Medium |
| Link previews | `com.beeper.linkpreviews` (Beeper bridges put them in content) | Medium, custom |
| Per-message profiles (puppet name/avatar per message) | `com.beeper.per_message_profile` | Medium, custom |
| E2EE with cross-signing, key backup, device verification | Matrix | High; **must not** be hand-rolled |
| Threads | Matrix `/threads` | Medium (see §3.3) |
| Search | `/search` (present on Beeper) or local FTS | Medium |
| Login on Beeper | `org.matrix.login.jwt` (email code) or `m.login.password` | Low but non-standard |

`gomuks` already implements every Beeper-specific item above
(`web/src/api/beeper.ts`, `pkg/hicli/sync.go`, `web/src/ui/timeline/content/index.ts`)
and is the best available *reference implementation* for these details.

---

## 3. The constraint that shapes everything: Beeper's homeserver

### 3.1 Architecture in one paragraph

Beeper splits traffic: Matrix-native/federated rooms live on Synapse; each user's
bridged traffic lives on a per-user `hungryserv` instance; `roomserv` merges both
behind `matrix.beeper.com` so clients see one homeserver. hungryserv is optimised
for unfederated, linked-list DAGs and explicitly *not* fully spec-compliant
("hungryserv does not implement the entire Matrix client-server API" —
`beeper/bridge-manager` README). Practical consequence: **assume a subset of the
C-S API and test every endpoint you depend on.**

### 3.2 Probe results (2026-11-14, `curl` against `https://matrix.beeper.com`)

| Endpoint | Result | Meaning |
|---|---|---|
| `GET /_matrix/client/versions` | 200, `org.matrix.simplified_msc3575: true` | **MSC4186 advertised** |
| `POST /_matrix/client/unstable/org.matrix.simplified_msc3575/sync` | 401 `M_MISSING_TOKEN` | **Sliding sync route exists** |
| `GET /_matrix/client/v3/sync` | 401 | sync v2 available (fallback) |
| `GET /v3/rooms/{id}/messages` | 401 | back-pagination OK |
| `GET /v1/rooms/{id}/threads` | 401 | threads list OK |
| `POST /v3/search` | 401 | server-side search OK |
| `POST /v3/keys/query`, `/keys/upload` | 401 | E2EE device keys OK |
| `GET /v3/room_keys/version` | 401 | key backup OK |
| `GET /v3/rooms/{id}/context/{eventId}` | 401 | context OK |
| `GET /v3/rooms/{id}/members`, `/state`, `/event/{id}` | 401 | OK |
| `PUT /v3/rooms/{id}/send/...`, `/typing`, `/redact` | 401 | sending OK |
| `POST /v3/read_markers`, `PUT /receipt/...` | 401 | receipts OK |
| `GET /v1/media/config` | `M_UNKNOWN_TOKEN` | authenticated media OK |
| **`GET /v3/rooms/{id}/relations/{eventId}`** | **404 `M_UNRECOGNIZED`** | **missing** |
| **`POST /v3/keys/changes`** | **405** | missing (fine with sliding sync) |
| `GET /v3/rooms/{id}/timestamp_to_event/...` | 404 | missing (jump-to-date unavailable) |
| `POST /v3/rooms/{id}/forget` | 404 | missing (minor) |
| `GET /v3/login` | `org.matrix.login.jwt`, `m.login.password`, `m.login.application_service` | no OIDC/SSO; JWT login is the normal path |

Notes:
* `matrix.beeper.com` is `roomserv`, so route existence at the front door is what
  matters; per-room routing happens behind it.
* Absence of `/keys/changes` is acceptable *because* `matrix-sdk` no longer uses
  it (it relies on the sliding-sync `e2ee` extension — verified in source: no
  `keys_changes` call sites remain). Another reason sync v2 is the wrong base.

### 3.3 What `/relations` being missing costs us

`matrix-sdk` uses `/relations` for exactly one user-visible thing: **paginating a
thread timeline backwards** (`crates/matrix-sdk/src/room/messages.rs`,
`IncludeRelations::RelationsOfType(RelationType::Thread)`), and for
`find_event_relations` (reaction/location lookups that normally come from
aggregations anyway). Main timeline, reactions, edits and receipts are unaffected.

Mitigations, cheapest first:
1. Thread back-pagination via `/threads` instead (route exists) — small patch or a
   local pagination shim.
2. Ship threads read-only-from-sync in v1 (newest N thread events), add pagination
   in v1.1.
3. Accept it: on Beeper, `/relations` may work for Synapse-backed (unbridged)
   rooms and not for hungryserv ones — needs the spike (§10) to confirm the split.

### 3.4 Login

Beeper's client login is **email code → JWT** against `api.beeper.com`
(`POST /user/login`, `/user/login/email`, `/user/login/response`), then
`POST /_matrix/client/v3/login` with `type: org.matrix.login.jwt`. gomuks
implements exactly this (private API header included) and it is the only
frictionless path for users who never set a Matrix password. `matrix-sdk` has no
first-class JWT login, but you can `client.send()` the login request and then
build a client from the returned `access_token` — ~50 lines. Password login
(`m.login.password`) also exists and is what `matrix_sdk::MatrixAuth` gives free.
Ship both; make the email-code path primary because that is what Beeper users
expect.

---

## 4. Candidate stacks

### A. Rust + `matrix-sdk-ui` + GTK4/libadwaita (RECOMMENDED)

**Shape.** `matrix-sdk` (E2EE, stores) + `matrix-sdk-ui` (`SyncService`,
`RoomListService`, `Timeline`, `ThreadListService`) in a UI-agnostic `core` crate;
`gtk4-rs` + `libadwaita` shell. Timeline/room list rendered with
`GtkListView` + `GtkSignalListItemFactory` (virtualised by construction) fed from
`gio::ListModel` implementations that apply `VectorDiff` batches.

**Why it wins.**
* `SyncService` is sliding-sync-only and Beeper advertises it → 4000-room accounts
  sync incrementally, cold start reads the cached room list, UI cost is O(visible).
* `RoomListService` already implements the hard parts: `all_rooms` list, dynamic
  limit/paging (`entries_with_dynamic_adapters`), cached list (`add_cached_list`),
  unread/mention counts, and lazy `Timeline` loading (initial window ~20 items,
  chunked back-pagination). Element X's "O(1) regardless of account size" is this
  code.
* E2EE is the same crate Element X ships: vodozemac, cross-signing, key backup,
  SAS/QR verification, `automatic-room-key-forwarding`. Nothing else in the
  candidate list is close, and hand-rolling is not an option.
* GTK4 gives native Wayland, libadwaita chrome, IME/CJK, AT-SPI accessibility,
  `GtkListView` recycling, GStreamer for voice notes/video, `glycin` for images,
  portals for file pickers — all the "boring desktop things" a messenger needs.
* One language, one runtime, one build system; Fractal's code (GPL-3.0) is
  directly reusable as reference/port source if we license AGPL-3.0.

**Costs.**
* `matrix-sdk-ui` is a fast-moving internal Element API (semver-unstable, pin a
  git rev like Fractal does). Expect rebases.
* GTK4 has a real memory floor (~65 MB private, 98–133 MB RSS/PSS for an empty
  window; 33 MB with `GSK_RENDERER=cairo`). On GNOME most of that is shared PSS,
  so the marginal cost is lower than the raw number suggests, but it is not a
  30 MB app.
* GTK4 is verbose; rich text/emoji rendering and list recycling need care.
* Cross-platform is "works but unpolished" (macOS/Windows builds exist, menus and
  packaging are extra work).

**RAM (est., 500 rooms):** 180–280 MB. **4000 rooms:** 280–420 MB.
**Cold start:** 0.6–1.5 s to interactive with warm cache.

### B. Fork Fractal

**What you get immediately:** 88.9k LOC of working GTK4 client: session handling,
E2EE + verification UI, timeline, media, reactions, replies, read receipts,
notifications, settings, i18n, Flatpak packaging.

**Why it loses.**
* The sync layer is the problem we are solving: `client.sync_stream()` (sync v2),
  custom room list, no SSS, no `RoomListService`. To get the large-account
  behaviour we want you must replace the core of the app — i.e. a rewrite wearing
  a fork's clothes.
* Feature ceiling: no threads, no link previews, no per-message profiles, no
  Beeper-specific send status; search is partial.
* 88.9k LOC to learn, upstream divergence, and review burden for a one-person
  project; Fractal's own roadmap competes with yours.

**Verdict:** not a base, but a **donor**. Port `session/`, `secret/`,
`identity_verification_view/`, media/message rendering patterns. Same license
family, so this is legal and fast.

### C. Rust + iced / Slint / egui (no GTK)

**Baseline data (100k-row virtualised grid, RSS after load):** iced 88 MiB, egui
107 MiB, Slint 120 MiB, Tauri 121 MiB (main process only), xilem 130 MiB
([benchmark report](https://goldstrikearch.github.io/rust-gui-desktop-ecosystem-state/report/16-data-grid-results.md)).
So framework overhead is *not* the differentiator people assume — all are in the
same band as GTK4.

* **iced** — best "single static binary, no system deps, easy cross-platform".
  But: **no accessibility tree in 0.14** ([#552](https://github.com/iced-rs/iced/issues/552),
  [PR #1849](https://github.com/iced-rs/iced/pull/1849) still open/draft), its
  `table` widget materialises every row, and text input/IME/selection are weaker
  than GTK. For a chat app, text input quality is the product.
* **Slint** — genuinely good: built-in `ListView` virtualisation (20 of 100k rows
  materialised), AccessKit, Parley text, low RAM. Costs: DSL-owned widget tree,
  GPLv3/royalty-free/commercial licensing (fine for us, but a constraint), and
  less mature rich-text/media ecosystem.
* **egui** — fastest to prototype, AccessKit, but immediate-mode is a poor fit for
  text-dense, selection-heavy, accessible chat UI; looks non-native.

**Verdict:** the right *hedge* if cross-platform/single-binary becomes the top
priority, not the right v1. Slint is the strongest of the three for this app.

### D. Go + `mautrix-go` (gomuks) + frontend

**Strengths.** gomuks is the most Beeper-aware client in existence: per-message
profiles, `com.beeper.linkpreviews`, `beeper:image:encryption`, Beeper email-code
login, send status. E2EE is mature (mautrix-go is the library behind Beeper's own
bridges). Architecture is a documented RPC/HTTP backend + swappable frontends
(web, terminal, Flutter/Nexus, FFI). **Measured: 30.8 MB RSS, 12 threads, idle,
no accounts** (gomuks v26.10, this machine, 2026-11-14).

**Weaknesses.**
* **Sync v2 only.** No sliding sync in `hicli` (verified: `sync.go` uses
  `NextBatch`; no MSC4186 code paths). Large Beeper accounts therefore pay a heavy
  initial sync — the Beepy community docs literally tell users to sync on a
  desktop and copy the database across. That is the exact pain we are trying to
  remove.
* Frontends: web/Svelte (then you need a webview → kills the RAM win), or write a
  new native frontend over RPC (then you are writing a UI in Go or bridging to
  Rust/GTK anyway, with two runtimes and an IPC layer).
* AGPL-3.0, single-maintainer dependency for the protocol layer.

**Verdict:** excellent protocol/feature reference and a viable "bouncer" design,
but the sync architecture and the two-runtime cost put it behind option A.
Best fallback if `matrix-sdk-ui` turns out to be unworkable on Beeper.

### E. Tauri / Dioxus-web / any webview shell

Fastest UI development (React/Svelte, reuse Cinny/Sable components), and Aurora
proves a Rust-SDK-in-WASM client can be O(1) with ~80 MB *heap*. But on Linux the
webview is WebKitGTK: additional processes, 150–350 MB typical for a chat app, GPU
and Wayland quirks, and a second memory allocator. It directly contradicts the
core goal. Keep as an optional *second* frontend if the core is UI-agnostic.

### F. Existing clients — buy/build/contribute instead

| Client | Stack | SSS | Beeper | Idle RAM | Verdict |
|---|---|---|---|---|---|
| gomuks | Go + mautrix-go + web | ✗ (v2) | ✅ best | ~31 MB backend (measured), + UI | closest existing answer; web UI |
| Fractal | Rust + GTK4 + rust-sdk | ✗ (v2) | ✅ works | ~200–350 MB (est.) | what the user runs; slow at scale |
| Nheko | C++/Qt, mtxclient, libolm | ✗ | ✅ works | ~150–300 MB | libolm crypto, infrequent releases |
| Element X | Rust SDK + Kotlin/Swift | ✅ | ✅ | mobile-tuned | **no desktop app** (explicitly mobile-only) |
| Cinny | TS/React, Tauri | ✗ | ✅ | 300–500 MB (webview) | light-ish web client |
| Sable v2 | Rust SDK (WASM) + Svelte, Electron/Tauri | ✅ (experimental) | ? | webview-bound | proof the Rust core scales |
| Beeper Desktop | Electron + matrix-js-sdk | n/a | ✅ | 1–3 GB | the thing we are replacing |

---

## 5. Comparison table

Scores: ●●● strong, ●●○ adequate, ●○○ weak/risk.

| | A. Rust+SDK-UI+GTK4 | B. Fork Fractal | C. iced/Slint | D. Go+gomuks | E. Tauri/webview |
|---|---|---|---|---|---|
| Idle RAM, ~500 rooms (est.) | **180–280 MB** | 220–350 MB | 150–250 MB | 300–600 MB (backend+web UI) | 350–600 MB |
| Idle RAM, 4000 rooms (est.) | **280–420 MB** | 400 MB+ (v2 sync) | 250–400 MB | 500 MB+ (v2 sync) | 500 MB+ |
| Cold start, warm cache | **0.6–1.5 s** | 2–5 s | 0.5–1.5 s | 2–10 s (v2) | 2–4 s |
| Startup on cold install | **fast (SSS)** | slow (v2 full sync) | fast with SSS | slow (v2 full sync) | slow |
| Large-list scrolling | ●●● `GtkListView` | ●●● | ●●○ (manual virtualisation in iced) | ●●● (web) | ●●● (DOM) |
| E2EE maturity | ●●● (Element X crypto) | ●●● | ●●● (same SDK) | ●●● (mautrix-go) | ●●● |
| Beeper compatibility | ●●○ (SSS ✅, `/relations` gap) | ●●○ (v2) | ●●○ | ●●● (Beeper-aware) | ●●○ |
| Beeper-specific features | ●○○ (build) | ●○○ | ●○○ | ●●● (done) | ●○○ |
| Dev velocity to v1 | ●●○ | ●●● (then stalls) | ●○○ | ●●● (web UI) | ●●● |
| Native GNOME feel / a11y | ●●● | ●●● | ●○○ (iced: none) | ●○○ (if web) | ●○○ |
| Cross-platform | ●●○ | ●●○ | ●●● | ●●○ | ●●● |
| Dependency/API risk | ●●○ (`matrix-sdk-ui` churn) | ●●○ (upstream drift) | ●●● | ●●○ (one maintainer) | ●●○ (WebKitGTK) |

---

## 6. Memory model (what the numbers mean)

Measured anchors:

| Anchor | Value | Source |
|---|---|---|
| gomuks backend, idle, 0 accounts | **30.8 MB RSS**, 12 threads | measured here, v26.10, 2026-11-14 |
| GTK4 hello world | 98 MB RSS; 65 MB private / 105–133 MB PSS; **33 MB with `GSK_RENDERER=cairo`** | [gtk4-rs#1732](https://github.com/gtk-rs/gtk4-rs/issues/1732), [HN](https://news.ycombinator.com/item?id=49224809) |
| Rust GUI framework + 100k-row grid | iced 88, egui 107, Slint 120, Tauri 121 (main only), xilem 130 MiB | [report](https://goldstrikearch.github.io/rust-gui-desktop-ecosystem-state/report/16-data-grid-results.md) |
| Element Web idle / peak | 187 MB / ~2.2 GB reported by power user | [HN](https://news.ycombinator.com/item?id=44393011) |
| Aurora (Rust SDK in WASM, web) | ~80 MB heap, O(1) UI, ~2 s load | [HN comment](https://news.ycombinator.com/item?id=44393011) |

Model for option A on a 500-room account:

```
GTK4 + libadwaita + theme + fonts     60–90 MB   (shared PSS mostly)
matrix-sdk runtime + stores           25–40 MB
room list (500 entries + state meta)  15–40 MB
crypto (sessions for ~500 rooms)      10–30 MB
open timelines (2–3 × ~40 items)      20–50 MB
media thumbnails (LRU, capped)        20–60 MB
misc (tokio, glib, gstreamer lazy)    20–30 MB
-----------------------------------------------
total                                170–340 MB, centre ~230 MB
```

For 4000 rooms, room-list and state metadata grow roughly linearly (+80–120 MB);
`RoomListService`'s dynamic limit keeps *widgets* flat, not the model. This is
still 5–10× smaller than Electron and, importantly, **bounded**.

Things that will blow the budget if not designed in: keeping a live `Timeline`
per room (never do this), unbounded media cache, `GtkListView` without recycling,
and the matrix-sdk "linked chunks grow over time" issue
([#6485](https://github.com/matrix-org/matrix-rust-sdk/issues/6485), open).

---

## 7. Recommendation and rationale

**Outcome:** the greenfield Rust + `matrix-sdk` choice and the UI-agnostic core (point 5)
held. The UI became Rune (ADR 0001), not GTK4 (point 3), and sync is classic `/sync`
because Beeper's SSS returns only a handful of rooms (point 1). The original text follows
as history.

*Original recommendation:* **Choose A. Rust + `matrix-sdk-ui` + GTK4/libadwaita. Greenfield,
with Fractal as a code donor.**

Rationale, in order of weight:

1. **It is the only option that fixes the actual complaint.** The user's pain is
   not "Rust vs Go" or "GTK vs Qt", it is that a bridge-heavy Beeper account is a
   pathological Matrix account (thousands of rooms, thousands of puppet users,
   constant churn). Simplified Sliding Sync is the protocol-level answer, Beeper
   supports it, and `matrix-sdk-ui` is the only mature implementation that ships
   with a room list + timeline designed for it. gomuks and Fractal are both v2.
2. **E2EE is not a feature you can be "good enough" at.** `matrix-sdk-crypto` is
   the only implementation with Element X's production track record on
   Beeper-scale accounts, invisible-crypto flows included.
3. **GTK4 matches the target environment** (GNOME/Wayland, libadwaita, AT-SPI,
   portals, GStreamer, glycin) and its memory floor, while real, is mostly shared
   PSS on a GNOME desktop — and it is *not worse* than the Rust-native toolkits in
   measured framework baselines.
4. **Greenfield beats forking** because the fork's architecture is the problem,
   and because 89k LOC of someone else's GTK app is a bigger learning cost than
   porting the ~10 modules we actually need. Fractal stays useful as reference.
5. **A UI-agnostic core is the hedge.** Put Matrix logic in a core crate (now `booplet-core`)
   (no GTK types). If cross-platform or a web/mobile frontend later matters, add a
   Slint/iced/WASM frontend against the same core — this is exactly how gomuks
   (Go) and Sable (WASM) stay portable, and it costs little to design in now.

**License:** AGPL-3.0-or-later. It is compatible with reusing Fractal code
(GPL-3.0) *and* gomuks code (AGPL-3.0), which is worth more than permissive
licensing for a one-person project.

### Proposed shape (history; actual layout: `crates/{core,cli,ui-model,ui-rune}`)

```
beeper-lite/
  crates/core/        # no UI deps; owns Client, SyncService, RoomListService,
                      # timeline handles, Beeper custom events, login (JWT+password),
                      # search, notifications, settings persistence
  crates/core-model/  # plain data types crossing the UI boundary (RoomSummary,
                      # TimelineRow, Sender, BridgeInfo) + diff enums
  crates/gtk/         # adw::Application, NavigationSplitView, GtkListView models,
                      # composer, media widgets, verification dialogs, tray/portals
  crates/beeper/      # com.beeper.* parsing, JWT login, send-status, per-msg profile
```

Rules that keep it fast:
* Exactly one `SyncService`; never one client per account view.
* At most 2–3 live `Timeline`s (focused room, thread, search preview); everything
  else is a room-list row.
* Room list and timeline are `gio::ListModel`s; apply `VectorDiff` batches
  (`splice`) rather than rebuilding.
* Images: `glycin` + LRU thumbnail cache with a hard byte cap; never decode on the
  main loop.
* Network/tokio work off-thread; UI mutations marshalled via `glib` channels.
* Persist room-list cache (`add_cached_list`) so first frame is cached content.

---

## 8. What we would give up (be honest)

* We will **not** match Beeper's feature surface in v1: local bridge management
  (on-device WhatsApp/Signal) is Beeper-app-internal (`com.beeper.local_bridge_state`,
  Desktop API). A clone talks to the same homeserver, so cloud/self-hosted bridges
  work, but "connect WhatsApp from inside the app" is out of scope unless we
  integrate Beeper's Desktop API (which requires Beeper Desktop to be running —
  pointless for a lightweight client).
* `matrix-sdk-ui` may lag Beeper-specific niceties; expect to write raw-event
  handling for per-message profiles and link previews.
* No `timestamp_to_event` (jump-to-date) on Beeper.
* Thread pagination needs the `/relations` workaround (§3.3).

---

## 9. Key risks and mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Beeper's SSS implementation is incomplete (e2ee extension, room-list ranges) → decryption gaps or missing rooms | Medium | High | Spike §10.1 with a real account *before* UI work. Fallback: sync v2 + `RoomListService`-style local windowing, or gomuks backend. |
| `/relations` missing breaks thread pagination | High (confirmed) | Medium | Use `/threads`; ship threads read-mostly in v1. |
| `matrix-sdk-ui` API churn breaks builds | High | Medium | Pin git rev; wrap behind `core` trait; budget a rebase day per quarter. |
| Beeper changes/breaks the private email-code login | Medium | Medium | Support `m.login.password` as primary fallback; keep login isolated in `crates/beeper`. |
| Large-account memory creep (linked chunks, caches) | Medium | High | Bench with 4000-room fixture; cap media cache; drop idle timelines; add RSS regression test in CI. |
| GTK4 memory floor disappoints on non-GNOME setups | Low–Med | Low | Document `GSK_RENDERER=cairo`; measure PSS not RSS. |
| Solo-dev scope creep (calls, widgets, bridge manager) | High | High | v1 = text+media+reactions+replies+receipts+E2EE+search. No calls, no widgets. |
| Cross-platform demand later | Medium | Medium | UI-agnostic core from day one. |

---

## 10. Two-week spike plan (do this before committing)

1. **Beeper connectivity spike (3 days).** Log in with `org.matrix.login.jwt`
   (email code) and with `m.login.password`. Start `SyncService` against
   `matrix.beeper.com`. Log every non-2xx. Confirm: room count matches Beeper
   Desktop, `e2ee` extension works (decrypt a bridged WhatsApp/Telegram room), key
   backup restores, verification completes.
2. **Scale measurement (2 days).** Use the real account; measure RSS after 10 min
   idle with all rooms loaded, cold-start time with warm cache, and scroll
   smoothness in a 10k-event room. Compare with Fractal and Beeper Desktop on the
   same account.
3. **`/relations` workaround (1 day).** Prove thread pagination via `/threads`
   or document the v1 limitation.
4. **Beeper event rendering (2 days).** Render `com.beeper.per_message_profile`,
   `com.beeper.linkpreviews`, `com.beeper.message_send_status` from raw content in
   a `GtkListView` timeline.
5. **GTK shell skeleton (2 days).** `adw::NavigationSplitView` + recycled
   `GtkListView` for rooms and timeline, driven by `core-model` diffs, with the
   room-list cache warm. Measure first-frame time.
6. **Go/no-go.** If (1) fails badly → fall back to option D (gomuks backend + GTK
   frontend over RPC). If (2) exceeds ~400 MB at 500 rooms → revisit Slint/iced.

---

## 11. Sources

Beeper / protocol
* Beeper bridge-manager (hungryserv C-S API caveat): https://github.com/beeper/bridge-manager
* Hungryserv talk (architecture, per-user instances, roomserv): https://raw.githubusercontent.com/sumnerevans/hungryserv-presentation/master/hungryserv-presentation.pdf
* MSC4186 (accepted 2026-06): https://github.com/matrix-org/matrix-spec-proposals/pull/4186
* Sliding sync proxy sunset / native SS guidance: https://matrix.org/blog/2024/11/14/moving-to-native-sliding-sync/
* Beeper Desktop API (local, requires Beeper Desktop): https://developers.beeper.com/desktop-api/
* Live probes of `matrix.beeper.com` (`/versions`, `/sync`, endpoint matrix): §3.2

matrix-rust-sdk
* `SyncService` docs ("requires MSC4186, otherwise 404 M_UNRECOGNIZED"): https://matrix-org.github.io/matrix-rust-sdk/matrix_sdk_ui/sync_service/struct.SyncService.html
* Sliding-sync flag check: https://github.com/matrix-org/matrix-rust-sdk/blob/main/crates/matrix-sdk/src/sliding_sync/client.rs
* Room list dynamic limit (4000-room accounts): https://github.com/matrix-org/matrix-rust-sdk/pull/2557
* Timeline lazy loading: https://github.com/matrix-org/matrix-rust-sdk/pull/4632
* Linked-chunk memory growth (open): https://github.com/matrix-org/matrix-rust-sdk/issues/6485
* FFI is sliding-sync-only (context): https://github.com/matrix-org/matrix-rust-sdk/issues/6348
* Thread pagination via `/relations`: `crates/matrix-sdk/src/room/messages.rs`

Clients
* Fractal source (sync v2 at `src/session/mod.rs`, matrix-sdk-ui for timeline, 88.9k LOC): https://gitlab.gnome.org/World/fractal
* Fractal 14 release notes (room-list perf): https://gitlab.gnome.org/World/fractal/-/releases/14
* gomuks (Beeper-aware; v2 sync in `pkg/hicli/sync.go`): https://github.com/gomuks/gomuks
* gomuks Beeper login (private API): https://github.com/gomuks/gomuks/blob/main/web/src/api/beeper.ts
* gomuks docs: https://docs.mau.fi/gomuks/
* Beepy gomuks guide (large-account sync workaround): https://ardangelo.github.io/beepy-ppa/docs/beepy-gomuks.html
* Koushi (Tauri + Rust SDK, SyncService/RoomListService reference): https://github.com/shinaoka/koushi-matrix
* Sable v2 (Rust SDK in WASM): https://github.com/SableClient/sable-next
* Nheko (Qt/C++, libolm): https://github.com/Nheko-Reborn/nheko
* Client comparison / "no Element X desktop": https://matrixdocs.github.io/docs/clients/comparison

Toolkits / UI
* Rust GUI ecosystem 100k-row grid benchmark (RSS + virtualisation matrix): https://goldstrikearch.github.io/rust-gui-desktop-ecosystem-state/report/16-data-grid-results.md
* Relm4 maintainer call: https://github.com/Relm4/Relm4/issues/783 ; 0.11 release: https://github.com/Relm4/Relm4/blob/main/CHANGES.md
* GTK4 memory baseline + `GSK_RENDERER=cairo`: https://github.com/gtk-rs/gtk4-rs/issues/1732 , https://askubuntu.com/questions/1566199/
* GTK4 98 MB hello world / PSS measurements: https://news.ycombinator.com/item?id=49224809
* iced accessibility gap: https://github.com/iced-rs/iced/issues/552 , https://github.com/iced-rs/iced/pull/1849
* AccessKit adopters (egui, Slint, Xilem): https://accesskit.dev/
* Slint licensing: https://slint.dev/pricing
* iced table not virtualised / lazy widget: https://docs.rs/iced/latest/iced/widget/fn.lazy.html
