# booplet-doi — captioned images on Google Messages (gmessages)

Research 2026-11-22. Sources are upstream `main` at the time of writing, with the
relevant commit for the RCS caption change. Local paths are as of this commit;
another agent may rename `live_send.rs` → `live_write.rs` — the logic is what
matters.

## TL;DR

- **gmessages does not support captions on RCS chats.** It advertises this
  per-chat-type in `com.beeper.room_features`: `file."m.image".caption = -2`
  for RCS, `2` for SMS/MMS.
- The rejection is **bridgev2**, before the gmessages connector runs: when an
  `m.image` has `filename` set and `body != filename` (i.e. an MSC2530 caption),
  and the room feature says `caption` is rejected, bridgev2 returns
  `ErrCaptionsNotAllowed` — a user-visible send-status failure with a notice.
- matrix-sdk's `AttachmentConfig.caption` produces exactly that MSC2530 shape:
  `body` = caption, `filename` = file name. So Booplet's current single event is
  rejected by design on RCS.
- **Working shape on RCS:** one plain `m.image` (`body` = filename, no
  `filename` field / no caption) followed by a separate `m.text` with the
  caption. That is what "image + caption" must degrade to. On SMS/MMS the single
  MSC2530 event is fine (gmessages turns it into a media part + a text part in
  one remote send request).
- Booplet never reads the `file` capability today (`RoomCapabilities` only has
  `text`/`reply`), so it cannot make this decision.

## Evidence

### 1. gmessages capabilities: RCS rejects captions, SMS supports them

`mautrix/gmessages` `pkg/connector/capabilities.go`, `rcsCaps` (line 125):

```go
event.MsgImage: {
    MimeTypes: imageMimes,
    Caption:   event.CapLevelRejected,   // line 130
    MaxSize:   MaxFileSize,
},
// …audio, video, file, voice, gif all also Caption: CapLevelRejected
```

and `smsCaps` (line 171) with `Caption: event.CapLevelFullySupported` for
`m.image` (line 176) and the other media types.

- <https://github.com/mautrix/gmessages/blob/main/pkg/connector/capabilities.go#L125-L160>
- The change was deliberate: commit
  [`c6d5cae9`](https://github.com/mautrix/gmessages/commit/c6d5cae9ff)
  "capabilities: reject captions in RCS chats" (2026-09-16), which also bumped
  `GetBridgeInfoVersion` caps 5 → 6 and the cap ID to
  `fi.mau.gmessages.capabilities.2026_09_16.<chatType>`.

The capability is the standard bridgev2 field
`event.FileFeatures.Caption` / JSON `caption` (with `max_caption_length`), in
<https://github.com/mautrix/go/blob/main/event/capabilities.go#L268-L282>.

### 2. Where the failure is produced: bridgev2, not gmessages

`mautrix/go` `bridgev2/portal.go`, `checkMessageContentCaps` (line 1203):

```go
case event.MsgImage, event.MsgAudio, event.MsgVideo, event.MsgFile, event.CapMsgSticker:
    capMsgType := content.GetCapMsgType()
    feat, ok := caps.File[capMsgType]
    if !ok {
        return ErrUnsupportedMessageType
    }
    if content.MsgType != event.CapMsgSticker &&
        content.FileName != "" &&
        content.Body != content.FileName &&
        feat.Caption.Reject() {
        return ErrCaptionsNotAllowed          // line 1221
    }
```

- <https://github.com/mautrix/go/blob/main/bridgev2/portal.go#L1203-L1222>
- `ErrCaptionsNotAllowed` is defined in
  <https://github.com/mautrix/go/blob/main/bridgev2/errors.go#L61> as
  `WrapErrorInStatus(errors.New("captions are not supported here"))` with
  `WithErrorAsMessage()`, `WithErrorReason(event.MessageStatusUnsupported)`,
  `WithSendNotice(true)`.
  So the matrix-side manifestation is a **message-send status**
  (`com.beeper.message_send_status`) with reason `com.beeper.unsupported_event`,
  plus a bridge-bot notice event rendered as
  `⚠️ Your message was not bridged: captions are not supported here`
  (`MessageStatus.ToNoticeEvent`, `bridgev2/messagestatus.go` ~line 222).
  Beeper mobile's wording in the issue ("images with captions are not
  supported") is the client's own phrasing of that status; the bridge's exact
  message is the one above.

Important: because the check runs on the Matrix input, this is **not** a
gmessages phone error — no remote call happens at all.

### 3. What gmessages would do with a caption if bridgev2 let it through

`pkg/connector/handlematrix.go`, media branch of `ConvertMatrixMessage`
(line 231):

```go
case event.MsgImage, event.MsgVideo, event.MsgAudio, event.MsgFile:
    resp, err := gc.reuploadMedia(ctx, msg.Content)
    …
    req.MessagePayload.MessageInfo = []*gmproto.MessageInfo{{
        Data: &gmproto.MessageInfo_MediaContent{MediaContent: resp},
    }}
    if msg.Content.FileName != "" && msg.Content.FileName != msg.Content.Body {
        req.MessagePayload.MessageInfo = append(req.MessagePayload.MessageInfo, &gmproto.MessageInfo{
            Data: &gmproto.MessageInfo_MessageContent{MessageContent: &gmproto.MessageContent{
                Content: msg.Content.Body,
            }},
        })
    }
```

- <https://github.com/mautrix/gmessages/blob/main/pkg/connector/handlematrix.go#L231-L246>
- `reuploadMedia` names the remote file `FileName` when set, else `Body`
  (same file, lines 252-262).

So the connector *can* express "image + caption" as two message parts in one
`SendMessageRequest`, but the bridge has decided that only SMS/MMS may do so
(the capability is the contract). Do not try to sneak past the capability by
omitting `filename`.

### 4. matrix-sdk's caption shape (why Booplet trips the check)

`matrix-sdk 0.19.1` (pinned in `Cargo.lock`), `src/room/mod.rs` `make_media_type!`
(line 304):

```rust
// If caption is set, use it as body, and filename as the file name; otherwise,
// body is the filename, and the filename is not set.
// https://github.com/matrix-org/matrix-spec-proposals/blob/main/proposals/2530-body-as-caption.md
let (body, formatted, filename) = match $caption {
    Some(TextMessageEventContent { body, formatted, .. }) => (body, formatted, Some($filename)),
    None => ($filename, None, None),
};
```

- Local: `~/.cargo/registry/src/index.crates.io-*/matrix-sdk-0.19.1/src/room/mod.rs:304-312`
- Upstream: <https://github.com/matrix-org/matrix-rust-sdk/blob/main/crates/matrix-sdk/src/room/mod.rs> (same macro)
- `AttachmentConfig.caption` is at `src/attachment.rs:194`.

Booplet's `send_attachment` (`crates/ui-model/src/live_send.rs:182-191`) sets
`config.caption` whenever the composer has text, so every captioned image is
an MSC2530 event, i.e. `body=caption`, `filename=name` — exactly the tuple the
bridgev2 check rejects on RCS.

### 5. Booplet does not read the capability

`crates/core/src/features.rs` parses `com.beeper.room_features` into
`RoomCapabilities { text, reply }` only (lines 20-59); `crate::features::room_capabilities`
is called from `crates/core/src/roomlist.rs:1497`. The `file` map (and
`caption`) is never read, and `send_attachment` has no capability parameter.

## Recommended fix

**Send the caption as a second event when the room's `m.image` capability says
captions are not supported.**

1. Extend `booplet_core::features::RoomCapabilities` with a caption flag, e.g.

   ```rust
   pub image_caption: bool,   // file."m.image".caption > 0
   ```

   Parsing rules must follow Beeper's:
   - no `com.beeper.room_features` event at all → native Matrix room →
     `true` (captions are just MSC2530; no bridge to reject them);
   - event present but no `file."m.image"` entry → `false` (for file types an
     absent entry means `-2`);
   - entry present, `caption` absent → level `0` → `false`;
   - `caption > 0` → `true`.
   Parse defensively (`as_i64`, `file` → `m.image` → `caption`).

2. In `live_send::send_attachment`, read the capability from the timeline's
   room (`booplet_core::features::room_capabilities(timeline.room()).await`;
   `ui-model` already depends on `booplet-core`), then:
   - caption empty or `image_caption == true` → current behaviour (one event);
   - caption non-empty and `image_caption == false` → queue the image with
     `config.caption = None` under the existing txn, then queue the caption as
     an `m.text` under a derived txn (e.g. `format!("{txn}-caption")`).
     Put the `in_reply_to` on the image only (the text follows it in the room
     queue, so order is preserved; the send queue sends requests in order and
     the text queues behind the image, including while the image is wedged).
   - Both sends go through the same `Timeline`/room send queue, so the UI gets
     two normal local echoes and the existing retry path works per echo. If a
     single visual row is desired, the composer can merge them when rendering;
     otherwise two bubbles is acceptable and matches what the phone shows.
3. Keep the transaction-id contract: the image echo keeps the composer's txn
   (so retry/attachment bookkeeping is unchanged); the caption gets its own
   deterministic txn. Do not reuse one txn for two events.
4. Optional, separate: surface the bridge's failure. A rejected send currently
   shows only the SDK's `SendingFailed` state; the bridge notice is a normal
   `m.notice` event from the bridge bot, and the status reason is
   `com.beeper.message_send_status`. If Booplet renders notices at all, most of
   this already appears; a dedicated "bridge said: …" line would require reading
   the send-status event (out of scope for this fix).
5. Tests: extend the existing `live_send` mock tests
   (`crates/ui-model/tests/live_send.rs`) with a state event
   `com.beeper.room_features` `{ "file": { "m.image": { "caption": -2 } } }`
   and assert that the queued sequence is `m.image` (body = filename, no
   `filename`) then `m.text` (caption). Add a native-room case that still sends
   one MSC2530 event.

## Why not the alternatives

- **Drop `filename` and keep `body=caption`.** It passes the bridgev2 check,
  but gmessages then treats the caption as the media's filename and sends no
  text part — the phone shows a picture with a weird file name, not the text.
- **Send only the text, then the image.** Wrong order on the phone and loses
  "caption" association for replies; there is no reason not to keep the image
  as the first event.
- **Client-side hard-code "gmessages = no captions".** The bridge already
  publishes the answer, and SMS/MMS on the same bridge *does* support captions.
  Use `room_features`.
