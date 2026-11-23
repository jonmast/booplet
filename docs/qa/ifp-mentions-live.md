# Trying `@` mentions yourself (booplet-ifp)

Policy (PLAN.md "Builds and account writes"): the default build is mock, `live`
is the real account read-only, and `live-write` is the read-write client. Agents
never run `live-write` against the account; only the user does. This is the
manual pass that proves a mention becomes a *network* mention.

## Build

```sh
cd /home/jon/beeper-lite
nix develop -c cargo build -p booplet-rune --features live,live-write -j 3
./target/debug/booplet-rune
```

The installed package is already the write build; a debug build is fine. Use a
room where a wrong mention is harmless: a WhatsApp or Signal group you own, or
Google Messages for the plain-text case.

## What to try

1. **The picker.** Open a group. Type `@` and the first letters of a member's
   name or their localpart (the `@name` under the display name). The popup sits
   above the caret, shows their avatar and name, and filters as you type.
   Up/Down move the highlight; Enter or Tab inserts; Escape closes it without
   touching the draft; a click picks the row.
2. **One token.** After inserting, Backspace once removes the separating space,
   a second Backspace removes the whole name at once. Undo (Ctrl+Z) brings it
   back.
3. **WhatsApp group.** Send `@` + a member + ` testing mentions`. On the phone
   that member should get a real WhatsApp mention (their name highlighted in the
   message and a mention notification), not just the text "Name".
   - The wire shape is `formatted_body` with
     `<a href="https://matrix.to/#/@…">Name</a>` plus `m.mentions.user_ids`;
     see [../research/ifp-mentions.md](../research/ifp-mentions.md).
4. **Signal group.** Same check: Signal draws the mention chip from its
   `BodyRange` mention and notifies the person.
5. **Google Messages (RCS/SMS).** Send the same text. GMessages has no mention
   protocol, so the receiver gets `Name testing mentions` as plain text; this is
   the expected degradation, and the bridge advertises no `user_link`.
6. **Incoming.** Have someone mention you in a WhatsApp/Signal group. The
   timeline bubble shows the name as a chip, brighter than other mention chips
   in the same message.
7. **Reply + mention.** Reply to a message and include a mention. The quote is
   present and the mention still notifies.

## What to report back

- Which steps passed and in which network.
- Whether the mentioned person's phone showed a mention notification (the one
  claim only they can confirm).
- Anything the picker got wrong (missing members, wrong ranking, a name without
  its pill).
