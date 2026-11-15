#!/usr/bin/env python3
"""Attachment lint for the composer's emoji picker, over `beeper-lite-rune --trace`.

The GTK picker opened in the middle of the message pane. The port claims a different
thing, and this script checks the claim on the runtime's own trace rather than on a
screenshot:

1. **Anchored above the composer.** At rest the panel's width and x are the composer
   box's, and its bottom edge sits `GAP` points above the composer's top edge.
2. **Grown out of the emoji button.** While opening and closing, the panel scales about
   the button's corner: its bottom edge never moves, and its right edge travels only a
   small fraction of the distance the left edge does. (A centre pivot would move both
   edges equally; a left pivot would move the right edge most.)
3. **Never off-window**, at any frame of either transition.
4. **Reverses on close and ends at rest**: the panel shrinks on the way out, is gone
   afterwards, and the trailing frames are idle.

Usage:
    rune-emoji-lint.py emoji.jsonl [--width W] [--height H] [--gap 8]

The trace is the same JSONL `scripts/qa/rune-motion-lint.py` reads; this script is the
geometry half and the motion lint stays the at-rest/duration half.
"""

from __future__ import annotations

import argparse
import json
import sys


def fail(msg: str) -> None:
    print(f"rune-emoji-lint: {msg}", file=sys.stderr)
    raise SystemExit(1)


def seg(name: str) -> str:
    return name.rsplit("/", 1)[-1]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("trace")
    ap.add_argument("--width", type=float, default=None)
    ap.add_argument("--height", type=float, default=None)
    ap.add_argument("--gap", type=float, default=8.0)
    args = ap.parse_args()

    header = None
    names: dict[int, str] = {}
    picker_ids: set[int] = set()
    composer_ids: set[int] = set()
    button_ids: set[int] = set()
    # id -> (t, x, y, w, h, opacity)
    live: dict[int, tuple[float, float, float, float, float, float]] = {}
    # id -> list of states, in frame order
    history: dict[int, list[tuple[float, float, float, float, float, float]]] = {}
    frames: list[float] = []
    idle_tail = 0

    with open(args.trace, encoding="utf-8") as fh:
        for line_no, raw in enumerate(fh, 1):
            raw = raw.strip()
            if not raw:
                continue
            try:
                line = json.loads(raw)
            except json.JSONDecodeError as exc:
                fail(f"line {line_no}: invalid JSON: {exc}")
            if header is None and line.get("type") == "header":
                header = line
                continue
            if "t" not in line:
                continue
            t = float(line["t"])
            frames.append(t)
            for m in line.get("m", []):
                eid = int(m["id"])
                name = m.get("nm") or ""
                names[eid] = name
                s = seg(name)
                if s == "picker":
                    picker_ids.add(eid)
                elif s == "composer-box":
                    composer_ids.add(eid)
                elif s == "composer-emoji":
                    button_ids.add(eid)
            for gone in line.get("g", []):
                live.pop(int(gone), None)
            for row in line.get("e", []):
                eid = int(row[0])
                live[eid] = (t, *map(float, row[1:5]), float(row[5]))
            # A picker still in `live` at this frame is on screen; ids appear in the
            # trace's first `m` only, so a not-yet-described id has no name and is
            # simply skipped.
            for eid in list(live):
                name = names.get(eid, "")
                if seg(name) in ("picker", "composer-box", "composer-emoji"):
                    history.setdefault(eid, []).append(live[eid])
            animating = bool((line.get("quality") or {}).get("animating"))
            idle_tail = idle_tail + 1 if not animating else 0

    if header is None:
        fail("no header line: is this a Rune --trace file?")
    if not frames:
        fail("no frames in the trace")
    if not picker_ids:
        fail("the trace never contains the emoji picker (key 'picker')")
    if not composer_ids:
        fail("the trace never contains the composer box (key 'composer-box')")

    width = args.width if args.width is not None else float(header.get("width", 0))
    height = args.height if args.height is not None else float(header.get("height", 0))
    if width <= 0 or height <= 0:
        fail("the header has no window size; pass --width/--height")

    def at(t: float, ids: set[int]) -> tuple[float, float, float, float] | None:
        """The state of the first element in `ids` closest to (and not after) `t`."""
        best = None
        for eid in ids:
            for state in history.get(eid, []):
                if state[0] <= t + 0.001:
                    if best is None or state[0] > best[0]:
                        best = state
        return None if best is None else best[1:5]

    # The picker's first run: the first id that ever appears.
    first_t = min(st[0] for eid in picker_ids for st in history.get(eid, []) if st)
    run_id = next(
        eid for eid in picker_ids if history.get(eid) and history[eid][0][0] == first_t
    )
    run = history[run_id]
    if len(run) < 6:
        fail(f"the open transition is not observable ({len(run)} frames)")

    # 1. Every frame is inside the window.
    for t, x, y, w, h, _op in run:
        if x < -0.5 or y < -0.5 or x + w > width + 0.5 or y + h > height + 0.5:
            fail(
                f"picker off-window at {t:.0f} ms: ({x:.1f},{y:.1f}) {w:.1f}x{h:.1f} "
                f"in {width:.0f}x{height:.0f}"
            )

    # At rest: the last frame before the close where the panel has stopped moving. (The open
    # spring overshoots, so the widest frame is not the settled geometry.)
    widest = max(s[3] for s in run)
    settled = [
        a
        for a, b in zip(run, run[1:])
        if a[5] > 0.995
        and a[3] > 0.9 * widest
        and max(abs(a[i] - b[i]) for i in (1, 2, 3, 4)) < 0.2
    ]
    if not settled:
        fail("the panel never comes to rest before it closes")
    rest = settled[-1]
    rest_index = run.index(rest)
    first = run[0]
    rest_t, rx, ry, rw, rh, rop = rest
    if rop < 0.99:
        fail(f"the panel never settles opaque (max opacity {rop:.2f})")
    if first[3] > rw - 40.0:
        fail(f"the panel does not grow: first width {first[3]:.1f}, rest {rw:.1f}")

    composer = at(rest_t, composer_ids)
    if composer is None:
        fail("the composer box is not in the trace at the picker's rest frame")
    cx, cy, cw, _ch = composer
    if abs(rw - cw) > 2.0:
        fail(f"the picker is {rw:.1f} wide, the composer {cw:.1f}: not the composer's panel")
    if abs(rx - cx) > 1.5:
        fail(f"the picker starts at {rx:.1f}, the composer at {cx:.1f}: not aligned")
    gap = cy - (ry + rh)
    if abs(gap - args.gap) > 2.0:
        fail(f"the picker sits {gap:.1f} pt above the composer, expected {args.gap:.0f}")

    # 2. The pivot is the button's corner: the bottom edge is fixed, the right edge barely
    # moves, the left edge carries the growth.
    bottoms = [(s[2] + s[4]) for s in run]
    if max(bottoms) - min(bottoms) > 1.0:
        fail(
            "the panel's bottom edge moves while it opens "
            f"({min(bottoms):.1f}..{max(bottoms):.1f}): the pivot is not the bottom edge"
        )
    left_travel = abs(rest[1] - first[1])
    right_travel = abs((rest[1] + rest[3]) - (first[1] + first[3]))
    if left_travel < 20.0:
        fail(f"the panel barely grows ({left_travel:.1f} pt of left-edge travel)")
    if right_travel > left_travel * 0.4:
        fail(
            "the growth is not anchored near the emoji button: "
            f"left edge moved {left_travel:.1f}, right edge {right_travel:.1f} "
            "(a centre pivot moves both equally)"
        )
    button = at(rest_t, button_ids)
    if button is not None:
        bx, _by, bw, _bh = button
        if bx + bw * 0.5 < rx + rw * 0.6:
            fail(
                f"the emoji button (centre {bx + bw * 0.5:.1f}) is not on the panel's "
                f"anchor side (panel {rx:.1f}..{rx + rw:.1f})"
            )

    # 3. The close reverses into the same corner, then the panel is gone.
    after = run[rest_index + 1 :]
    if not after:
        fail("the trace ends before the picker closes (the script needs an Escape)")
    smallest = min(s[3] for s in after)
    if smallest > rw * 0.9:
        fail(f"the panel does not shrink on close (smallest width {smallest:.1f} of {rw:.1f})")
    exits = [s for s in after if s[3] < rw * 0.95]
    if not exits:
        fail("the panel vanishes without an exit transition")
    exit_bottoms = [s[2] + s[4] for s in exits]
    if max(exit_bottoms) - min(exit_bottoms) > 1.0:
        fail("the exit does not pivot on the same bottom edge as the entrance")
    if idle_tail < 5:
        fail(f"only {idle_tail} idle frame(s) after the close; need 5")

    print(
        "rune-emoji-lint: OK — "
        f"anchored {gap:.1f} pt above the composer, same width ({rw:.0f} pt), "
        f"pivot travel left {left_travel:.0f} / right {right_travel:.1f}, "
        f"{len(run)} enter frames, closed to {smallest:.0f} pt, "
        f"{idle_tail} idle frames"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
