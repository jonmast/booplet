# New chat from the inbox: how Beeper starts a DM (booplet-k6o)

Question: the inbox `+` button should let the reader pick a network, find a
contact (a bridge contact list or a phone number / username typed in) and open
the existing DM — or create it through the bridge when the build may write.
This note records what the authoritative sources say, what is reachable from
this client, and the design that follows.

Sources are mautrix-go (the library Beeper's own bridges are built on) at
`main`, Beeper's bridge repositories, Beeper's Desktop API reference, and
routing probes against the live homeserver. Line references are to the files
as read on 2026-11-22.

---

## 1. What "start a DM" is, and who owns it

A Beeper account is one Matrix account plus N network logins. A DM with a
network person is a **portal**: a Matrix room a bridge owns, whose other member
is a ghost (`@telegram_123:beeper.com`). Creating one is therefore a *bridge*
operation, not a Matrix `create_room`: only the bridge knows the remote chat
identity, and the room has to be registered in the bridge's database.

bridgev2 splits that into three optional network interfaces
([`bridgev2/networkinterface.go`](https://github.com/mautrix/go/blob/main/bridgev2/networkinterface.go)):

| Interface | Method | Purpose |
|---|---|---|
| `ContactListingNetworkAPI` | `GetContactList(ctx)` | the user's address book, as resolve results |
| `UserSearchingNetworkAPI` (extends `IdentifierResolvingNetworkAPI`) | `SearchUsers(ctx, query)` | remote user search by name |
| `IdentifierResolvingNetworkAPI` | `ResolveIdentifier(ctx, identifier, createChat)` | phone/email/username → ghost, and with `createChat` the portal |
| `GhostDMCreatingNetworkAPI` | `CreateChatWithGhost(ctx, ghost)` | fast path when the identifier is already a ghost id |

`ResolveIdentifier`'s result carries `Ghost`, `UserInfo`, `UserID` and — when
creating — `Chat *CreateChatResponse {PortalKey, Portal, PortalInfo,
DMRedirectedTo, FailedParticipants}` (`ResolveIdentifierResponse` /
`CreateChatResponse` in the same file). `DMRedirectedTo` exists because some
networks (Instagram business accounts, SMS aliases) deliver the DM to a
different remote user than the one looked up.

Each connector declares what it supports in
`NetworkGeneralCapabilities.Provisioning`
(`ProvisioningCapabilities` / `ResolveIdentifierCapabilities`, same file):

```go
type ResolveIdentifierCapabilities struct {
    CreateDM       bool `json:"create_dm"`
    LookupPhone    bool `json:"lookup_phone"`
    LookupEmail    bool `json:"lookup_email"`
    LookupUsername bool `json:"lookup_username"`
    AnyPhone       bool `json:"any_phone"`   // DM any number without a lookup
    ContactList    bool `json:"contact_list"`
    Search         bool `json:"search"`
}
```

The **capabilities endpoint is the only honest way to decide what to offer**
per network; the flags are not uniform and several are surprising (Google
Messages can DM any number but cannot look one up; Slack can search but not
list contacts).

## 2. The provisioning HTTP API (bridgev2 §3)

Routes, from [`bridgev2/matrix/provisioning.go`](https://github.com/mautrix/go/blob/main/bridgev2/matrix/provisioning.go)
`ProvisioningAPI.Init`, mounted under the bridge's `provisioning.prefix`
(default `/_matrix/provision`):

```
GET  /v3/whoami
GET  /v3/capabilities
GET  /v3/login/flows
POST /v3/login/start/{flowID}
POST /v3/login/step/{loginProcessID}/{stepID}/{stepType}
POST /v3/login/step/{loginProcessID}/{stepID}/cancel
POST /v3/login/client_http/{loginProcessID}/{txnID}/{reqID}
GET  /v3/login/client_websocket/{loginProcessID}/{streamID}
POST /v3/login/cancel/{loginProcessID}
POST /v3/logout/{loginID}
GET  /v3/logins
GET  /v3/contacts
POST /v3/search_users
GET  /v3/resolve_identifier/{identifier}
POST /v3/create_dm/{identifier}
POST /v3/create_group/{type}
POST /v3/profile
...
```

The four that matter here:

### 2.1 `GET /v3/capabilities`

Returns the network's `ProvisioningCapabilities` JSON verbatim
(`GetCapabilities` handler → `net.GetCapabilities().Provisioning`):

```json
{"resolve_identifier": {"create_dm": true, "lookup_phone": true,
                        "lookup_email": false, "lookup_username": false,
                        "any_phone": false, "contact_list": true, "search": false},
 "group_creation": {"group": {"type_description": "a group chat", ...}},
 "image_pack_import": true}
```

### 2.2 `GET /v3/contacts`

`provisionutil.GetContactList`
([`bridgev2/provisionutil/listcontacts.go`](https://github.com/mautrix/go/blob/main/bridgev2/provisionutil/listcontacts.go)):

```json
{"contacts": [
  {"id": "1234567890@s.whatsapp.net", "name": "Jane Doe",
   "avatar_url": "mxc://beeper.com/abc", "identifiers": ["+14155550123"],
   "mxid": "@whatsapp_1234567890:beeper.com",
   "dm_room_mxid": "!room:beeper.com"}
]}
```

* `contact_list: false` on the capability makes the handler answer
  `M_UNRECOGNIZED` with `"This bridge does not support listing contacts"`.
* A contact with no portal yet simply has no `dm_room_mxid`. That field is the
  **existing-DM signal**: if it is present, the client opens that room and does
  not touch the bridge's create path at all.
* `avatar_url` is an mxc URI; `mxid` is the resolved ghost.

### 2.3 `GET /v3/resolve_identifier/{identifier}`

`provisionutil.ResolveIdentifier(ctx, login, identifier, createChat=false)`
([`bridgev2/provisionutil/resolveidentifier.go`](https://github.com/mautrix/go/blob/main/bridgev2/provisionutil/resolveidentifier.go)):

* 200 with the same body shape as a contact (`id`, `name`, `avatar_url`,
  `identifiers`, `mxid`, and `dm_room_mxid` when a DM already exists).
* 404 `M_NOT_FOUND` `"Identifier not found"` when the connector returns nil.
* 400 `FI.MAU.NOT_LOGGED_IN` when the login has no client.
* The identifier is URL-path encoded. Before asking the network, the bridge
  tries `Matrix.ParseGhostMXID`: a Matrix ghost id (`@whatsapp_123:beeper.com`)
  resolves through `GhostDMCreatingNetworkAPI` without a remote lookup.

### 2.4 `POST /v3/create_dm/{identifier}`

Same handler, `createChat=true` (`doResolveIdentifier` → 201 when
`resp.JustCreated`, i.e. **the bridge created the portal room in this call**,
200 when the portal already existed). `dj_room_mxid` (= `dm_room_mxid`) is the
room to open either way. This is the one write in the whole flow: it may create
a remote conversation and a Matrix room, and some networks send a message
request.

`create_dm` refuses with `M_UNRECOGNIZED` when
`resolve_identifier.create_dm` is false.

### 2.5 Authentication and login selection

`AuthMiddleware` in the same file:

* `Authorization: Bearer <token>`, where the token is either the bridge's
  `provisioning.shared_secret` **or** — when `provisioning.allow_matrix_auth`
  is on — a **Matrix access token**. A Matrix token is verified with
  `/_matrix/client/v3/account/whoami` against the bridge's homeserver
  (`checkMatrixAuth`) and cached for 5 minutes; an `openid:`-prefixed token is
  verified through federation instead.
* `?user_id=<mxid>` names the Matrix user whose bridges are being addressed.
  With Matrix-token auth the query parameter is what the token is checked
  against, so it is mandatory.
* `?login_id=<loginID>` selects the login on multi-login bridges; without it
  `GetLoginForRequest` uses the user's **default login** and answers
  `FI.MAU.NOT_LOGGED_IN` when there is none. A non-existent login is a 404
  `M_NOT_FOUND` `"Login not found"`.

The Beeper UI surfaces the same two identifiers: a bridge id and a login id
(`com.beeper.bridge_state`, §2.1 of
[`02-beeper-protocol.md`](02-beeper-protocol.md)).

### 2.6 The legacy (bridgev1) shape

The cloud iMessage bridge is not bridgev2. Its
[`provisioning.go`](https://github.com/beeper/imessage/blob/main/provisioning.go)
mounts:

```
GET  /v1/resolve_identifier/{identifier}
POST /v1/start_chat          (body carries the handle/identifier)
```

Its middleware only accepts `provisioning.shared_secret` (a Matrix token is
*not* accepted), and it compares `?user_id=` with the Matrix user. Treat v1 as
a separate dialect; a v1 network cannot be listed (there is no contacts
endpoint) and cannot be driven with the session token.

## 3. Which networks support what

From each connector's `GetCapabilities` (all read 2026-11-22):

| Network | Bridge | `create_dm` | phone | email | username | contacts | search | Source |
|---|---|---|---|---|---|---|---|---|
| WhatsApp | mautrix/whatsapp | ✓ | ✓ | | | ✓ | | `pkg/connector/capabilities.go` `WhatsAppGeneralCaps` |
| Signal | mautrix/signal | ✓ | ✓ | | ✓ | ✓ | | `signalGeneralCaps` |
| Telegram | mautrix/telegram | ✓ | ✓ | | ✓ | ✓ | ✓ | `generalCaps` |
| Google Messages / SMS | mautrix/gmessages | ✓ | ✗ (DM any number: `AnyPhone`) | | | ✗ (no pagination) | | `generalCaps`, `LookupPhone: false, AnyPhone: true, ContactList: false` |
| Meta (Facebook/Instagram) | mautrix/meta | ✓ | | | | ✗ | ✓ | `metaGeneralCaps` |
| Slack | mautrix/slack | ✓ | | ✗ | | ✗ (needs pagination) | ✓ | `SlackConnector` caps |
| iMessage cloud | beeper/imessage (v1) | `/v1/start_chat` | phone/email handles | | | ✗ (no endpoint) | | `provisioning.go` |

Consequences for the dialog:

* **Contacts list ≠ identifier resolve.** WhatsApp/Signal/Telegram have both.
  Slack/Meta have *search only*. Google Messages has neither list nor lookup
  but accepts **any phone number** for `create_dm`. iMessage v1 has resolve by
  handle.
* The UI must ask the bridge's `/v3/capabilities` and then show: a contact list
  when `contact_list`, a "resolve this phone/username" action when one of the
  lookup flags (or `any_phone`), a name search when `search`. A network with
  none of them gets a reason, not a dead search field.
* `dm_room_mxid` decides "open the existing DM" vs "create".

## 4. How Beeper's own clients do it, and what is reachable here

### 4.1 The official client surface is the Desktop API

Beeper Desktop exposes a local REST API (`http://localhost:23373`, Bearer token
from Settings → Developers) that is the *client* contract for exactly this
feature:

* `GET /v1/accounts/{accountID}/contacts/list` — cursor-paged merged contact
  list (added in Beeper v4.2.557).
* `GET /v1/accounts/{accountID}/contacts/search` — contact search
  (`ContactSearchResponse` in [`desktop-api-js/api.md`](https://github.com/beeper/desktop-api-js/blob/main/api.md)).
* `POST /v1/chats/start` — "Resolve a user/contact and open a direct chat.
  **Reuses and returns an existing direct chat when one is found.**" Body:
  `{accountID, user: {id?, email?, fullName?, phoneNumber?, username?},
  allowInvite?, messageText?}`; returns the `Chat` (added in v4.2.808).

That is the product behaviour to copy: prefer an existing DM, resolve the best
identifier from what the user typed, and let the platform decide whether an
invite/first message is required. Beeper Desktop does this **server-side**; its
own Matrix session never calls a bridge.

### 4.2 What a Matrix session can reach (measured)

The live account's homeserver is `matrix.beeper.com` (hungryserv). Probed
2026-11-22, unauthenticated, to separate "route exists but needs auth" from
"route does not exist" (a known route answers `M_MISSING_TOKEN`):

| Request | Result |
|---|---|
| `GET matrix.beeper.com/_matrix/client/v3/account/whoami` | 401 `M_MISSING_TOKEN` (control: route exists) |
| `GET matrix.beeper.com/_matrix/provision/v3/capabilities` | 404 `M_UNRECOGNIZED` |
| `GET matrix.beeper.com/_matrix/provision/v3/login/flows` | 404 `M_UNRECOGNIZED` |
| `GET matrix.beeper.com/_matrix/provision/whatsapp/v3/capabilities` | 404 `M_UNRECOGNIZED` |
| `GET matrix.beeper.com/_matrix/app/provision/v3/capabilities` | 404 `M_UNRECOGNIZED` |
| `GET api.beeper.com/_matrix/provision/v3/capabilities` | 404 `Not Found` |
| `GET api.beeper.com/whoami` | 401 (control: route exists) |
| `GET api.beeper.com/v1/chats/start` | 404 `Not Found` |
| `GET api.beeper.com/v1/contacts` | 404 `Not Found` |

Reading: **there is no client-facing bridge-provisioning route on
matrix.beeper.com, and api.beeper.com's client API is not the Desktop API.**
Provisioning is mounted on each *bridge's* appservice router and reached by
whatever process hosts that bridge (Beeper's backend; `bbctl proxy` for
self-hosted bridges over the appservice websocket —
[`cmd/bbctl/proxy.go`](https://github.com/beeper/bridge-manager/blob/main/cmd/bbctl/proxy.go)).
A Matrix client on the cloud account cannot call it.

So Booplet addresses provisioning **per bridge, by configuration**: a base URL
plus the session's Matrix access token, which bridgev2 accepts when the bridge
runs with `allow_matrix_auth` (the same mechanism `bbctl`/Beeper use). Against
a Beeper-hosted account with no configured base the dialog must say so instead
of pretending; the mock build exercises the full flow, and the write build is
the user's to verify against a bridge that exposes one.

### 4.3 What this means in code

* **Reads** (capabilities, contacts, resolve) are ordinary GETs. They are
  compiled into `live` and cannot mutate the account — a resolve may make the
  bridge cache a ghost, but it never creates a portal room.
* **`POST /v3/create_dm` is a write**: it creates a Matrix room and can send a
  message request on the remote network. It lives in
  `ui-model/src/live_write.rs` only, and `scripts/check-readonly.sh` refuses the
  provisioning create spellings (`create_dm`, `/create_group`, `start_chat`)
  anywhere else.
* The dialog opens `dm_room_mxid` when the bridge already knows one (both from
  the contact list and from the resolve response) — no write at all in the
  common case where the DM exists.
* Configuration: `BEEPER_PROVISION_BASE` (one bridge) or
  `BEEPER_PROVISION_BASE_<BRIDGE>` (e.g. `BEEPER_PROVISION_BASE_WHATSAPP`), each
  the bridge's provisioning root (`http://127.0.0.1:29331/_matrix/provision`).
  The Matrix session token is the bearer; `?user_id=` is the account's own MXID
  and `?login_id=` the login from `com.beeper.bridge_state`.

## 5. Test strategy

* Wire shapes and HTTP are tested against a **local mock HTTP server** (a
  `std::net::TcpListener` in the test, loopback only) — the same loopback-only
  rule as `MatrixMockServer` in `ui-model/tests/live_write.rs`. Assertions are
  on method, path, query (`login_id`, `user_id`), `Authorization`, and the
  parsed responses: contacts, resolve 200, resolve 404, create_dm 201.
* The dialog is pure state (`ui-model/src/new_chat.rs` + `ui-rune/src/new_chat.rs`)
  with mock contacts per network, so filtering, keyboard, existing-DM
  detection, and the read-only refusal are in-process tests on the mock.
* No test opens a socket to anything but loopback; no test runs the write build
  against the real account.

## 6. Follow-ups this leaves open

* Group creation (`POST /v3/create_group/{type}`) — the capability payload is
  in the same response; out of scope here.
* ~~Contact avatars need a contact-keyed media path (the current avatar pipeline
  is chat-keyed); the dialog paints the seeded initials avatar.~~ Landed in
  booplet-ta9: `avatar_url` rides `Contact.avatar` through the shared media
  pipeline, the dialog plans one square fetch per row, the textures stay in the
  shared cache, and a missing picture keeps the initials.
* A Beeper Desktop-API compatibility layer (`/v1/chats/start`) would let the
  live cloud account start DMs without a per-bridge base. That is a much
  larger piece of the "Desktop API shaped model" in
  [`02-beeper-protocol.md`](02-beeper-protocol.md) §8.20.
