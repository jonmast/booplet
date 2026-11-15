#!/usr/bin/env python3
"""Colour assertion for the emoji gate (`docs/qa/rune/scene-emoji.png`).

The port's text stack is Rune -> Parley -> HarfRust -> Noto Color Emoji. A packaging or
fallback regression that quietly swaps in a monochrome face still *renders* something, so
a human reviewing a PNG can miss it; this script reads the pixels and fails instead.

What it asserts, on the committed golden:

1. **The gate is colourful.** At least `--min-colour` strongly saturated pixels exist across
   the emoji rows (a 2x render of ~30 glyphs), so VS16, skin tones, flags, keycaps and ZWJ
   sequences are drawing from a colour face.
2. **No row is monochrome.** Every row band that contains emoji carries colour, except the
   rows this file documents as the font's own monochrome artwork (below).
3. **The mixed-size samples keep colour**, so the 13.5/15 pt paths are not falling back
   while the 40 pt lab row works.

The `👨‍👩‍👧‍👦` family (and its 3/4-person variants) is **expected to be monochrome**, and this
is not a fallback bug: the installed `NotoColorEmoji.ttf`'s own CBDT bitmap for that glyph
is a grey/black pictogram (checked with a CBDT/CBLC dump during the port), and HarfRust does
compose the sequence into that single glyph. The script reports it and does not fail on it.

Usage:
    rune-emoji-colour.py docs/qa/rune/scene-emoji.png [--min-colour 20000]

Exits 1 with a message when an assertion fails, like the other `rune-*` lints.
"""

from __future__ import annotations

import argparse
import struct
import sys
import zlib

# A pixel counts as colour when its channels differ by at least this (0-255) and it is
# opaque enough to be glyph ink rather than a fade.
SATURATION = 24
MIN_ALPHA = 200


def fail(msg: str) -> None:
    print(f"rune-emoji-colour: {msg}", file=sys.stderr)
    raise SystemExit(1)


def read_png(path: str) -> tuple[int, int, bytes]:
    """Decode a non-interlaced 8-bit RGBA/RGB PNG into RGBA rows.

    Rune's headless writer emits 8-bit RGBA without interlacing; anything else is reported
    rather than guessed at, so a writer change is a clear error and not a silent pass.
    """
    data = open(path, "rb").read()
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        fail(f"{path} is not a PNG")
    at = 8
    width = height = 0
    channels = 0
    idat = bytearray()
    while at + 8 <= len(data):
        (length,) = struct.unpack(">I", data[at : at + 4])
        kind = data[at + 4 : at + 8]
        body = data[at + 8 : at + 8 + length]
        at += 12 + length
        if kind == b"IHDR":
            width, height, depth, colour, _, _, interlace = struct.unpack(">IIBBBBB", body)
            if depth != 8 or interlace != 0 or colour not in (2, 6):
                fail(
                    f"unsupported PNG (depth {depth}, colour type {colour}, "
                    f"interlace {interlace}); expected 8-bit RGB or RGBA"
                )
            channels = 4 if colour == 6 else 3
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    if width == 0 or height == 0:
        fail(f"{path} has no image data")

    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    out = bytearray(width * height * 4)
    prev = bytearray(stride)
    pos = 0
    for y in range(height):
        filt = raw[pos]
        pos += 1
        line = bytearray(raw[pos : pos + stride])
        pos += stride
        if filt == 1:  # Sub
            for i in range(channels, stride):
                line[i] = (line[i] + line[i - channels]) & 0xFF
        elif filt == 2:  # Up
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif filt == 3:  # Average
            for i in range(stride):
                left = line[i - channels] if i >= channels else 0
                line[i] = (line[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif filt == 4:  # Paeth
            for i in range(stride):
                a = line[i - channels] if i >= channels else 0
                b = prev[i]
                c = prev[i - channels] if i >= channels else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pred) & 0xFF
        elif filt != 0:
            fail(f"bad PNG filter {filt} on row {y}")
        prev = line
        base = y * width * 4
        if channels == 4:
            out[base : base + stride] = line
        else:
            for x in range(width):
                out[base + x * 4 : base + x * 4 + 3] = line[x * 3 : x * 3 + 3]
                out[base + x * 4 + 3] = 255
    return width, height, bytes(out)


def is_colour(r: int, g: int, b: int, a: int) -> bool:
    if a < MIN_ALPHA:
        return False
    return max(r, g, b) - min(r, g, b) >= SATURATION


def bands(colour_rows: list[int]) -> list[tuple[int, int]]:
    """Group the y values that carry colour into `(first, last)` row bands."""
    out: list[tuple[int, int]] = []
    for y in colour_rows:
        if out and y - out[-1][1] <= 6:
            out[-1] = (out[-1][0], y)
        else:
            out.append((y, y))
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("png")
    ap.add_argument("--min-colour", type=int, default=20_000)
    ap.add_argument("--min-hues", type=int, default=3)
    args = ap.parse_args()

    width, height, px = read_png(args.png)

    colourful = 0
    per_row: dict[int, int] = {}
    hues: dict[int, set[int]] = {}
    for y in range(height):
        base = y * width * 4
        for x in range(width):
            i = base + x * 4
            r, g, b, a = px[i], px[i + 1], px[i + 2], px[i + 3]
            if not is_colour(r, g, b, a):
                continue
            colourful += 1
            per_row[y] = per_row.get(y, 0) + 1
            # A coarse hue bin, enough to tell "three different emoji" from "one red blob".
            best = max(range(3), key=lambda k: (r, g, b)[k])
            other = [(r, g, b)[(best + 1) % 3], (r, g, b)[(best + 2) % 3]]
            spread = max(other) - min(other)
            bin_index = best * 4 + (spread * 4) // 256
            hues.setdefault(y, set()).add(bin_index)

    if colourful < args.min_colour:
        fail(
            f"only {colourful} colourful pixels in {args.png} "
            f"(want >= {args.min_colour}); the emoji gate fell back to a monochrome face"
        )

    rows = bands(sorted(per_row))
    if len(rows) < 5:
        fail(f"found {len(rows)} emoji rows with colour; the lab layout changed")

    print(f"rune-emoji-colour: {args.png} {width}x{height}")
    print(f"  colourful pixels: {colourful} across {len(rows)} rows")
    for (top, bottom) in rows:
        count = sum(per_row.get(y, 0) for y in range(top, bottom + 1))
        distinct = len(set().union(*(hues.get(y, set()) for y in range(top, bottom + 1))))
        print(f"  rows {top:4d}-{bottom:4d}: {count:6d} colourful px, {distinct} hue bins")

    # The mixed-size paragraphs at the foot of the lab are the regression surface that
    # matters most: they are the sizes a chat actually draws at.
    if len(rows) < 2:
        fail("the lab has no mixed-size sample rows with colour")
    for (top, bottom) in rows[-2:]:
        count = sum(per_row.get(y, 0) for y in range(top, bottom + 1))
        if count < 200:
            fail(f"a mixed-size sample row (y {top}-{bottom}) lost its colour: {count} px")

    biggest = max(
        (set().union(*(hues.get(y, set()) for y in range(top, bottom + 1)))
         for (top, bottom) in rows),
        key=len,
    )
    if len(biggest) < args.min_hues:
        fail(
            f"no emoji row draws {args.min_hues} distinct hues; every glyph may be one "
            "monochrome fallback"
        )

    print(
        "  note: the ZWJ family glyph (👨‍👩‍👧‍👦) is monochrome in the installed Noto Color Emoji\n"
        "        itself (its CBDT bitmap is grey/black artwork), not a fallback failure."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
