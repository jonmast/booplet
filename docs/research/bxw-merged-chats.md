# booplet-bxw — merged chats: how Beeper stores a merge

Research 2026-11-22. Starting point was
[`02-beeper-protocol.md`](02-beeper-protocol.md) §4.10 (written 2026-11-14);
everything below either confirms or extends it.

## TL;DR

- Public sources establish the **server API** and the **client-facing model**, but
  **not the Matrix event/account-data shape** that represents a merge.
- `POST /_matrix/client/unstable/com.beeper.chatmerging/merge` creates a **real
  Matrix room** (the response is a create-room response, i.e. a room id), with
  the member room ids in the request. `split` is given that merged room id and
  returns the new room ids. The merged room "holds no messages of its own".
- `merge.defaultChatID` (which network a reply goes to) is explicitly
  **per-device** in the Desktop API and the Beeper help FAQ, so it is *not*
  expected to sync; the merge membership itself does sync across devices.
- No public repo contains a `com.beeper.chatmerging` *event type*: mautrix-go
  only has the HTTP request/response structs, and `beeper/synapse` has no
  chatmerging code. The likely home is hungryserv's database (closed source),
  possibly with a Matrix-visible marker we cannot see without a capture.
- **Conclusion:** a capture from the user's account is required before
  implementing. The safest capture is a small read-only CLI addition (or a raw
  read-only `/sync` dump) that prints account-data and state event *types* for a
  merged chat and its members. Details below.

## What is publicly known

### Server endpoints (authoritative)

From `mautrix/go`, which ships the request structs for tooling:

```go
// requests.go:582
type ReqBeeperMergeRoom struct {
    NewRoom ReqCreateRoom `json:"create"`
    Key     string        `json:"key"`
    Rooms   []id.RoomID   `json:"rooms"`
    User    id.UserID     `json:"user_id"`
}

// requests.go:591
type BeeperSplitRoomPart struct {
    UserID  id.UserID     `json:"user_id"`
    Values  []string      `json:"values"`
    NewRoom ReqCreateRoom `json:"create"`
}
type ReqBeeperSplitRoom struct {
    RoomID id.RoomID `json:"-"`
    Key    string    `json:"key"`
    Parts  []BeeperSplitRoomPart `json:"parts"`
}
```

- <https://github.com/mautrix/go/blob/main/requests.go#L582-L603>
- Client methods: `BeeperMergeRooms` / `BeeperSplitRoom`
  <https://github.com/mautrix/go/blob/main/client.go#L3131-L3141>
- Responses: `type RespBeeperMergeRoom RespCreateRoom` and
  `RespBeeperSplitRoom { RoomIDs map[string]id.RoomID }`
  <https://github.com/mautrix/go/blob/main/responses.go#L769-L773>

Three facts follow directly:

1. **The merged chat is a room.** The merge response is `RespCreateRoom`
   (`room_id`), and split takes `rooms/{roomID}/split` — so the merged entity
   has a Matrix room id, and `create` is passed through so the client can name
   it / set its avatar.
2. **Membership is passed explicitly** (`rooms: [...]`), and split's `values`
   strings are what the server uses to partition the merge. The server must
   persist that mapping; the client is not expected to recompute it.
3. **The key** (`key`) is an idempotency/grouping token, not a room id.

### Client-facing model (Desktop API)

`beeper/desktop-api-js` `src/resources/chats/chats.ts`:

```ts
merge?: {              // present on the merged (container) chat
  chatIDs: string[];   // member chats grouped by this merged chat
  defaultChatID?: string; // per-device; absent = most recently active member
};
mergedIntoChatID?: string; // on a member chat: the merged chat's id
```

- <https://github.com/beeper/desktop-api-js/blob/main/src/resources/chats/chats.ts>
  (the `Chat` interface, ~lines 330-430)
- Same model in Go/Python SDKs: `ChatMerge{ChatIDs, DefaultChatID}` in
  <https://github.com/beeper/desktop-api-go/blob/main/chat.go>.
- Chat listing semantics: *"A merged chat holds no messages of its own — read
  messages from the member chats, and send either to a member directly or to
  the merged chat ID to route automatically."* Clients list the merged chat and
  hide chats carrying `mergedIntoChatID`.

### User-facing semantics (Beeper help)

<https://help.beeper.com/en_US/beeper-plus/merge-chats-getting-started-guide>:

- merged chat = one inbox row, combined unread badge, Mark as Read applies to
  all members, pin/labels apply to the merged chat;
- combined timeline ordered by timestamp with network indicators; one combined
  read receipt and one unread divider (placed above the earliest unread message
  across members);
- send network: defaults to the most recently active member; after an outgoing
  message Beeper may switch back to the default chat after 30 minutes;
- **"Do Merged Chats sync across devices? Yes"**, but the **default chat network
  does not sync** ("you must set your preferred Default Chat … on each app").

This is the acceptance behaviour in booplet-bxw, and it confirms that the
merge membership is server-side state, while `defaultChatID` is local.

## What is *not* public

Searches that came up empty (as of 2026-11-22):

- `mautrix/go`: no `com.beeper.chatmerging` or merged-chat event type in
  `event/type.go`, `event/beeper.go`, `event/accountdata.go`, `event/state.go`;
  only the HTTP structs above.
- `beeper/synapse` (`beeper` branch): no chatmerging/merge module — its only
  Beeper-specific storage is notification counts
  (`synapse/storage/databases/main/beeper.py`).
- `beeper/desktop-api-{js,go,python}`: types/docs only; no storage or Matrix
  event mapping.
- Beeper Desktop/Android/iOS are closed source; no third-party client
  (SwiftBeeper, gomuks) implements merged chats, so there is no reference
  reader to copy.

Therefore **we cannot say from public sources whether a merge is visible to a
plain Matrix client** as room state / room account data, or whether it only
exists in hungryserv's database and is projected through the Desktop API
(which Booplet does not speak).

Two candidate models, both consistent with the API:

| Model | Where the link lives | Consequence for Booplet |
|---|---|---|
| A. Matrix-visible | merged room carries `com.beeper.*` room account data (e.g. `{key, rooms:[...]}`) and/or each member carries `{merged_into: "!merged"}`; could also be room state | Booplet can read merges from `/sync`; implement as soon as the type is known |
| B. Server-only | hungryserv keeps the mapping; clients learn it only via Desktop API `GET /v1/chats` | A pure Matrix client cannot see merges made elsewhere; Booplet would need either the Desktop API or its own merge store (and merges would not sync back) |

Given Beeper Desktop/mobile historically speak Matrix, model A is more likely,
but this must be verified, not assumed.

## Capture plan (read-only; the user runs it)

Agents must not run the live client. The user can capture with one of:

### Option 1 — extend the read-only CLI (preferred)

`booplet inspect` already has read-only building blocks:
`report.rs::account_data_stats` (counts of known inbox event types) and
`dump_rooms` (`report.rs:1482`). Add a diagnostic that, for a room id:

1. prints every **state event type + state_key** the local store knows for the
   room (`m.room.create` content is the most important: look for a custom
   `type` such as `com.beeper.chatmerging`);
2. prints every **room account-data type** with a truncated/redacted content —
   matrix-sdk exposes per-type reads (`Room::account_data`,
   `matrix-sdk/src/room/mod.rs:1549`); for a discovery dump, issue a raw
   `GET /_matrix/client/v3/sync?timeout=0` through the existing session and
   iterate `rooms.join[*].account_data.events` / `state.events`, printing only
   `type`, `state_key` and content for `com.beeper.*`;
3. does the same for each candidate member room.

Run it on: (a) one merged chat's container room, (b) both member rooms, (c) one
never-merged DM on the same networks as a control. The delta is the merge
representation.

Raw fallback if adding code is not wanted: with a *throwaway* access token, a
read-only `GET /_matrix/client/v3/sync?timeout=0&filter={"room":{"account_data":{"limit":100}}}`,
then grep the JSON for `com.beeper` — never print message bodies.

### What to look for

- a room account data or state type containing the **other room ids** or the
  merge `key` (model A);
- `m.room.create` `content.type` / `content["com.beeper.*"]` on the container;
- whether member rooms receive a pointer (`merged_into`) or the container only;
- whether the container room appears in `/sync` at all, and whether it is
  excluded from the inbox by an existing flag (`com.beeper.exclude_from_timeline`,
  `com.beeper.room_type.v2`, or a new one);
- `m.room.member`/power levels of the container (can the user send there, or is
  it a virtual room whose send is routed by the server?).

Write the findings back into this doc (or a follow-up) with the exact types and
a redacted sample.

## Implementation sketch once the shape is known

1. **Model** (`crates/core`): parse the merge event(s) into
   `Merge { container_room_id, members: Vec<RoomId> }` plus the reverse
   `merged_into`. Cache per sync, like `features`/`inbox`.
2. **Inbox**: hide rows whose room is a member when a container exists; show the
   container row with the members' network icons stacked, combined unread count,
   pin/labels from the container. Merged container rows must not show up as an
   empty room.
3. **Timeline**: on open, build the container view by merging member timelines
   by `origin_server_ts` (keep each event's own room id for network badges, read
   receipts and reply targets). Reuse `live.rs`'s per-room timeline fan-out;
   don't fabricate a room.
4. **Composer**: network selector = member rooms; remember the last-used member
   **locally** (matches Beeper's per-device `defaultChatID`), default to the
   member of the most recent event. Sending goes to the chosen member room with
   that room's own send path.
5. **Merge/unmerge**: these are writes and belong in the live-send/live-write
   gated code (`booplet-sr9`): `POST com.beeper.chatmerging/merge` and
   `.../rooms/{id}/split` via the raw client, since matrix-sdk has no typed
   helper. Guard behind the usual feature gate and `check-readonly.sh`.

If the capture shows model B (no Matrix-visible link), the honest options are:
(a) implement client-side grouping by `com.beeper.bridge.identifiers`
(phone/email, see `02-beeper-protocol.md` §3.6) as a v1 that does **not** match
the acceptance criterion of seeing mobile-created merges, or (b) add a Desktop
API reader later. Do not invent a local merge format that pretends to sync.
