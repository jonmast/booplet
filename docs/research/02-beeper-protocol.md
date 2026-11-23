# 02 — What a third-party client must implement to be "Beeper-native"

Research compiled 2026-11-14. All claims link to primary sources (Beeper/mautrix/gomuks
source, live probing of `matrix.beeper.com`, Beeper developer docs, Beeper help center).

**TL;DR** Beeper is *not* a protocol. It is:

1. a normal Matrix homeserver (`matrix.beeper.com`, internally "hungryserv") with a
   handful of extra unstable endpoints and `/versions` flags,
2. a fleet of mautrix **bridgev2** appservices that puppet your remote accounts,
3. a set of **`com.beeper.*` conventions** layered on top of Matrix — global/room
   account data, room state, message-content extensions, and to-device events.

"Feeling like Beeper" is 80% correctly interpreting those `com.beeper.*` conventions and
20% implementing the bridge-management/login UI. A generic Matrix client technically
works (it syncs and sends) but shows management-room spam, no account list, no per-network
spaces, no delivery ticks, no "archive"/"low priority" semantics, and no way to add a network.

---

## Table of contents

- [0. Architecture and mental model](#0-architecture-and-mental-model)
- [1. Authentication, recovery code and session verification](#1-authentication-recovery-code-and-session-verification)
- [2. Bridge / account management](#2-bridge--account-management)
- [3. Room and chat metadata](#3-room-and-chat-metadata)
- [4. Message-level extensions](#4-message-level-extensions)
- [5. Sync protocol support (what the server actually offers)](#5-sync-protocol-support-what-the-server-actually-offers)
- [6. Official Beeper APIs and SDKs](#6-official-beeper-apis-and-sdks)
- [7. Quirks generic clients hit](#7-quirks-generic-clients-hit)
- [8. Must-have / Should-have / Nice-to-have](#8-must-have--should-have--nice-to-have)
- [Appendix A — event type index](#appendix-a--event-type-index)
- [Appendix B — source index](#appendix-b--source-index)

---

## 0. Architecture and mental model

```
            ┌─────────────────────────────┐
  you ─────►│  matrix.beeper.com          │◄──── bridges (cloud or bbctl self-hosted)
            │  ("hungryserv" per-user HS) │      Telegram / WhatsApp / Signal / …
            │  + Synapse for federation   │
            └─────────────────────────────┘
                     ▲            ▲
      Client-Server API      api.beeper.com (login, whoami, bridgebox)
```

- Beeper runs **one hungryserv instance per user** for bridge traffic; Synapse handles
  federation. hungryserv implements only part of the C-S API
  ([bbctl README](https://github.com/beeper/bridge-manager), [hungryserv talk](https://raw.githubusercontent.com/sumnerevans/hungryserv-presentation/master/hungryserv.pdf)).
- Every network login becomes a **bridge login** on an appservice; every remote chat
  becomes a Matrix room with **ghost users** (`@telegram_12345:beeper.com` style).
- On-device ("local") bridges use IDs prefixed `local-` and rooms on `*.beeper.local`.
- Client-facing extras live under `/_matrix/client/unstable/com.beeper.*`, plus
  account data / state events named `com.beeper.*`.

**Self-hosted bridge caveat (matters for us):** "hungryserv does not implement the entire
Matrix client-server API, so it's possible some bridges won't work"
([bridge-manager README](https://github.com/beeper/bridge-manager)).

---

## 1. Authentication, recovery code and session verification

### 1.1 The real login flow (email + code → JWT → Matrix login)

This is what Beeper Desktop, Beeper Android/iOS, `bbctl`, and gomuks all do. Three HTTP
calls against `api.beeper.com`, then one against `matrix.beeper.com`.

All three `api.beeper.com` calls carry a *fixed public* bearer token — it is not a secret,
it is a "this is a third-party client" marker:

```http
Authorization: Bearer BEEPER-PRIVATE-API-PLEASE-DONT-USE
Content-Type: application/json
```

**Step 1 — start a login request**

```http
POST https://api.beeper.com/user/login
{}

200 {"request": "<request-id>", "type": [...], "expires": "..."}
```

**Step 2 — send the email**

```http
POST https://api.beeper.com/user/login/email
{"request": "<request-id>", "email": "you@example.com",
 "appType": "bbctl", "onlyExistingAccounts": true}
```

`appType` is a free-form client identifier (`bbctl`, `gomuks`, …);
`onlyExistingAccounts: true` prevents accidental signup. Beeper emails a **6-digit code**.

**Step 3 — submit the code, receive a JWT**

```http
POST https://api.beeper.com/user/login/response
{"request": "<request-id>", "response": "123456",
 "appType": "bbctl", "onlyExistingAccounts": true}

200 {"token": "<JWT>", "whoami": { ... }}
```

Wrong codes return **HTTP 403** with `{"error": "...", "retries": N}` — surface "N retries
left" rather than a generic failure.

Sources: [`beeper/chat-adapter-matrix/scripts/get-access-token.ts`](https://github.com/beeper/chat-adapter-matrix/blob/main/scripts/get-access-token.ts),
[`bridge-manager/api/beeperapi/login.go`](https://github.com/beeper/bridge-manager/blob/main/api/beeperapi/login.go),
[gomuks `web/src/api/beeper.ts`](https://github.com/tulir/gomuks/blob/main/web/src/api/beeper.ts),
[`0xdevalias/poc-beeper-password-reset`](https://github.com/0xdevalias/poc-beeper-password-reset).

**Step 4 — exchange the JWT for a Matrix access token**

```http
POST https://matrix.beeper.com/_matrix/client/v3/login
{
  "type": "org.matrix.login.jwt",
  "token": "<JWT>",
  "device_id": "MYCLIENTDEVICE",
  "initial_device_display_name": "beeper-lite on linux"
}

200 {"access_token": "...", "user_id": "@you:beeper.com", "device_id": "MYCLIENTDEVICE"}
```

Verified live — the homeserver advertises exactly one JWT flow:

```console
$ curl -s https://matrix.beeper.com/_matrix/client/v3/login
{"flows":[{"type":"org.matrix.login.jwt"},
          {"type":"m.login.password"},
          {"type":"m.login.application_service"}]}
```

Homeserver discovery is trivial: `matrix.<domain>` for `beeper.com`,
`beeper-staging.com`, `beeper-dev.com`; `api.<domain>` for the API.
gomuks hard-codes the same pattern with a regex
(`/^https:\/\/matrix\.(beeper(?:-dev|-staging)?\.com)$/`)
([`LoginScreen.tsx`](https://github.com/tulir/gomuks/blob/main/web/src/ui/login/LoginScreen.tsx),
[`BeeperLogin.tsx`](https://github.com/tulir/gomuks/blob/main/web/src/ui/login/BeeperLogin.tsx)).

`GET /.well-known/matrix/client` returns only `m.homeserver` (no sliding-sync proxy entry,
no identity server).

**Devices:** always send a stable `device_id` + human `initial_device_display_name`.
Beeper treats each login as a device; users see and verify them individually.

### 1.2 Fallbacks

- **Password login** (`m.login.password`, `m.id.user`) works if the user ever set a
  password (Beeper does not ask for one at signup; Element/`poc-beeper-password-reset`
  can set it). Same `/login` endpoint.
- **`POST /_matrix/client/v1/login/get_token`** is the clean way to mint an additional token
  for a component (e.g. a notifier). Check `GET /_matrix/client/v3/capabilities` →
  `m.get_login_token.enabled` before relying on it (the unauthenticated `GET /login`
  response doesn't list it).
- **`/account/password`** uses UIA with a `org.matrix.login.jwt` stage — i.e. the JWT can
  also authorise password changes. See the PoC above.
- gomuks/`bbctl` both ship a "use an existing access token" path for people who pasted one
  out of Beeper Desktop's developer settings.

### 1.3 Recovery code, cross-signing and key backup

Beeper's "Recovery Code" is a **standard Matrix SSSS recovery key**, not a Beeper
invention: *"A real Recovery Code is 12 groups of 4 letters and numbers"*
([help.beeper.com](https://help.beeper.com/en_US/troubleshooting/reset-secure-storage-recovery-code-restore)).
That is the base58 48-char Matrix recovery key, just grouped for humans.

What a new session must do (all standard C-S API, no Beeper extensions):

1. **Log in** → you get an unverified device. Encrypted rooms will show
   "unable to decrypt" until this is done. Beeper is explicit: *"Sending and receiving
   messages via Beeper to your chat network accounts depend on this verification step"*
   ([How to verify a Beeper app](https://help.beeper.com/how-to-verify-a-beeper-app)).
2. **Read SSSS metadata**
   - `GET /_matrix/client/v3/user/{userId}/account_data/m.secret_storage.default_key` → `{"key": "<keyId>"}`
   - `GET .../account_data/m.secret_storage.key.{keyId}` → `{"algorithm":"m.secret_storage.v1.aes-hmac-sha2","iv":…,"mac":…}`
3. **Derive the key** from the recovery code (base58 decode → 32-byte AES key) and verify
   the MAC (HKDF-SHA256 with info = `m.secret_storage.v1.aes-hmac-sha2`).
4. **Unlock the cross-signing secrets** from account data
   (`m.cross_signing.master`, `m.cross_signing.self_signing`, `m.cross_signing.user_signing`,
   each stored encrypted under the SSSS key in `m.secret_storage.key.*`).
5. **Publish device keys and self-sign the new device** with the self-signing key:
   `POST /_matrix/client/v3/keys/upload`, then `POST /_matrix/client/v3/keys/signatures/upload`
   with a signature over your own device. This is what makes other Beeper clients show
   your new session as verified.
6. **Restore the megolm backup**: `GET /_matrix/client/v3/room_keys/version`
   (algorithm `m.megolm_backup.v1.curve25519-aes-sha2`), decrypt the backup key from SSSS
   secret `m.megolm_backup.v1`, then `GET /room_keys/keys?version=N` and import sessions.
   Without this, old history stays unreadable forever — Beeper's own docs say the recovery
   code is the *only* copy of this key
   ([FAQ](https://www.beeper.com/faq)).

Alternatively **emoji/SAS verification against another verified device** (to-device
`m.key.verification.*`) achieves 4–5 without the recovery code.

Reference implementations to copy:
[`mautrix-go/crypto/ssss`](https://github.com/mautrix/go/tree/main/crypto/ssss) +
[`crypto/verificationhelper`](https://github.com/mautrix/go/tree/main/crypto/verificationhelper);
the Swift client's UX is literally *email → code → (if `isVerified == false`) recovery key*
([`BeeperSignInModel.swift`](https://github.com/SilverMarcs/SwiftBeeper/blob/main/App/Views/Onboarding/BeeperSignInModel.swift)).

**Flow to copy in the UI:** after JWT login, call `GET /account/whoami` and check
cross-signing/backup state; if the device isn't verified, show the recovery-code screen
(with a "lost your key?" escape hatch that resets encryption — which **logs out every
network login**, per Beeper's help docs).

### 1.4 Beeper-specific crypto details worth knowing

| Thing | Detail | Source |
|---|---|---|
| `com.beeper.room_key.ack` | to-device event the *client* gets after uploading keys, letting a bridge delete its outbound megolm session (`{room_id, session_id, first_message_index}`) | [`event/beeper.go`](https://github.com/mautrix/go/blob/main/event/beeper.go) |
| `com.beeper.original_room_id` | on encrypted events; allows decrypting after a room-ID reroute (`*.local` rooms) | [`crypto/decryptmegolm.go`](https://github.com/mautrix/go/blob/main/crypto/decryptmegolm.go) |
| `com.beeper.max_age_ms` / `com.beeper.max_messages` / `com.beeper.is_scheduled` | megolm rotation hints in `m.room.encryption` | [`event/encryption.go`](https://github.com/mautrix/go/blob/main/event/encryption.go) |
| `com.beeper.internal_error`, `com.beeper.master_key_not_trusted` | verification cancel codes | [`event/verification.go`](https://github.com/mautrix/go/blob/main/event/verification.go) |
| `com.beeper.metadata` | extra fields on SSSS key metadata | [`crypto/ssss/types.go`](https://github.com/mautrix/go/blob/main/crypto/ssss/types.go) |
| `com.beeper.floe.v1` | attachment encryption scheme variant | [`crypto/attachment`](https://github.com/mautrix/go/blob/main/crypto/attachment/attachments.go) |

**Invisible crypto:** Beeper bridges use end-to-bridge encryption where ghost messages are
encrypted by the *bridge bot's* device. Clients must not warn on "encrypted by a different
device than the sender" for ghosts
([e2be docs](https://docs.mau.fi/bridges/general/end-to-bridge-encryption.html)).

---

## 2. Bridge / account management

### 2.1 How the client learns which accounts exist — `com.beeper.bridge_state`

This is the single most important undocumented contract. Every Beeper-native client builds
its account switcher and per-network status from a **global account data event** named
`com.beeper.bridge_state` (verified in a working third-party Beeper client that mirrors
Beeper's data model; the content is derived from the appservice bridge-state API in §2.3):

```jsonc
// GET /_matrix/client/v3/user/{userId}/account_data/com.beeper.bridge_state
{
  "bridges": {
    "hungryserv": {                       // the Matrix account itself
      "bridgeState": { "stateEvent": "RUNNING" },
      "remoteState": { /* … */ }
    },
    "whatsapp": {
      "bridgeState": { "stateEvent": "RUNNING" },
      "remoteState": {
        "1": {                            // bridge login ID
          "state_event": "CONNECTED",     // TRANSIENT_DISCONNECT | BAD_CREDENTIALS | …
          "remote_profile": {
            "name": "Jane Doe",
            "avatar": "mxc://beeper.com/…",
            "username": "janedoe"
          }
        }
      }
    },
    "slackgo": { "bridgeState": { "stateEvent": "RUNNING" }, "remoteState": { … } }
  }
}
```

Discovered in a third-party Beeper client that mirrors the official data model — see
[`SwiftBeeper/Matrix/internal/dispatch/accounts.go`](https://github.com/SilverMarcs/SwiftBeeper/blob/main/Matrix/internal/dispatch/accounts.go)
(`bridgeStateEventType = "com.beeper.bridge_state"`, comment *"matches the
com.beeper.bridge_state account data event"*).

Notes:
- `bridges` keys are **bridge IDs**: `hungryserv` (the Matrix account), `whatsapp`,
  `telegram`, `discordgo`, `slackgo`, `gmessages`, `imessage`/`imessagego`, `meta`,
  `linkedin`, `twitter`, `googlechat`, `gvoice`, `signal`, and `local-*` for on-device.
  Full list: [Beeper bridge type identifiers](https://github.com/cameronaaron/beeperdash/blob/main/main.py).
- Slack-style multi-workspace bridges key accounts as `slackgo.TEAM-USER`
  ([Desktop API `Account` docs](https://github.com/beeper/desktop-api-js/blob/main/src/resources/accounts/accounts.ts)).
- **Only show bridges whose `bridgeState.stateEvent == "RUNNING"`**, and skip logins whose
  `state_event` is `DELETED` / `LOGGED_OUT` — that is exactly what the reference client does.
- `remote_profile` gives the account's own display name/avatar/handle for the account
  switcher.
- Bridge *icons* are not in this event. The reference client maps bridge ID → name locally
  and falls back to the bridge bot's avatar; rooms carry `m.bridge` with
  `protocol.avatar_url` if you want the canonical network icon.

### 2.2 Server-side view: `api.beeper.com/whoami`

`bbctl` (and any server-side tool) uses the richer HTTP API instead:

```http
GET https://api.beeper.com/whoami
Authorization: Bearer <matrix access token>

200 {
  "user": {
    "bridges": {
      "whatsapp": {
        "version": "v0.11.1",
        "configHash": "…",
        "otherVersions": [{"name":"…","version":"…"}],
        "bridgeState": {
          "username": "…", "bridge": "whatsapp",
          "stateEvent": "RUNNING",       // STARTING|UNCONFIGURED|RUNNING|BRIDGE_UNREACHABLE
          "source": "bridge", "createdAt": "…",
          "reason": "", "info": {}, "isSelfHosted": false, "bridgeType": "whatsapp"
        },
        "remoteState": { "<loginID>": { "state_event": "CONNECTED", … } }
      },
      "hungryserv": { … }
    },
    "hungryserv": { … },
    "asmuxData": {"login_token": "…"}
  },
  "userInfo": {
    "username": "…", "email": "…", "fullName": "…",
    "isAdmin": false, "isUserBridgeChangesLocked": false, "isFree": false,
    "supportRoomId": "!…:beeper.com", "useHungryserv": true,
    "bridgeClusterId": "…", "analyticsId": "…",
    "hungryUrl": "…", "hungryUrlDirect": "…"
  }
}
```

Source: [`bridge-manager/api/beeperapi/whoami.go`](https://github.com/beeper/bridge-manager/blob/main/api/beeperapi/whoami.go).

A token here is also what `bbctl` stores after login; **this endpoint is the fastest way to
validate a pasted access token** (401 = dead).

### 2.3 Bridge-state vocabulary

`BridgeStateEvent` values a client must render (from
[`bridgev2/status/bridgestate.go`](https://github.com/mautrix/go/blob/main/bridgev2/status/bridgestate.go)):

| State | Meaning | UI |
|---|---|---|
| `STARTING`, `UNCONFIGURED` | bridge process starting / not set up | grey |
| `RUNNING` | bridge healthy | — |
| `CONNECTING` | remote login connecting | spinner |
| `BACKFILLING` | importing history | progress |
| `CONNECTED` | healthy | green |
| `TRANSIENT_DISCONNECT` | temporary network blip, auto-retries | amber, no CTA |
| `BAD_CREDENTIALS` | needs re-login (`user_action: RELOGIN`) | red, "Reconnect" |
| `UNKNOWN_ERROR` | needs attention (`user_action: RESTART`/`OPEN_NATIVE`) | red |
| `LOGGED_OUT` | deliberately logged out | "Connect" |
| `BRIDGE_UNREACHABLE` | appservice down | red |

Also: `UserActionOpenNative = "OPEN_NATIVE"`, `UserActionRelogin = "RELOGIN"`,
`UserActionRestart = "RESTART"`; error states carry a human `message` and a `ttl`
(3600s error / 21600s success).

The pipeline that produces this is: Beeper's backend POSTs
`/_matrix/app/com.beeper.bridge_state?user_id=<mxid>` at the bridge (authenticated with the
appservice `hs_token`), the bridge replies
`{"bridge_state": {"state_event": "RUNNING", …}, "remote_states": {"<loginID>": {"state_event": "CONNECTED", …}}}`
([mautrix-python `get_bridge_state`](https://github.com/mautrix/python/blob/main/mautrix/bridge/bridge.py)),
which Beeper then republishes as the client-facing `com.beeper.bridge_state` account data in
§2.1. `bbctl`/self-hosted bridges can post their own state with
`POST https://api.{domain}/bridgebox/{username}/bridge/{name}/bridge_state`
(`{stateEvent, reason, info, isSelfHosted, bridgeType}`).

### 2.4 Logging in to a new network (provisioning)

Bridges built on **bridgev2** expose a provisioning API mounted at `/_matrix/provision`
on the bridge/appservice. Exact routes
([`bridgev2/matrix/provisioning.go`](https://github.com/mautrix/go/blob/main/bridgev2/matrix/provisioning.go)):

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
POST /v3/backfill/{roomID}
POST /v3/view_limited_media/{eventID}
GET  /v3/poll_results/{eventID}
GET|POST /v3/image_pack/import
GET  /v3/image_pack/list
POST /v3/resolve_media/{eventID}
DELETE /v3/direct_media_keys/{mediaID}
```

**Exact wire protocol** (verified against `provisioninglogin.go`):

```http
GET /_matrix/provision/v3/login/flows
→ 200 {"flows": [{"id": "fi.mau.telegram.qr", "name": "QR code", "description": "…"}]}

POST /_matrix/provision/v3/login/start/{flowID}          # optionally ?login_id=<existing>
→ 200 {
    "login_id": "c9k3…",          // the login process ID used in later paths
    "type": "display_and_wait",   // user_input | cookies | client_http | display_and_wait | webauthn | complete
    "step_id": "fi.mau.telegram.qr",
    "txn_id": "d1f2…",            // for safe retries
    "instructions": "Scan this QR code…",
    "display_and_wait": { "type": "qr", "data": "tg://login?token=…" }
    // or "user_input": {"fields":[{…}]} | "cookies": {"url":…, "fields":[…]}
    // or "webauthn": {…} | "client_http": {…} | "complete": {"login_id":…}
  }

POST /_matrix/provision/v3/login/step/{login_id}/{step_id}/{step_type}?txn_id={txn}
  user_input / cookies  → body is a flat {"<fieldID>": "<value>", …}
  webauthn              → body is the raw WebAuthn JSON
  display_and_wait      → empty body (just poll; the bridge advances when the user scans)
→ 200  same shape as the start response (next step, or "complete")

POST /_matrix/provision/v3/login/step/{login_id}/{step_id}/cancel?txn_id={txn}   # "back"
POST /_matrix/provision/v3/login/cancel/{login_id}                              # abort flow
```

Login processes time out after **30 minutes**. Error codes to handle:
`FI.MAU.BRIDGE.TOO_MANY_LOGINS` (403), `FI.MAU.BRIDGE.LOGIN_CANCELLED` /
`FI.MAU.BRIDGE.LOGIN_TIMED_OUT` / `FI.MAU.BRIDGE.LOGIN_ALREADY_FINISHED` (410),
`M_NOT_FOUND` (bad `login_id`).

Step types (from [`bridgev2/login.go`](https://github.com/mautrix/go/blob/main/bridgev2/login.go)):

| Step type | Payload | UI |
|---|---|---|
| `user_input` | `fields[]` of `{id, type, label, placeholder, initialValue, optional}` | form (phone, code, password, 2FA) |
| `cookies` | `url`, `expectedFinalURLRegex`, `extractJS`, `userAgent`, `fields[]` of `{id, name, type: cookie\|header\|local_storage}` | embedded browser or cookie import |
| `display_and_wait` | `{type:'qr', data}` \| `{type:'emoji', imageURL}` \| `{type:'code', data}` \| `{type:'nothing'}` | show QR, then poll `POST …/display_and_wait` until it advances |
| `client_http` | bridge asks **you** to make HTTP calls for it via `/v3/login/client_http/{login_id}/{txnID}/{reqID}` | transparent proxy while a flow runs |
| `webauthn` | WebAuthn challenge | passkey/security-key login |
| `complete` | `{login_id, …}` | done — account now appears in `com.beeper.bridge_state` |

The Desktop API wraps all of this as `LoginSession.status`
(`waiting_for_input|waiting_for_cookies|waiting_for_display|complete|cancelled|failed`) +
`currentStep` — a good display model to copy
([`bridges.ts`](https://github.com/beeper/desktop-api-js/blob/main/src/resources/bridges/bridges.ts)).

**Logout / reconnect:** `POST /v3/logout/{loginID}` (`{loginID}` may be `all`), or the
Desktop API's `POST /v1/bridges/{bridgeID}/logins/{loginID}/remove` with `removeScopes:
["current-device"|"all-devices"]`. For `BAD_CREDENTIALS`, re-run the same flow with
`POST /v3/login/start/{flowID}?login_id={existing}` — the bridge passes it as an
`Override` to the connector so the login is re-bound instead of duplicated; the old login is
logged out automatically if the flow completes with a different ID.

**Where the provisioning URL comes from:** for cloud bridges Beeper proxies this; for
self-hosted bridges it's the URL in the appservice registration that `bbctl proxy` tunnels
over a websocket (`bbctl` explicitly notes third-party bridges rarely implement Beeper's
appservice websocket protocol —
[README](https://github.com/beeper/bridge-manager)). For a Beeper-lite client, treat it as
*"bridge base URL + `/_matrix/provision`"*, discovered per-bridge from your own config.

### 2.5 Management rooms and bridge bots

- Each login gets a **management room** — a DM with `@<bridge>bot:beeper.com` where bridge
  status notices and `!command`s appear. In bridgev2 these notices carry a raw
  `"fi.mau.bridge_state": {…}` field on the `m.notice`
  ([`bridgev2/bridgestate.go`](https://github.com/mautrix/go/blob/main/bridgev2/bridgestate.go)).
- Config `bridge_status_notices: none|errors|all` controls volume.
- Bridge bots advertise themselves via profile extras:
  `com.beeper.bridge.is_bridge_bot: true`, `com.beeper.bridge.service`,
  `com.beeper.bridge.network`, `com.beeper.bridge.identifiers`, `com.beeper.bridge.remote_id`
  (`BeeperProfileExtra` in [`event/beeper.go`](https://github.com/mautrix/go/blob/main/event/beeper.go);
  written by [`bridgev2/matrix/connector.go`](https://github.com/mautrix/go/blob/main/bridgev2/matrix/connector.go) `BeeperUpdateProfile`).
- **A Beeper-native client hides management rooms from the inbox** (put them behind
  "Chat networks → <network> → Advanced", or filter on
  `com.beeper.exclude_from_timeline` / bot membership). Generic clients show them as chats —
  see §7.

---

## 3. Room and chat metadata

### 3.1 Network identification of a room

Every bridged room has an `m.bridge` state event (legacy alias `uk.half-shot.bridge`),
state key = bridge instance/protocol ID:

```jsonc
{
  "bridgebot": "@telegrambot:beeper.com",
  "creator": "@you:beeper.com",
  "protocol": {
    "id": "telegram",
    "displayname": "Telegram",
    "avatar_url": "mxc://beeper.com/…",     // ← network icon
    "external_url": "https://telegram.org"
  },
  "network": { "id": "…", "displayname": "…" },   // optional
  "channel": {
    "id": "-1001234567890",
    "displayname": "Family",
    "avatar_url": "mxc://…",
    "external_url": "https://t.me/…",
    "com.beeper.message_request": false,          // ← message request pending
    "com.beeper.user_blocked": false              // ← user blocked on remote
  },
  "com.beeper.room_type": "dm",                   // legacy
  "com.beeper.room_type.v2": "dm"                 // "dm" | "group_dm" | "personal_filtering_space"
}
```

Source: `BridgeEventContent` / `BridgeInfoSection` in
[`event/state.go`](https://github.com/mautrix/go/blob/main/event/state.go), populated in
[`bridgev2/portal.go`](https://github.com/mautrix/go/blob/main/bridgev2/portal.go) (~4650).
`com.beeper.room_type` values come from `database.RoomType` (`dm`, `group_dm`, ``).

### 3.2 A space per network login

Bridgev2 creates a **personal filtering space** per login:

- name `"Telegram (jane)"`, topic `"Your Telegram bridged chats - jane"`
- avatar = network icon
- `m.bridge` with `channel.id = "__personal_filtering_space__"`,
  `com.beeper.room_type.v2 = "personal_filtering_space"`
- room type `m.space`, bot PL 9001 / user PL 50, user invited
- deterministic room ID via `com.beeper.local_room_id`

([`bridgev2/space.go`](https://github.com/mautrix/go/blob/main/bridgev2/space.go))

Beeper's UI uses that space as the **network sidebar** — that's why "network icons on the
left" works. Disable with `personal_filtering_spaces: false`.

### 3.3 Per-room feature advertisement — `com.beeper.room_features`

**This is the "why does Beeper grey out the edit button but Element doesn't" event.** A
room state event (same state key as `m.bridge`) by which a bridge declares exactly which
compose actions and message types the network supports, with a 5-value support scale
(`-2` rejected, `-1` dropped, `0` unsupported, `1` partial, `2` full):

```jsonc
// com.beeper.room_features, state_key "telegram"
{
  "id": "base64url-hash",           // stable ID for dedupe
  "formatting": {"bold": 2, "italic": 2, "inline_code": 2, "spoiler": 2, "color.foreground": 1},
  "file": {
    "m.image":  {"mime_types": {"image/*": 2}, "caption": 2, "max_size": 10485760},
    "m.video":  {"mime_types": {"video/*": 2}, "max_duration": 60},
    "org.matrix.msc3245.voice": {"mime_types": {"audio/ogg": 2}},
    "m.sticker": {"mime_types": {"image/*": 2}},
    "fi.mau.gif": {"mime_types": {"image/gif": 2}}
  },
  "state": {"m.room.name": {"level": 2}, "m.room.topic": {"level": 2},
            "m.room.avatar": {"level": 2}, "com.beeper.disappearing_timer": {"level": 2}},
  "member_actions": {"invite": 2, "kick": 1, "ban": 0, "leave": 2, "revoke_invite": 0},
  "max_text_length": 4096,
  "poll": 2, "poll_end": 2, "poll_max_options": 10, "poll_option_max_length": 100,
  "thread": 0, "reply": 2,
  "edit": 2, "edit_max_count": 0, "edit_max_age": 172800,
  "delete": 2, "delete_for_me": true, "delete_max_age": 172800, "delete_hide_placeholder": false,
  "disappearing_timer": {"types": ["after_read","after_send"], "timers": [86400000, 604800000]},
  "reaction": 2, "reaction_count": 1, "allowed_reactions": ["👍","❤️"], "custom_emoji_reactions": false,
  "read_receipts": true, "typing_notifications": true,
  "archive": true, "mark_as_unread": true,
  "delete_chat": true, "delete_chat_for_everyone": false,
  "block_user": true, "no_unblock": false, "report_spam": true,
  "message_request": {"accept_with_message": 0, "accept_with_button": 2}
}
```

Full field-by-field reference (written *for client authors*): 
[`mautrix/go/event/capabilities.d.ts`](https://github.com/mautrix/go/blob/main/event/capabilities.d.ts);
Go struct in [`event/capabilities.go`](https://github.com/mautrix/go/blob/main/event/capabilities.go).

**Rule:** for a feature whose entry is absent, treat it as level `-2` for `file` types and
`0` for everything else. Clients must check `> 0` before offering the action. Only
`m.room.name`, `m.room.topic`, `m.room.avatar` are guaranteed to be listed in `state`;
`m.room.member` is governed by `member_actions`.

This is *the* differentiator between Beeper and a generic Matrix client: Beeper renders
"Edit" disabled for WhatsApp after 15 min, hides threads on Telegram, offers
"Delete for me" only where supported, and restricts reactions to `allowed_reactions`.

### 3.4 Inbox state: archive / low priority / pin / mute / unread

Beeper's inbox categories are **three different Matrix mechanisms**, which is why generic
clients get them wrong. Authoritative mapping (from a working Beeper client,
[`SwiftBeeper/.../chat_state.go`](https://github.com/SilverMarcs/SwiftBeeper/blob/main/Matrix/internal/dispatch/chat_state.go)):

| Beeper concept | Storage | Content |
|---|---|---|
| **Archive** | room account data **`com.beeper.inbox.done`** | `{"updated_ts": 1730000000000, "at_order": 123}` = archived; `{}` = unarchived |
| **Low priority** | room tag **`m.lowpriority`** in `m.tag` | `{}` (order optional) |
| **Pin** | room tag **`m.favourite`** | `{"order": 0.5}` — order is a float; Beeper computes `(last+1)/2` |
| **Mute** | room account data **`com.beeper.mute`** | `{"muted_until": -1}` forever, or unix-ms timestamp; `0`/absent = unmuted |
| **Marked unread** | room account data **`m.marked_unread`** | `{"unread": true, "ts": 1730000000000}` |
| **Read position** | `m.fully_read` + `m.read` (+ private `m.read.private`) | standard |

Semantics that are easy to get wrong:

- **Archive is not `m.lowpriority`.** A Beeper-native inbox groups *both* Archive and Low
  Priority into the "Archive" view (the reference client's `InArchive() = EffectiveArchived() || IsLowPriority`),
  but they are distinct flags and archiving/unarchiving **clears** `m.lowpriority`.
- **Marking unread un-archives** a chat if the `m.marked_unread.ts` is newer than
  `com.beeper.inbox.done.updated_ts` (`EffectiveArchived()`), and clearing the unread flag
  keeps the timestamp so it doesn't resurrect the archive.
- **Pin == favourite.** Same tag, shared with other Matrix clients. Multiple pins sort by
  `order`.
- **Mute also sets a homeserver push rule** (`global`/`room`/`{roomId}`, actions `[]`, then
  `…/enabled {"enabled": true}`) so notifications stop even for clients that ignore
  `com.beeper.mute`. Unmute deletes that rule; `M_NOT_FOUND` means already unmuted. Source: the
  reference client's `setRoomMuteRule`/`muteChat` in
  [`SwiftBeeper/Matrix/internal/dispatch/mute.go`](https://github.com/SilverMarcs/SwiftBeeper/blob/main/Matrix/internal/dispatch/mute.go).
  Booplet writes exactly this pair (`ui-model/src/live_write.rs::set_muted`).
- Hungryserv additionally offers a one-shot endpoint that updates all of it atomically:
  ```http
  PUT /_matrix/client/unstable/com.beeper.inbox/user/{userId}/rooms/{roomId}/inbox_state
  {"marked_unread": true,
   "done": {"at_delta": 0, "at_order": 123},
   "read_markers": {"m.read": "$evt", "m.read.private": "$evt", "m.fully_read": "$evt",
                    "com.beeper.allow_backward": true,
                    "com.beeper.read.extra": {…}, "com.beeper.fully_read.extra": {…}}}
  ```
  Gated by `/versions` flag **`com.beeper.inbox_state`**
  ([`client.go SetBeeperInboxState`](https://github.com/mautrix/go/blob/main/client.go),
  [`requests.go ReqSetBeeperInboxState`](https://github.com/mautrix/go/blob/main/requests.go)).
  Use the account-data route for portability; use this for atomicity.

### 3.5 DM detection

Three signals, in order of reliability:

1. `m.bridge` → `com.beeper.room_type.v2 == "dm"` (bridge knows the remote chat is 1:1).
2. `m.direct` account data (`{"@telegram_123:beeper.com": ["!room:beeper.com"]}`) —
   bridges keep this updated via double puppeting (`sync_direct_chat_list`).
   Standard clients use only this, hence "bridged DMs show up under Rooms".
3. **MSC4171 functional members** — `io.element.functional_members` state listing bridge
   bot/ghost service users, so name/avatar/hero computation ignores them
   ([`bridgev2/portal.go`](https://github.com/mautrix/go/blob/main/bridgev2/portal.go) ~2583).
   Without this the room name becomes "Telegram bridge bot, Jane".

A Beeper-native client should also use `com.beeper.bridge.is_network_bot` /
`is_bridge_bot` profile flags to drop service users from the member list and from DM heroes.

### 3.6 Names, avatars and ghosts

- Bridge sets `m.room.name`, `m.room.topic`, `m.room.avatar` for DMs only when
  `private_chat_portal_meta: true` (needed by clients without MSC4171). Otherwise rely on
  heroes + functional members.
- Ghost users have per-network display names/avatars via `m.room.member` (`displayname`,
  `avatar_url`), plus profile extras for contact matching:
  `com.beeper.bridge.identifiers` (phone/email), `com.beeper.bridge.remote_id`,
  `com.beeper.bridge.service`, `com.beeper.bridge.network`.
- Media avatars may be encrypted (`avatar_file` with `mxc` + `EncryptedFileInfo`) —
  see `BeeperPerMessageProfile.avatar_file` and `BeeperProfileExtra`.
- **Contact/avatar resolution across networks** is a Beeper UI feature (one person, many
  networks). Matrix side: group rooms by `com.beeper.bridge.identifiers` matches.

---

## 4. Message-level extensions

### 4.1 Outgoing status + remote delivery — `com.beeper.message_send_status`

Bridge posts a message event that *references* your event:

```jsonc
{
  "type": "com.beeper.message_send_status",
  "content": {
    "m.relates_to": {"rel_type": "m.reference", "event_id": "$yourEvent"},
    "status": "SUCCESS",                 // SUCCESS | PENDING | FAIL_RETRIABLE | FAIL_PERMANENT
    "reason": "m.foreign_network_error", // optional, see enum below
    "message": "User is not on Telegram",// user-facing (localised by bridge)
    "internal_error": "…",               // bug reports only, never show in UI
    "delivered_to_users": ["@telegram_123:beeper.com"],  // null ⇒ no delivery info ever
    "disappearing_timer": {"type": "after_read", "timer": 86400000},
    "relates_to_txn_id": "…", "last_retry": "$evt", "mutate_event_key": "…"
  }
}
```

Reason enum (`MessageStatusReason`): `m.event_not_handled`, `com.beeper.unsupported_event`,
`com.beeper.undecryptable_event`, `m.event_too_old`, `m.foreign_network_error`,
`m.no_permission`, `m.bridge_unavailable`.

Rendering rules:
- `SUCCESS` + `delivered_to_users` non-empty ⇒ **double tick (delivered)**; `SUCCESS`
  without it ⇒ single tick (sent). `delivered_to_users: null` explicitly means "never
  expect delivery info" (most networks) — show nothing.
- `PENDING` ⇒ clock; `FAIL_RETRIABLE` ⇒ retry affordance (`com.beeper.can_retry`, plus
  retry via `com.beeper.message_send_retry` `{original_event_id, retry_count}`);
  `FAIL_PERMANENT` ⇒ red "!" with `message`.
- Newest report wins, **except** a confirmed delivery sticks.
- `error` (deprecated) was shown to users by mistake; use `message` for users,
  `internal_error` only in logs.

Sources: [`event/beeper.go`](https://github.com/mautrix/go/blob/main/event/beeper.go),
[`bridgev2/messagestatus.go`](https://github.com/mautrix/go/blob/main/bridgev2/messagestatus.go),
reference consumer [`delivery_status.go`](https://github.com/SilverMarcs/SwiftBeeper/blob/main/Matrix/internal/dispatch/delivery_status.go).

Separately the bridge emits `com.beeper.message_send_status`-independent **read receipts**
on success when `matrix.delivery_receipts` is on (`SendReceipt(m.read)` from the bot), and
posts **message checkpoints** to `message_send_checkpoint_endpoint` with steps
`CLIENT → HOMESERVER → BRIDGE → DECRYPTED → REMOTE` and statuses
`SUCCESS|WILL_RETRY|PERM_FAILURE|UNSUPPORTED|TIMEOUT|DELIVERED|DELIVERY_FAILED`
([`status/messagecheckpoint.go`](https://github.com/mautrix/go/blob/main/bridgev2/status/messagecheckpoint.go)) —
useful for a "sending → bridged → delivered" debug panel.

### 4.2 Bundled link previews — `com.beeper.linkpreviews` (MSC4095)

The *bridge* fetches previews (it has the network session), so the client must render them
and must **not** run its own URL previewer:

```jsonc
"com.beeper.linkpreviews": [{
  "matched_url": "https://example.com/a",
  "og:url": "https://example.com/a",
  "og:title": "Title", "og:description": "…", "og:site_name": "Example",
  "og:type": "article",
  "og:image": "mxc://beeper.com/abc",
  "og:image:width": 1200, "og:image:height": 630, "og:image:type": "image/jpeg",
  "matrix:image:size": 123456,
  "matrix:image:blurhash": "LEHV6nWB2yk8…",
  "beeper:image:encryption": {"url":"mxc://…","key":{"kty":"oct","key_ops":["decrypt"],"alg":"A256CTR","k":"…","ext":true},"iv":"…","hashes":{"sha256":"…"},"v":"v2"},
  "beeper:image:encryption"  // omit ⇒ plain mxc
}]
```

Note `og:image` may be **encrypted** (`beeper:image:encryption`) — download, decrypt, then
render. gomuks handles exactly this
([`URLPreview.tsx`](https://github.com/tulir/gomuks/blob/main/web/src/ui/urlpreview/URLPreview.tsx)).
MSC: [MSC4095](https://github.com/matrix-org/matrix-spec-proposals/pull/4095).

### 4.3 Per-message profiles — `com.beeper.per_message_profile` (MSC4144)

Networks where a *different* person/identity sends within one room (Slack bots, Discord
webhooks, iMessage group SMS, Instagram business accounts):

```jsonc
"com.beeper.per_message_profile": {
  "id": "slack-USER123",
  "displayname": "Deploy Bot",
  "avatar_url": "mxc://…",       // or "avatar_file": {encrypted}
  "has_fallback": false
}
```

Clients **must prefer this over `m.room.member`** for the sender name/avatar of that one
event. `has_fallback: true` means the bridge already prefixed `Body` with
`"<Displayname>: "` and injected `<strong data-mx-profile-fallback>` HTML — strip it before
rendering, or you'll show the name twice. mautrix provides
`AddPerMessageProfileFallback` / `RemovePerMessageProfileFallback` /
`HTMLProfileFallbackRegex` for exactly this
([`event/beeper.go`](https://github.com/mautrix/go/blob/main/event/beeper.go)); gomuks
deletes `has_fallback` on the wire and strips the prefix in the TUI
([`hicli/sync.go`](https://github.com/tulir/gomuks/blob/main/pkg/hicli/sync.go)).

MSC: [MSC4144](https://github.com/matrix-org/matrix-spec-proposals/pull/4144);
account-data variant `fi.mau.msc4461.per_message_profiles.v3`.

### 4.4 Disappearing messages — `com.beeper.disappearing_timer`

Room default (state event, empty state key or bridge state key):

```jsonc
// com.beeper.disappearing_timer
{"type": "after_read", "timer": 86400000}   // type: after_read | after_read_by_recipient | after_send
{}                                          // = disabled
```

Per message: the same object appears in message content
(`"com.beeper.disappearing_timer": {...}`), and is echoed back on
`com.beeper.message_send_status` on success. Timer is in **milliseconds**. Capability
(`types`, `timers`, `omit_empty_timer`) comes from `room_features.disappearing_timer`.
`omit_empty_timer: true` tells clients to leave the field out entirely for "no timer"
(native rooms); bridges want `{}` so the remote sees "off".

### 4.5 Edits, deletes, redactions

- **Edit:** standard `m.replace` + `m.new_content` (MSC2676). Bridges enforce
  `edit_max_count` / `edit_max_age` from `room_features` — grey out the action yourself.
- **Delete for everyone:** `m.room.redaction` (or `PUT /rooms/{id}/send/m.room.redaction`
  per [MSC4169](https://github.com/matrix-org/matrix-spec-proposals/pull/4169), flagged
  `com.beeper.msc4169: true` on this server). Age limit `delete_max_age`.
- **Delete for me:** redaction with only local effect + `com.beeper.dont_render_redacted_placeholder: true`
  so clients that honour `delete_hide_placeholder` drop the tombstone from the timeline
  ([`event/message.go`](https://github.com/mautrix/go/blob/main/event/message.go),
  [`bridgev2/matrix/intent.go`](https://github.com/mautrix/go/blob/main/bridgev2/matrix/intent.go)).
- **Chat-level delete:** `com.beeper.delete_chat` message event with
  `{delete_for_everyone, from_message_request}`, plus
  `POST /_matrix/client/unstable/com.beeper.yeet/rooms/{roomId}/delete` for hard removal.

### 4.6 Reactions, replies, threads

- **Reaction:** `m.reaction` with `m.relates_to: {rel_type: "m.annotation", event_id, key}`.
  Beeper adds `com.beeper.reaction.shortcode` (`":custom_emoji:"`) when the reaction is a
  custom emoji from an image pack, and `com.beeper.bridged_emojis` on messages for remote
  emoji/sticker mappings. Read it or you'll render `mxc://…` as a reaction key.
- **Reply:** `m.in_reply_to` (`event_id`) in `m.relates_to`; rich fallback
  (`> <@user> …`) per spec. Beeper also supports **cross-room reply metadata**
  (`m.relates_to.room_id`; bridgev2 `cross_room_replies`, off by default).
- **Thread:** `rel_type: "m.thread"` with `is_falling_back`. Slack/Discord only
  (`room_features.thread`); use `com.beeper.broadcast_outside_thread: true` to also post to
  the main timeline when the source did.
- **Typing:** standard `m.typing` EDUs; `room_features.typing_notifications` gates it.
- **Read receipts:** standard `m.receipt`; remote read state comes from the bridge as
  receipts from ghost users. `room_features.read_receipts` gates the "Seen" UI.

### 4.7 Voice, stickers, polls, galleries, locations, calls

| Feature | Event shape | Notes |
|---|---|---|
| **Voice message** | `m.audio` + `"org.matrix.msc3245.voice": {}` (+ `org.matrix.msc3246.waveform` array) | the `room_features.file["org.matrix.msc3245.voice"]` entry is the *capability* key |
| **Sticker** | `m.sticker` (`body`,`url`/`file`,`info`) | plus `com.beeper.bridged_emojis` / MSC2545 image packs (`m.image_pack`, `m.image_pack.rooms`) |
| **Poll** | `org.matrix.msc3381.poll.start` / `.response` / `.end` (unstable) | results via provisioning `GET /v3/poll_results/{eventID}` when `poll_results_api` |
| **Gallery** | `dm.filament.gallery` with `items: [MessageEventContent]` | legacy Beeper multi-image; also `m.image` batches in one msgtype |
| **Location** | `m.location` (MSC3488) | `room_features.location_message` |
| **Call log** | `com.beeper.action_message` `{type:"call", call_type:"voice"\|"video"}` | render as a call entry, not a bubble |
| **Transcription** | `com.beeper.transcription` `{ "m.text": [...], "com.beeper.transcription.model": "…", "com.beeper.relates_to": {event_id} }` | voice-note transcript; also `com.beeper.transcription` reason code |
| **View-once / time-limited media** | `com.beeper.view_limited: {type, count, time}` on the media event; `com.beeper.view_limited` event with `{remaining_count, m.relates_to}` to decrement | `POST /v3/view_limited_media/{eventID}` on the bridge to actually fetch; capability `file.*.view_limited_types` |
| **Unresolved media** | `com.beeper.unresolved_media` | bridge couldn't fetch; offer manual resolve via `POST /v3/resolve_media/{eventID}` |
| **Scheduled** | `com.beeper.scheduled: true` | message sent by scheduler; don't treat as new |
| **Retry metadata** | `com.beeper.message_send_retry: {original_event_id, retry_count}` | |

### 4.8 Batch send and backfill (`com.beeper.backfill`)

hungryserv replaces MSC2716 with a single call that inserts N historical events atomically:

```http
POST /_matrix/client/unstable/com.beeper.backfill/rooms/{roomId}/batch_send
{
  "forward_if_no_messages": true,   // if room is empty, insert as forward timeline
  "forward": false,                 // append to end instead of prepending
  "send_notification": false,       // don't notify for backfill
  "mark_read_by": "@you:beeper.com",// optional: mark read up to last event
  "events": [ { "type": "m.room.message", "content": {…}, "sender": "@telegram_1:beeper.com",
                "origin_server_ts": 1700000000000, "unsigned": {…} }, … ]
}
→ { "event_ids": ["$…", "$…"] }
```

Gated by the `/versions` flag `com.beeper.batch_sending` (advertised by hungryserv in
practice to appservices; **not** present in the unauthenticated `matrix.beeper.com`
response — probe after login and fall back to normal `/send`). bridgev2 only enables
backfill-queueing when the homeserver advertises it
([`client.go`](https://github.com/mautrix/go/blob/main/client.go),
[`bridgev2/portalbackfill.go`](https://github.com/mautrix/go/blob/main/bridgev2/portalbackfill.go)).
Clients don't call this — but they **must** cope with history arriving out of order, with
`origin_server_ts` in the past, and with pagination tokens that are not chronological.
Backfill notifications: `send_notification:false` + `mark_read_by` avoid unread explosions.

### 4.9 Beeper streaming (ephemeral message updates)

For AI/LLM streaming and other "message that keeps growing", Beeper added a to-device
streaming layer instead of hammering edits:

- Message content carries `com.beeper.stream: {user_id, device_id, type, expiry_ms,
  max_buffered_updates, encryption: {algorithm: "…stream.v1", key: <unpadded base64>}}`
  (key type `id.AlgorithmBeeperStreamV1`).
- Client sends to-device `com.beeper.stream.subscribe`
  `{room_id, event_id, device_id, expiry_ms}`.
- Bridge replies with `com.beeper.stream.update`
  `{room_id, event_id, updates: [ {…partial content…} ]}` (optionally encrypted).
- Descriptor expiry 30 min, subscription 5 min, renew ~30 s.

Source: [`event/beeper.go`](https://github.com/mautrix/go/blob/main/event/beeper.go) and the
full helper [`mautrix-go/beeperstream`](https://github.com/mautrix/go/tree/main/beeperstream).
**Nice-to-have**; plain `m.replace` edits still work as fallback.

### 4.10 Merged chats (chatmerging)

Beeper Desktop can merge the same person's rooms across networks into one "merged chat"
(a virtual chat with no messages of its own). Server endpoints:

```http
POST /_matrix/client/unstable/com.beeper.chatmerging/merge
{"key": "…", "user_id": "@you:beeper.com", "rooms": ["!a", "!b"],
 "create": { …ReqCreateRoom… }}

POST /_matrix/client/unstable/com.beeper.chatmerging/rooms/{roomID}/split
{"key": "…", "parts": [{"user_id": "…", "values": ["…"], "create": {…}}]}
```

(`ReqBeeperMergeRoom` / `ReqBeeperSplitRoom` in
[`requests.go`](https://github.com/mautrix/go/blob/main/requests.go)). The Desktop API just
exposes `merge.chatIDs` + per-device `merge.defaultChatID` — a client-side grouping is an
acceptable v1.

---

## 5. Sync protocol support (what the server actually offers)

Probed live on 2026-11-14:

```http
GET https://matrix.beeper.com/_matrix/client/versions
```

```jsonc
{
  "versions": ["r0.0.1", …, "v1.17"],
  "unstable_features": {
    // ----- matrix features -----
    "org.matrix.simplified_msc3575": true,      // ← MSC4186 Simplified Sliding Sync, native
    "org.matrix.e2e_cross_signing": true,
    "org.matrix.msc4140": true,                 // delayed events
    "org.matrix.msc3440.stable": true,          // threads
    "org.matrix.msc3771": true,                 // threaded read receipts
    "org.matrix.msc3981": true,
    "org.matrix.msc4380.stable": true,          // invite blocking
    "org.matrix.msc4143": false,                // MatrixRTC — no calls on this HS
    "org.matrix.msc3882": false,                // ← no refresh tokens
    "org.matrix.msc4108": false,                // no QR login
    "org.matrix.msc4155": false,                // no invite filtering
    "org.matrix.msc4445.initial_sync_timeline_topological_ordering": true,
    "uk.half-shot.msc2666.query_mutual_rooms.stable": true,
    "uk.tcpip.msc4133": true, "uk.tcpip.msc4133.stable": true,   // arbitrary profile fields
    "fi.mau.msc2815": true, "fi.mau.msc2659.stable": true,
    "io.element.e2ee_forced.private": false,    // encryption NOT forced by the server

    // ----- beeper-specific flags actually advertised -----
    "com.beeper.msc4169": true,                 // redaction via /send
    "com.beeper.msc4446": true                  // backward m.fully_read
  }
}
```

Notably **absent** from the unauthenticated response (this matters):

- `org.matrix.msc3575.proxy` — no sliding-sync proxy; native SSS only.
- `com.beeper.batch_sending`, `com.beeper.inbox_state`, `com.beeper.hungry`,
  `com.beeper.room_yeeting`, `com.beeper.account_data_mute`,
  `com.beeper.arbitrary_profile_meta`, `com.beeper.room_create_autojoin_invites`,
  `com.beeper.arbitrary_member_change` — all exist as `UnstableFeature` constants in
  [`mautrix/go/versions.go`](https://github.com/mautrix/go/blob/main/versions.go) and are
  checked by bridges/clients, but are not exposed here. Either they are gated per-user
  (the same endpoint may return more when authenticated) or reserved for appservice
  traffic. **Design implication:** probe-and-degrade — read `/versions` *after* login,
  enable `batch_send` / `inbox_state` only if the flag is present, and always keep the
  portable path (plain `/sync`, account-data inbox state). Do not hard-fail if a flag is
  missing.

> **Measured 2026-11-14, against the real account:** Beeper's SSS endpoint returns only the
> Synapse "shell" rooms (~12 of 245), not the bridged rooms. Booplet therefore uses classic
> `/sync`; the SSS conclusion below is about protocol support, not usability.

Conclusions:

- **Simplified Sliding Sync (MSC4186) is supported natively.** No proxy, no MSC3575.
  Element X-style clients work. `gomuks` still uses classic `/sync` + filters and works fine.
- Spec support tops out at **v1.17**; no OAuth/MAS (`/_matrix/client/v1/auth_metadata` → 404),
  so **legacy JWT login only**.
- **No refresh tokens** (`msc3882: false`) — treat the access token as long-lived but handle
  `401 M_UNKNOWN_TOKEN` as "must re-login" (and `soft_logout` if it ever appears).
- Server does **not** force encryption (`io.element.e2ee_forced.*` all false) — encryption
  state comes from room `m.room.encryption` events set by bridges.
- `com.beeper.hungry` is the flag bridges use to enable the appservice **websocket**
  transport (`/_hungryserv/<username>` + `SendWebsocket` commands `bridge_status`,
  `message_checkpoint`) — server-side only, clients never see it
  ([`bridgev2/matrix/websocket.go`](https://github.com/mautrix/go/blob/main/bridgev2/matrix/websocket.go),
  [`api/hungryapi`](https://github.com/beeper/bridge-manager/blob/main/api/hungryapi/appservice.go)).
- `/sync` quirks: timeline ordering for initial sync is topological
  (`msc4445.initial_sync_timeline_topological_ordering`), so **sort by `origin_server_ts`
  for display but keep the topological order for pagination**. Lazy-loading members is
  essential (rooms can have thousands of ghosts).
- Clients should still request a **filter** with `lazy_load_members: true`, `timeline.limit`
  ~20–50, and `room.account_data`/`room.tags` enabled — Beeper accounts have hundreds to
  thousands of rooms.

---

## 6. Official Beeper APIs and SDKs

### 6.1 Beeper Desktop API (local REST + MCP)

This is the *official* third-party surface, but note: **it runs inside Beeper Desktop**
(`http://localhost:23373`, Bearer token from Settings → Developers), so it is a *client*
API, not a server API. For a Beeper-lite clone it is a **specification of the desired
feature set and data model**, and a useful compatibility target ("we can serve a
`/v1`-compatible API later").

Docs: <https://developers.beeper.com/desktop-api/> ·
SDKs: [`@beeper/desktop-api` (TS)](https://github.com/beeper/desktop-api-js),
[Go](https://github.com/beeper/desktop-api-go),
[Python](https://github.com/beeper/desktop-api-python),
[PHP](https://github.com/beeper/desktop-api-php),
[MCP server](https://github.com/beeper/desktop-api-mcp).

Endpoints worth mirroring:

```
GET  /v1/info                                  # unauthenticated discovery: app/platform/server/endpoints/oauth
GET  /v1/accounts                              # connected accounts (+ bridge metadata, status, network)
GET  /v1/accounts/{id}
GET  /v1/accounts/{id}/contacts[/list]
GET  /v1/bridges                               # available bridges (status, provider, supportsMultipleAccounts)
GET  /v1/bridges/{id}
GET  /v1/bridges/{id}/capabilities             # group creation / disappearing timer capabilities
GET  /v1/bridges/{id}/login-flows
GET  /v1/bridges/{id}/logins[/{loginID}]
POST /v1/bridges/{id}/login-sessions           # start login → LoginSession with currentStep
GET  /v1/bridges/{id}/login-sessions/{sid}
DELETE /v1/bridges/{id}/login-sessions/{sid}   # cancel
POST /v1/bridges/{id}/login-sessions/{sid}/steps/{stepID}
POST /v1/bridges/{id}/logins/{loginID}/remove  # {removeScopes:["current-device"|"all-devices"]}
GET  /v1/chats            POST /v1/chats       GET|PATCH /v1/chats/{id}
POST /v1/chats/start      GET  /v1/chats/search
POST /v1/chats/{id}/archive | /read | /unread | /notify-anyway
POST|DELETE /v1/chats/{id}/reminders
GET  /v1/messages         POST /v1/messages    PATCH /v1/messages/{id}   DELETE …
POST|DELETE /v1/chats/{id}/messages/{mid}/reactions[/{key}]
GET  /v1/labels           # user-created labels (per-chat `labels[]`)
POST /v1/assets/upload    GET  /v1/assets/serve   GET /v1/ws   POST /v0/mcp
```

Data model (see `api.md` + `src/resources/*.ts` in the TS SDK):

```ts
Account { accountID, bridge:{id, provider:'cloud'|'self-hosted'|'local'|'platform-sdk', type},
          status:'connected'|'connecting'|'backfilling'|'connection_required'|
                 'reconnect_required'|'attention_required'|'disconnected'|'disabled',
          user, network?, loginID?, statusText?, capabilities? }

Chat    { id, accountID, network, title, type:'single'|'group', unreadCount, unreadMentionsCount,
          participants:{items:[{id,fullName,imgURL,isAdmin?,isNetworkBot?,isPending?}],total,hasMore},
          isArchived?, isLowPriority?, isMarkedUnread?, isMuted?, isPinned?, isReadOnly?,
          labels?, draft?, lastActivity, lastReadMessageSortKey, messageExpirySeconds?,
          merge?:{chatIDs, defaultChatID?}, reminder?, snooze?, imgURL? }

Message { … body, attachments, reactions, isSender, isDeleted, editedAt, sendStatus/error, … }
```

Note `status`'s `attention_required`/`connection_required` vocabulary — that is the
user-facing projection of the `BridgeStateEvent` table in §2.3. Use it verbatim.

### 6.2 Other official surfaces

- **Bridges & self-hosting docs**: <https://developers.beeper.com/bridges> — bridge list,
  `bbctl`, bounty program.
- **Android Intents / Content Providers**: <https://developers.beeper.com/android/intents>
  (irrelevant for desktop, but shows the "share/send to Beeper" contract).
- **mautrix-go** is the actual SDK Beeper's own bridges use; `beeper/mautrix-go` is the
  canonical fork. **This is the library to read, not a client SDK.**
- **`beeper/cli`** ("One CLI for all your chats") — CLI over the Desktop API.

---

## 7. Quirks generic clients hit

Observed in Fractal/iamb/Element threads and visible in the source above.

1. **No account model.** Matrix has one account; Beeper has N network logins. Generic
   clients show one flat room list, no per-network grouping or account status, no way to
   add/remove a network. (Mitigation: personal filtering spaces exist, but generic clients
   render them as ordinary spaces.)
2. **Management rooms pollute the inbox.** Every login has a DM with `@<bridge>bot` full of
   "State update for …: CONNECTING" notices. Beeper hides these; Fractal does not.
3. **Bridge ghosts look like people.** Member lists full of `@telegram_123:beeper.com`;
   without MSC4171/DM heuristics, bridged DMs render as unnamed groups.
4. **"Archive" appears empty.** Generic clients only understand `m.lowpriority`, so
   Beeper-archived chats (`com.beeper.inbox.done`) stay in the inbox, and Low Priority chats
   don't move anywhere. Conversely, archiving in Fractal won't archive in Beeper.
5. **Mute doesn't stick.** `com.beeper.mute` is ignored; only the push rule works (and only
   for notifications, not the UI mute icon).
6. **No delivery ticks / wrong send state.** Without `com.beeper.message_send_status` a
   message that the remote network rejected looks "sent" forever (the bridge may also post
   a notice, which generic clients show as a chat message from the bot).
7. **Duplicated sender names.** `com.beeper.per_message_profile.has_fallback` not stripped ⇒
   "Deploy Bot: Deploy Bot: deployed".
8. **Broken link previews.** Clients run their own previewer and try to fetch
   `og:image` mxc without decryption; also they show previews for every URL in a message
   even when the bridge already bundled the right one.
9. **Unsupported compose actions.** Offering threads on Telegram, >1 reaction, edits after
   the network's window, or "delete for everyone" where unsupported — all produce silent
   failures or bot error notices. `com.beeper.room_features` exists precisely to prevent this.
10. **Session "stops receiving" after a few minutes.** Reported with Fractal on
    `matrix.beeper.com` ([r/beeper](https://www.reddit.com/r/beeper/comments/1keoly9/)):
    messages only arrive after a restart. Root cause not confirmed publicly; likely suspects
    are long-poll `/sync` timeouts being swallowed, token/device churn from multiple Beeper
    sessions, or the client not handling `M_UNKNOWN_POS`. **Design for it:** on `/sync`
    error, do a bounded retry with backoff, then a fresh initial sync from `since=""` with a
    lazy-loading filter; never silently stop the sync loop.
11. **Encrypted bridges.** Beeper bridges encrypt via the bridge bot's device. Clients that
    refuse keys from unverified devices, or that warn "encrypted by a different device",
    make bridged chats unusable. Must implement the invisible-crypto exception for ghosts.
12. **Self-hosted bridge rooms are on `*.beeper.local`** and ghosts on `beeper.local`;
    hard-coded `:beeper.com` assumptions break. Also `matrix.<domain>` has changed before —
    don't hard-code it, use `.well-known`/user input.
13. **Huge sync payloads.** Thousands of rooms, thousands of ghosts per room, per-message
    profiles. Without lazy-loading + a sync filter, first sync is minutes and the DB explodes.
14. **`m.direct` is the only DM signal for generic clients**, and bridges only write it when
    double-puppeting is configured — so DMs flip between "People" and "Rooms" depending on
    the bridge version.
15. **No `com.beeper.bridge_state` ⇒ no "Reconnect" button.** When a login goes
    `BAD_CREDENTIALS`, generic clients keep showing a dead room with no action; users just
    think Beeper is broken.

---

## 8. Must-have / Should-have / Nice-to-have

### Must-have (without these it is not Beeper, it is a Matrix client)

1. **Beeper email-code login → JWT → `org.matrix.login.jwt`**, with staging/dev domain
   support, retry-aware code entry (`403 {retries}`), and a clear "wrong code" UX.
2. **Device verification via recovery code**: SSSS unlock, cross-signing self-sign, megolm
   key-backup restore. Plus "lost your code?" → reset (with the scary "logs out all
   networks" confirm).
3. **Account/bridge model from `com.beeper.bridge_state`** (global account data): list
   logins with network name, own identity/avatar, and per-login status; group rooms by
   account; surface `BAD_CREDENTIALS`/`TRANSIENT_DISCONNECT` with the right CTA.
4. **`com.beeper.room_features` enforcement** for compose actions: edit window/count,
   delete for me/everyone, reactions + allowed set, threads, reply, polls, attachments +
   size/MIME limits, disappearing timers, member actions. Disable, don't fail silently.
5. **Inbox semantics**: `com.beeper.inbox.done` (archive) + `m.lowpriority` + `m.favourite`
   (pin w/ order) + `com.beeper.mute` (+ push rule) + `m.marked_unread` (+ the
   unread-beats-archive timestamp rule). This *is* the Beeper inbox.
6. **`com.beeper.message_send_status` rendering**: sent/delivered/failed, retry, and
   `delivered_to_users` semantics.
7. **Bridge management UI**: list bridges/logins (add, reconnect, remove with
   `current-device` vs `all-devices`), and a real login-flow renderer for
   `user_input` / `cookies` / `display_and_wait` (QR/emoji/code) / `complete` steps.
8. **Hide bridge infrastructure**: drop management rooms, bridge bots and network-bot ghosts
   from the chat list/member list; use `com.beeper.exclude_from_timeline` and
   `com.beeper.bridge.is_bridge_bot`.
9. **DM detection**: `com.beeper.room_type.v2 == "dm"` + `m.direct` + MSC4171 functional
   members; per-network space grouping for the sidebar.
10. **Robust `/sync`**: lazy-loaded members, filters, backoff + full re-sync recovery,
    ability to run on a fresh account with thousands of rooms.

### Should-have

11. **`com.beeper.per_message_profile`** (with `has_fallback` stripping) — Slack/Discord/
    iMessage groups look wrong without it.
12. **`com.beeper.linkpreviews`** incl. `beeper:image:encryption` decryption and blurhash
    placeholders; don't double-preview.
13. **`com.beeper.disappearing_timer`** (room default + per message) and timer badges.
14. **Voice messages** (`org.matrix.msc3245.voice`), stickers (`m.sticker`, image packs),
    polls (MSC3381, results API), view-once media (`com.beeper.view_limited` +
    `/v3/view_limited_media`).
15. **Reconnect flows**: re-run login with the existing `loginID`; preserve room mapping.
16. **Network icons + provider names** from `m.bridge.protocol` / built-in bridge-ID table.
17. **Encrypted media** everywhere (attachments, avatars, previews) incl. `com.beeper.floe.v1`.
18. **Invisible-crypto tolerance** for ghost senders (no scary warnings).
19. **Batch-send / out-of-order backfill tolerance**: merge duplicates, keep topological
    order for pagination, don't notify for backfilled events.
20. **A Desktop-API-shaped internal model** (`Account`/`Chat`/`Message`/`Bridge`) so the app
    can later expose `/v1` and stay compatible with the official SDK ecosystem.

### Nice-to-have

21. **Merged chats** (`com.beeper.chatmerging`, or client-side grouping by
    `com.beeper.bridge.identifiers`).
22. **Beeper streaming** (`com.beeper.stream*`) for LLM/AI streaming messages.
23. **Message checkpoints** ("Sending → Bridged → Delivered" debug panel,
    `message_send_checkpoint_endpoint`).
24. **Contacts search / start-chat** across networks (`/v3/search_users`,
    `/v3/resolve_identifier`, `/v3/create_dm`, `/v3/create_group`).
25. **Message-request / block / report-spam** flows
    (`com.beeper.message_request`, `com.beeper.block_user`, `com.beeper.accept_message_request`,
    `com.beeper.report_spam`).
26. **Transcriptions**, **gallery** (`dm.filament.gallery`), **call log**
    (`com.beeper.action_message`), **scheduled messages** (`com.beeper.scheduled`).
27. **Custom labels** (`/v1/labels`; Beeper Desktop labels are separate from tags).
28. **Push**: MSC4174 webpush + Beeper's push gateway conventions
    (reference client exports per-room mute/archive blocks to its gateway).
29. **Simplified Sliding Sync** — not usable today: measured 2026-11-14, Beeper's SSS returns
    only the Synapse shell rooms (~12 of 245), so Booplet uses classic `/sync`. Revisit only if
    Beeper starts serving bridged rooms over SSS.
30. **Desktop API compatibility layer** (`/v1/*` + MCP) to inherit the existing tool
    ecosystem.

---

## Appendix A — event type index

| Type | Class | Where | Purpose |
|---|---|---|---|
| `com.beeper.bridge_state` | account data (global) | `bridges{}`, `remoteState{}` | account list + status (§2.1) |
| `com.beeper.inbox.done` | account data (room) | `{updated_ts, at_order}` | archive (§3.4) |
| `com.beeper.mute` | account data (room) | `{muted_until}` ms or -1 | mute (§3.4) |
| `m.marked_unread` | account data (room) | `{unread, ts}` | mark unread (§3.4) |
| `m.tag` | account data (room) | `m.favourite`, `m.lowpriority` | pin / low priority |
| `com.beeper.room_features` | state | `RoomFeatures` | capability advertisement (§3.3) |
| `com.beeper.disappearing_timer` | state + message | `{type, timer}` | disappearing messages (§4.4) |
| `m.bridge` / `uk.half-shot.bridge` | state | `BridgeEventContent` | network/chat identity, room type (§3.1) |
| `io.element.functional_members` | state | `{service_members:[]}` | ignore bots in names/heroes (§3.5) |
| `com.beeper.message_send_status` | message | see §4.1 | delivery/failure |
| `com.beeper.message_send_retry` | message content field | `{original_event_id, retry_count}` | retries |
| `com.beeper.per_message_profile` | message content field | see §4.3 | per-event sender |
| `com.beeper.linkpreviews` | message content field | see §4.2 | bundled previews |
| `com.beeper.view_limited` | message / message field | `{type,count,time}` / `{remaining_count}` | view-once media |
| `com.beeper.transcription` | message | `{m.text, model, com.beeper.relates_to}` | voice transcription |
| `com.beeper.action_message` | message | `{type:"call", call_type}` | call log |
| `com.beeper.delete_chat` | message | `{delete_for_everyone, from_message_request}` | delete chat |
| `com.beeper.block_user` | message | `{block, report_spam}` | block/unblock |
| `com.beeper.accept_message_request` | message | `{}` | accept message request |
| `com.beeper.send_state` | message | `{type, state_key, content}` | bridge asks client to send state |
| `com.beeper.scheduled` | message field | `true` | scheduled send |
| `com.beeper.dont_render_redacted_placeholder` | redaction field | `true` | hide tombstone |
| `com.beeper.exclude_from_timeline` | message field | `true` | hide membership/meta churn |
| `com.beeper.reaction.shortcode` | reaction field | `":emoji:"` | custom emoji |
| `com.beeper.bridged_emojis` | message field | `{mxc: {…}}` | remote emoji/sticker map |
| `com.beeper.stream` | message field | `BeeperStreamInfo` | streaming descriptor |
| `com.beeper.stream.subscribe` | to-device | `{room_id, event_id, device_id, expiry_ms}` | subscribe |
| `com.beeper.stream.update` | to-device | `{room_id, event_id, updates[]}` | stream chunk |
| `com.beeper.room_key.ack` | to-device | `{room_id, session_id, first_message_index}` | key-backup ack |
| `com.beeper.broadcast_outside_thread` | message field | `true` | thread + timeline |
| `com.beeper.unresolved_media` | message field | `{}` | media fetch failed |

Unstable endpoints: `com.beeper.backfill/rooms/{id}/batch_send`,
`com.beeper.inbox/user/{uid}/rooms/{id}/inbox_state`,
`com.beeper.chatmerging/merge`, `com.beeper.chatmerging/rooms/{id}/split`,
`com.beeper.yeet/rooms/{id}/delete`, `com.beeper.timesync`,
`com.beeper.bridge/{name}/…` (media resolve), `com.beeper.msc4437/profile/{uid}`
(PUT profile fields), `com.beeper.polls` (results, via provisioning).

---

## Appendix B — source index

**Live probes (2026-11-14)**
- `https://matrix.beeper.com/_matrix/client/versions` — SSS + `com.beeper.*` flags
- `https://matrix.beeper.com/_matrix/client/v3/login` — JWT/password/appservice flows
- `https://matrix.beeper.com/.well-known/matrix/client`
- `https://api.beeper.com/whoami` — 401 without token

**Beeper GitHub**
- <https://github.com/beeper/chat-adapter-matrix/blob/main/scripts/get-access-token.ts> — login flow
- <https://github.com/beeper/bridge-manager/blob/main/api/beeperapi/login.go> — login flow
- <https://github.com/beeper/bridge-manager/blob/main/api/beeperapi/whoami.go> — whoami/bridgebox
- <https://github.com/beeper/bridge-manager/blob/main/api/hungryapi/appservice.go> — `/_hungryserv/<user>`
- <https://github.com/beeper/bridge-manager> — self-hosting caveats
- <https://github.com/beeper/desktop-api-js> (+ `api.md`, `src/resources/{accounts,bridges,chats,messages,shared}.ts`)
- <https://github.com/beeper/matrix-spec-proposals>
- <https://github.com/beeper/synapse>

**mautrix**
- <https://github.com/mautrix/go/blob/main/event/beeper.go> — all `com.beeper.*` message/state structs
- <https://github.com/mautrix/go/blob/main/event/capabilities.d.ts> — **client-facing room_features spec**
- <https://github.com/mautrix/go/blob/main/event/accountdata.go> — mute/unread/tags
- <https://github.com/mautrix/go/blob/main/event/type.go> — canonical type names
- <https://github.com/mautrix/go/blob/main/versions.go> — `com.beeper.*` unstable flags
- <https://github.com/mautrix/go/blob/main/client.go> — batch send, inbox state, merge/split/yeet, profile
- <https://github.com/mautrix/go/blob/main/bridgev2/matrix/provisioning.go> — provisioning API
- <https://github.com/mautrix/go/blob/main/bridgev2/{portal,space,portalbackfill,bridgestate,messagestatus}.go>
- <https://github.com/mautrix/go/tree/main/beeperstream>
- <https://github.com/mautrix/python/blob/main/mautrix/bridge/bridge.py> — `/_matrix/app/com.beeper.bridge_state`

**Clients / prior art**
- gomuks: <https://github.com/tulir/gomuks> — `web/src/api/beeper.ts`, `web/src/ui/login/BeeperLogin.tsx`, `web/src/api/types/mxtypes.ts`, `pkg/hicli/sync.go`
- SwiftBeeper (third-party Beeper client, Swift + embedded Go core):
  <https://github.com/SilverMarcs/SwiftBeeper> — `Matrix/internal/dispatch/accounts.go`,
  `chat_state.go`, `delivery_status.go`, `pins.go`; `App/Views/Onboarding/BeeperSignInModel.swift`
- `beeperdash` bridge-ID table: <https://github.com/cameronaaron/beeperdash/blob/main/main.py>

**Docs**
- <https://developers.beeper.com/desktop-api/>
- <https://developers.beeper.com/bridges>
- <https://developers.beeper.com/bridges/self-hosting/>
- <https://help.beeper.com/how-to-verify-a-beeper-app>
- <https://help.beeper.com/en_US/troubleshooting/reset-secure-storage-recovery-code-restore>
- <https://www.beeper.com/faq>
- <https://docs.mau.fi/bridges/general/end-to-bridge-encryption.html>
- <https://docs.mau.fi/bridges/general/troubleshooting.html>
- `hungryserv` talk: <https://raw.githubusercontent.com/sumnerevans/hungryserv-presentation/master/hungryserv.pdf>

**Specs**
- [MSC4186 Simplified Sliding Sync](https://github.com/matrix-org/matrix-spec-proposals/pull/4186)
- [MSC4095 Bundled link previews](https://github.com/matrix-org/matrix-spec-proposals/pull/4095)
- [MSC4144 Per-message profiles](https://github.com/matrix-org/matrix-spec-proposals/pull/4144)
- [MSC4171 Functional members](https://github.com/matrix-org/matrix-spec-proposals/pull/4171)
- [MSC4169 Redaction via /send](https://github.com/matrix-org/matrix-spec-proposals/pull/4169)
- [MSC4190 Appservice login](https://github.com/matrix-org/matrix-spec-proposals/pull/4190) (bridge crypto, server-side)
- [MSC2918 Refresh tokens](https://github.com/matrix-org/matrix-spec-proposals/pull/2918) (not advertised here)
- [MSC4133 Arbitrary profile fields](https://github.com/matrix-org/matrix-spec-proposals/pull/4133)
