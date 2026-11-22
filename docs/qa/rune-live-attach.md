# Trying an attachment send yourself (probe 10)

Policy (PLAN.md "Builds and account writes"): the default build is mock, `live`
is the real account read-only, and `live-write` is the read-write client (today:
text, replies, one attachment, own-reaction toggle). Agents never run `live-write`
against the account; only the user does. This is the recipe for the manual pass
that proves the upload path (the old parity-audit probe 10 and the P12
text/reply recipe; see `docs/architecture.md`).

## Build

```sh
cd /home/jon/beeper-lite
nix develop -c cargo build -p booplet-rune --features live,live-write -j 3
./target/debug/booplet-rune
```

`live-write` is off by default and implies `live`; a default build has no upload
call site at all. Run this build only for the session below.

## What to try (one room you own, or a room where a mistake is harmless)

1. **Plain text.** Type a short message, press Enter. One bubble; the pending
   clock `◷` walks to `✓`, then `✓✓`. Exactly one `m.text` on the other side.
2. **Reply.** Swipe/choose Reply on a message, add a line, send. The quote is
   in the bubble and the receiver sees the canonical reply relation.
3. **One attachment + caption.** Press the paperclip → **File** (or **Photo**),
   choose a small file in the system dialog. The row shows a thumbnail (image)
   or the file's glyph, its name and size; type a caption in the composer.
   - The paperclip and the drop target are the same staging path; you can also
     drag a file onto the composer or paste an image with Ctrl+V.
   - Press Send. The attachment's echo starts pending with the progress ring and
     clock, then settles to sent. The receiver gets one media event whose body
     is your caption and whose `filename` is the file's name.
4. **Too large is local.** With a file over the server's `m.upload.size`, the
   row is refused at staging (toast names both sizes) and nothing is uploaded.
   To see the transport-side gate, use a file that passes staging but is over
   the account's real limit: Send refuses before any upload and the row stays.
5. **Failure + retry.** Put the machine in airplane mode (or drop the network)
   right after pressing Send, then restore it and press **! retry** on the
   failed row. The retry must reuse the same transaction id, so a race with a
   successful first attempt cannot duplicate the event. The bubble keeps its
   position and caption.
6. **Read-only build.** In a `live` (not `live-write`) build, stage a file: the
   row appears locally and Send refuses with "This build cannot send". Nothing
   is uploaded.

## What to report back

- Which probe steps passed, and the media event's `body` / `filename`/`msgtype`
  on the receiving side (or a screenshot of the bubble).
- Whether the progress ring appeared while the echo was pending, and whether it
  unmounted on sent/failed.
- Any upload error text (the toast, or the terminal output). `--trace` is a
  headless QA mode, not a live log, so it does not apply here.
- The server's `m.upload.size` if the too-large path was exercised, and whether
  the file was refused before any upload request (matrix-sdk logs the upload).

## Known limits (by design / documented gaps)

- One attachment per send (the live path is typed for exactly that; galleries
  are forbidden by `scripts/check-readonly.sh`).
- The ring is a time-based working signal, not byte progress: matrix-sdk's
  queued attachment path does not expose per-byte progress to this UI.
- A failed send retried after restarting the app has no in-memory `SendHandle`
  behind its echo; the row can still be retried only while the room is open.
- The real picker is `zenity`/`kdialog`. On a desktop without either, the
  paperclip reports no file was chosen; dropping a file still works.
