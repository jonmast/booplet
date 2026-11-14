# Headless QA harness (beeper-lite)

Isolated headless sway + frozen app binary for parallel UI QA. Each session owns
its own `XDG_RUNTIME_DIR`, Wayland display, `SWAYSOCK`, D-Bus session bus and
config/data/cache dirs under `/tmp/blqa/<name>`, so many agents can run at once.
`BEEPER_MOCK=1` is always forced; the D-Bus bus is private, so the real Secret
Service/keyring is never reachable.

```console
scripts/qa/snapshot-bin.sh                 # build once, freeze /tmp/blqa/bin/current
scripts/qa/session.sh start qa1 --size 1280x800 --theme dark --chats 100
eval "$(scripts/qa/session.sh env qa1)"    # optional: direct grim/swaymsg use
scripts/qa/session.sh click qa1 240 300    # open an inbox row (logical px)
scripts/qa/session.sh key qa1 -M ctrl -s 50 -k k -s 50 -m ctrl
scripts/qa/session.sh shot qa1 /tmp/qa1.png
scripts/qa/session.sh tree qa1             # window rects, visible/focused
scripts/qa/session.sh rss qa1; scripts/qa/session.sh log qa1
scripts/qa/session.sh resize qa1 1000x700 2
scripts/qa/session.sh stop qa1             # stopall also available
```

- **Coordinates:** `click`/`move`/`scroll`/`tree`/`grim -g` use *logical* px in
  the `--size` space. Screenshots are *physical* px: `logical × --scale`. At
  `--scale 2`, a click at `(200,150)` is at `(400,300)` in the PNG.
- **Verify a click:** take a `shot` before and after, and diff it
  (`sha256sum`, or compare the chat header). Exit status only means sway accepted
  the event. `tree` confirms window geometry/focus, `log` confirms app warnings.
- **Hover/tooltips:** `move` then `sleep 0.8`; GTK's tooltip delay is ~500 ms.
- **Limits:** pixman + cairo software rendering (no GPU/dmabuf; shadows and
  animations can differ, screenshots are slower); `grim -c` draws the cursor but
  with the default theme; fractional scales round the physical mode; `wtype`
  sends keysyms and can drop very fast modifier chords — add `-s 40`/`-s 60`
  steps as above; use `type` for arbitrary text; `--chats` changes only mock data.
