#!/usr/bin/env python3
"""Motion lint over `beeper-lite-rune --trace out.jsonl`.

Rune's trace is a per-frame JSONL of keyed element geometry, opacity and the
motion flags the runtime itself sets. The three rules a port can regress
silently are all checkable from it:

1. No element animates outside the window.
2. A single animation stays within the budget (default 1.2 s).
3. Nothing is left animating at rest: the trailing frames must have zero
   animating elements (the "idle frames = 0" gate).

Usage:
    rune-motion-lint.py out.jsonl [--width W] [--height H] [--budget-ms 1200]
                                  [--idle-frames 5] [--verbose]
"""

from __future__ import annotations

import argparse
import json
import math
import sys

ANIMATED = 1          # rune_motion::flags::ANIMATED
SCROLLING = 1 << 1
CLIPPED = 1 << 2
FLAG_NAMES = {
    ANIMATED: "animated",
    SCROLLING: "scrolling",
    CLIPPED: "clipped",
}


def die(msg: str) -> None:
    print(f"rune-motion-lint: {msg}", file=sys.stderr)
    raise SystemExit(1)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("trace")
    ap.add_argument("--width", type=float, default=None)
    ap.add_argument("--height", type=float, default=None)
    ap.add_argument("--budget-ms", type=float, default=1200.0)
    ap.add_argument("--idle-frames", type=int, default=5)
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()

    header = None
    frames = 0
    prev_t = -1.0
    latest: dict[int, dict] = {}
    # id -> start time of the current animated run
    run_start: dict[int, float] = {}
    durations: list[tuple[int, float]] = []
    meta: dict[int, str] = {}
    errors: list[str] = []
    trailing_idle = 0
    last_t = 0.0

    with open(args.trace, encoding="utf-8") as fh:
        for line_no, raw in enumerate(fh, 1):
            raw = raw.strip()
            if not raw:
                continue
            try:
                line = json.loads(raw)
            except json.JSONDecodeError as exc:
                die(f"line {line_no}: invalid JSON: {exc}")
            if header is None and line.get("type") == "header":
                header = line
                continue
            if "t" not in line:
                continue
            frames += 1
            t = float(line["t"])
            last_t = t
            if t < prev_t:
                errors.append(f"line {line_no}: time went backwards ({prev_t} -> {t})")
            prev_t = t
            for m in line.get("m", []):
                meta[int(m["id"])] = m.get("nm") or str(m["id"])
            for gone in line.get("g", []):
                latest.pop(int(gone), None)
                run_start.pop(int(gone), None)
            frame_animating = False
            for row in line.get("e", []):
                (eid, x, y, w, h, opacity, _radius, flags) = row[:8]
                eid = int(eid)
                x, y, w, h = map(float, (x, y, w, h))
                animating = bool(int(flags) & ANIMATED)
                frame_animating |= animating
                latest[eid] = {
                    "t": t,
                    "rect": (x, y, w, h),
                    "opacity": float(opacity),
                    "flags": int(flags),
                }
                for value in (x, y, w, h, opacity):
                    if not math.isfinite(value):
                        errors.append(f"{meta.get(eid, eid)}: non-finite geometry at {t} ms")
                if animating and eid not in run_start:
                    run_start[eid] = t
                elif not animating and eid in run_start:
                    durations.append((eid, t - run_start.pop(eid)))
            quality = line.get("quality") or {}
            if quality.get("animating"):
                frame_animating = True
            trailing_idle = trailing_idle + 1 if not frame_animating else 0

    if header is None:
        die("no header line: is this a Rune --trace file?")
    if frames == 0:
        die("no frames in the trace")

    width = args.width if args.width is not None else float(header.get("width", 0))
    height = args.height if args.height is not None else float(header.get("height", 0))
    if width <= 0 or height <= 0:
        die("the header has no window size; pass --width/--height")

    # 1. Nothing animates outside the window.
    outside = []
    for eid, state in latest.items():
        if not state["flags"] & ANIMATED:
            continue
        x, y, w, h = state["rect"]
        if x < -1.0 or y < -1.0 or x + w > width + 1.0 or y + h > height + 1.0:
            outside.append((meta.get(eid, eid), x, y, w, h))
    for name, x, y, w, h in outside[:10]:
        errors.append(
            f"{name}: animating outside the {width:.0f}x{height:.0f} window at "
            f"({x:.1f},{y:.1f}) {w:.1f}x{h:.1f}"
        )
    if len(outside) > 10:
        errors.append(f"... and {len(outside) - 10} more outside-window animations")

    # 2. Duration budget.
    over = [(eid, d) for eid, d in durations if d > args.budget_ms]
    for eid, d in over[:10]:
        errors.append(f"{meta.get(eid, eid)}: animation ran {d:.0f} ms > {args.budget_ms:.0f} ms")
    if len(over) > 10:
        errors.append(f"... and {len(over) - 10} more over-budget animations")

    # 3. At rest: no run left open, and the tail is idle.
    for eid, start in run_start.items():
        errors.append(f"{meta.get(eid, eid)}: still animating at the end (started {start:.0f} ms)")
    if trailing_idle < args.idle_frames:
        (errors.append if trailing_idle else errors.append)(
            f"only {trailing_idle} idle frame(s) at rest; need {args.idle_frames}"
        )

    if args.verbose:
        print(
            f"frames={frames} t_end={last_t:.0f} ms elements={len(latest)} "
            f"animations={len(durations)} longest={max((d for _, d in durations), default=0):.0f} ms "
            f"trailing_idle={trailing_idle}"
        )

    if errors:
        for e in errors:
            print(f"rune-motion-lint: {e}", file=sys.stderr)
        return 1
    print(
        f"rune-motion-lint: OK — {frames} frames, {len(durations)} animations, "
        f"longest {max((d for _, d in durations), default=0):.0f} ms, "
        f"{trailing_idle} idle frames, 0 off-window, 0 left animating"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
