# Forwarding a message to another chat (booplet-njt)

How Booplet copies a message into a second room, and why the copy is shaped the
way it is. The implementation is `crates/ui-model/src/forward.rs` (pure
shaping and the capability gate), `crates/ui-model/src/live_write.rs::forward`
(the one write), `crates/ui-rune/src/forward.rs` (picker state) and
`crates/ui-rune/src/view/forward.rs` (the modal).

## What a forward is

A forward is **not** a Matrix relation and not a server-side operation: it is a
new `m.room.message` (or `m.sticker`) event whose content is a copy of the
source message. That is what Element Web does, and it is the only shape a
bridge can receive.

Element Web, `src/components/views/dialogs/ForwardDialog.tsx` (matrix-react-sdk):

```ts
const transformEvent = (event: MatrixEvent): { type: string; content: IContent } => {
    const {
        "m.relates_to": _, // strip relations - in future we will attach a relation pointing at the original event
        ...content              // shallow copy
    } = event.getContent();
    ...
    return { type, content };
};
// later, per chosen room:
await cli.sendEvent(room.roomId, type, content);
```

Because the copy is shallow, `url`, `file` (the encrypted file info), `info`,
`filename`, `format`, `formatted_body` and `m.mentions` all travel unchanged.
For media this is the important part: the target event names the **same**
`mxc://` blob, so the homeserver shares the bytes and nothing is downloaded,
decrypted or uploaded again. That is also what makes a cross-network forward
work: matrix.beeper.com holds the blob locally and bridgev2 fetches it from the
local homeserver, not from the remote network.

Booplet does not invent a `com.beeper.forward` relation. There is no such
relation in the bridge protocol: `docs/research/02-beeper-protocol.md` describes
bridgev2's `SendMessage` as an ordinary room event, and `crates/core/src/features.rs`
documents the `com.beeper.room_features` map that decides whether the event is
accepted. A relation would need a second client and a second bridge change; the
copy works with every network that can receive a normal message.

## What is removed

Element removes `m.relates_to` and leaves the rest. Booplet removes two more
things that must not follow a copy:

1. **`m.new_content`** — the source is the event's *effective* content (an edit
   already applied by matrix-sdk-ui, see `live_map::effective_content`). Any
   envelope left over is dropped so an edited message does not arrive as an
   edit of a nonexistent event.
2. **The legacy reply fallback** — a reply's `body` starts with `> ` lines and
   its `formatted_body` starts with `<mx-reply>`. The Matrix Client-Server API,
   *Rich replies* (changed in v1.13), says clients **SHOULD** still remove this
   fallback before rendering: "iterate over each line … removing any lines that
   start with the fallback prefix sequence (`> ` …)" and "if the formatted_body
   begins with an `<mx-reply>` start tag … remove the entirety of the
   `<mx-reply>` element." A forward must not carry a quote of a message that is
   not in the target room, so the same strip runs when the copy is shaped.
   An HTML body that was only the quote is dropped and the plain `body` remains.

The strip is deliberately the spec's prefix rule, not a clever parser: a message
that genuinely starts with `> ` loses that first line, exactly as it would when
rerendered by another client. A quote after the first line is untouched.

Everything else is kept, including `m.mentions` and `formatted_body`: the issue
asks that text keeps its formatting, and a bridge that has no formatting map
still receives the plain `body` (a downgrade rather than a rejection).

## The target room's capabilities

`com.beeper.room_features` (`event.RoomFeatures` in mautrix-go,
`bridgev2/portal.go`'s `checkMessageContentCaps`) is the bridge's advertisement
of what it accepts. Booplet reads the same five-value scale as the rest of the
client (`crates/core/src/features.rs`: `-2` rejected, `-1` dropped, `0`
unsupported, `1` partial, `2` full; only a level above zero is offered):

- text (`m.text`/`m.emote`/`m.notice`) needs `text`;
- each media msgtype needs its `file.<msgtype>` entry (`m.image`, `m.video`,
  `m.audio`, `m.file`), and a sticker needs `file."m.sticker"`;
- a **caption** (`filename` present and `body != filename`, the MSC2530 shape)
  needs `file.<msgtype>.caption` above zero. bridgev2 rejects a captioned
  `m.image` at `-2` (`ErrCaptionsNotAllowed`), which is exactly gmessages RCS;
  the picker greys that target rather than sending a picture without its
  caption.

A native Matrix room has no event and accepts everything
(`RoomCapabilities::default`), so the gate never disables a forward by accident.
The picker shows every target — greyed with the sentence, never hidden — and the
transport re-reads the event from the target room before posting, so a stale
inbox row cannot make an unsupported write.

## Multi-target forwarding (booplet-njt.1)

The picker checks any number of targets: **Space** on a focused row (or a press
on its check box) toggles it, and **Ctrl+Enter** or the **Send to N** button
sends one copy to every checked chat. The checked set survives a filter change
(a chat checked before another filter was typed is still sent), and the send
order is the order the reader checked them, so the toast is deterministic. Each
target still goes through the same per-room gate as a single forward: a greyed
row cannot be checked, and the transport re-reads its capabilities. A live build
posts one `send_raw` per target; the mock keeps one local copy per target. A
partial failure names the targets that failed in one toast and keeps the copies
that did go out; a full failure keeps the picker open. A read-only build still
greys Forward with the standard "This build cannot send" reason.

## Scope of v1

- One target per Enter press; **Ctrl+Enter** (or the **Send to N** button) is the
  multi-target send. The picker lists joined chats only (the inbox rows), recent
  chats first, then inbox order, filtered by a case-insensitive name substring.
  The same rule the Ctrl+K switcher uses for its rows.
- A read-only build shows Forward greyed with the standard "This build cannot
  send" reason; the mock applies a local copy and the live-write build makes one
  `send_raw` request per target.
