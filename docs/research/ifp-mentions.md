# How bridges turn a Matrix mention into a network mention (booplet-ifp)

Question: what must Booplet put in an outgoing `m.room.message` so a bridged
WhatsApp/Signal/Discord contact gets a real mention notification, and what does a
mention look like when it arrives from one of those networks? Checked against the
bridge sources on 2026-11-22 (mautrix/go `7e59b56`, mautrix-gmessages `ed5dc19`,
mautrix-whatsapp `eecc253`, mautrix-signal `11ede28`, mautrix-discord `0dd14c1`).

## Short answer

Send **both** the pill and `m.mentions`, with the display name in `body`:

```json
{
  "msgtype": "m.text",
  "body": "Hi Alice, ping",
  "format": "org.matrix.custom.html",
  "formatted_body": "Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, ping",
  "m.mentions": { "user_ids": ["@alice:example.org"] }
}
```

* **The pill alone is not a mention.** WhatsApp, Signal and Discord's converters
  check the anchor's Matrix id against `m.mentions.user_ids`; when it is missing
  they render the anchor's text as ordinary text and never touch the network's
  mention field. This is the difference between "Alice" in the text and Alice's
  phone vibrating.
* **`m.mentions` alone is not enough either.** Every converter builds the native
  mention while parsing the *HTML*; a plain `body` with `m.mentions` never reaches
  the parsing path, so the network gets no mention.
* **`body` still matters.** It is the fallback for clients that cannot render
  HTML, and the *only* thing Google Messages (SMS/RCS) reads. A message with no
  mention support on the network degrades to the display name, which is why a
  pill's plain text is the display name and not `@user:server`.
* **`format` must be `org.matrix.custom.html`** (ruma writes it from
  `TextMessageEventContent::html`): every converter gates on
  `content.Format == event.FormatHTML`.
* Do not add your own id to `m.mentions` (the spec says outgoing self-mentions
  cannot notify). The composer excludes the signed-in account from the picker for
  the same reason.

## bridgev2's generic half (mautrix/go)

`format/htmlparser.go` is the shared HTML→text parser. `DefaultPillConverter`
handles a `matrix.to` anchor:

```go
case len(mxid) == 0, mxid[0] == '@':
    ctx.Mentions().Add(id.UserID(mxid))
    // User link, always just show the displayname
    return displayname
```

(`format/htmlparser.go:84-89`.) A private `PillConverter` in a connector replaces
this, but keeps the same contract: the anchor is recognised through
`id.ParseMatrixURIOrMatrixToURL` (`format/htmlparser.go:308-318`), so both
`https://matrix.to/#/@alice:example.org` and `matrix:u/alice:example.org` parse.

`bridgev2/portal.go` does not convert mentions itself for messages; it hands the
`*event.MessageEventContent` (Body, FormattedBody, Mentions) to the connector
(`bridgev2/networkinterface.go:1529`, `MatrixMessage`). `portal.go:3124-3127`
strips ghost ids from both `msg.Mentions` and `textContent.Mentions` before
sending, i.e. the mentions field is part of the message the bridge inspects.

## Per connector

### WhatsApp — `pkg/msgconv/from-matrix.go`

```go
func (mc *MessageConverter) parseText(...) (text string, mentions []string) {
    parseCtx.ReturnData["allowed_mentions"] = content.Mentions
    ...
    if content.Format == event.FormatHTML {
        text = mc.HTMLParser.Parse(content.FormattedBody, parseCtx)
    } else {
        text = content.Body
    }
}
```

(`from-matrix.go:377-390`.) `constructTextMessage` puts the collected JIDs into
`contextInfo.MentionedJID` (`from-matrix.go:401-413`). The custom pill converter
refuses a user the event did not allow:

```go
allowedMentions, _ := ctx.ReturnData["allowed_mentions"].(*event.Mentions)
if allowedMentions != nil && !allowedMentions.Has(id.UserID(mxid)) {
    return displayname
}
...
*mentions = append(*mentions, jid.String())
return fmt.Sprintf("@%s", jid.User)
```

(`from-matrix.go:453-483`.) So WhatsApp needs **pill + m.mentions**, and the text
the contact sees is the WhatsApp-side `@number` the bridge writes. Inbound, the
bridge does the inverse: it replaces `@<number>` in both body and formatted body
with the display name and emits
`<a href="https://matrix.to/#/@ghost:server">Display</a>` plus `m.mentions`
(`from-whatsapp.go:101-121`).

### Signal — `pkg/msgconv/matrixfmt/`

`matrixfmt/convert.go:26-40` again returns `content.Body` unless
`Format == event.FormatHTML`, passing `content.Mentions` as `AllowedMentions`.
`matrixfmt/html.go:353-378` (`linkToString`) accepts an anchor whose parsed sigil
is `@`, returns the anchor text when the id is not in `AllowedMentions`, and
otherwise emits a Signal `BodyRange` mention (the body carries U+FFFC there;
inbound Signal converts it back to the name, `signalfmt/convert_test.go:77-90`).
Again **pill + m.mentions**; the body display name is the fallback.

### Discord — `formatter.go` (legacy bridge, still the shipped one)

`parseMatrixHTML` requires `Format == HTML && len(FormattedBody) > 0`, passes
`content.Mentions.UserIDs` as the allowed list, and collects
`discordgo.MessageAllowedMentions.Users` (`formatter.go:242-258`). `pillConverter`
returns the display name for an id missing from the allowed list and otherwise
`<@discord_id>` plus an allowed-mention entry (`formatter.go:140-160`). Same
requirement: **pill + m.mentions**. Inbound Discord mentions become
`<a href="https://matrix.to/#/@ghost:server">name</a>` plus `m.mentions`
(`formatter_tag.go:265-281`, `portal_convert.go:657-676`).

### Google Messages / SMS-RCS — `pkg/connector/handlematrix.go`

```go
case event.MsgText, event.MsgEmote, event.MsgNotice:
    text := msg.Content.Body
```

(`handlematrix.go:220-226`.) A search of the repository finds **no** use of
`Mentions` and no `FormattedBody` handling: the bridge sends `body` verbatim.
SMS and RCS Universal Profile have no mention primitive, so there is nothing to
notify; the display name in the body is the whole feature there. The bridge also
advertises no `formatting` map at all (`capabilities.go`), which is exactly the
"no user links" signal.

## Room capabilities: `formatting.user_link`

`event.RoomFeatures.Formatting` (mautrix/go `event/capabilities.go:148`) is a
`FormattingFeatureMap`; `FmtUserLink` is documented as
`<a href="https://matrix.to/#/@...">` (`capabilities.go:246`). WhatsApp and
Signal both advertise it as fully supported (`whatsapp/pkg/connector/capabilities.go:88`,
`signal/pkg/connector/capabilities.go:64`). GMessages advertises no formatting
map. Booplet therefore parses it (`crates/core/src/features.rs`,
`FormattingCapabilities::user_link`) and sends the rich shape only when the room
allows it; otherwise it sends the plain body, which is what the bridge would read
anyway.

Absent `com.beeper.room_features` means a native Matrix room, where everything is
supported; `FormattingCapabilities::default()` is all-true, so native rooms get
the pill.

## Inbound shape Booplet renders

Every bridge above writes the same incoming shape:

* `body`: the display name where the mention was;
* `formatted_body`: `<a href="https://matrix.to/#/@user:server">Display Name</a>`
  (Signal uses U+FFFC in its own body but converts it back to the name);
* `m.mentions.user_ids`: the same user ids.

Booplet's mapper (`crates/ui-model/src/live_map.rs`) reads the anchors from
`formatted_body`, places each label on `body` in order, and stores the range on
the row (`crates/core/src/mentions.rs::user_pills`). The timeline draws the range
as a chip with Rune's `El::pill`, highlighted when the id is this account.
A label the body does not contain is skipped rather than guessed at.
