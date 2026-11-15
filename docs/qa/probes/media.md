# Probe: media — **PARTIAL** (interrupted twice by coordinator 503s; ~50 min wall clock, most of it waiting on provider restarts)

Binary: `/tmp/blqa/bin/current` (first pass ran on `ac4db01-dirty`, session `media-1`;
spot-check re-run after restart on the newer `current`, session `media-2`).
Scale 1 / light / 1280x800. Screenshots: `docs/qa/probes/media/`.

## Severity counts (so far): P1 = 2, P2 = 1, P3 = 1

### P1-1. Viewer window opens **unfocused** — Esc/keyboard dead until you click inside it
- **Repro:** open any gallery image (e.g. Hugo Okafor 2-up at `(560,190)`), then press
  `key … -k Escape` without clicking the viewer first.
- **Expected:** viewer takes focus on `present()`; Esc closes it (viewer.rs:252, and the
  close button tooltip literally says "Close · Esc").
- **Actual:** `tree` reports `Media … focused: false` while `beeper` keeps focus; Esc does
  nothing (window stays). Clicking anywhere inside the viewer (`640,400`) flips focus to
  `Media`, then Esc closes it. Reproduced on both binaries.
- **Screenshot:** `media/10-viewer.png` (open, unfocused) vs `media/11-after-esc.png`
  (still open after Esc).
- **Location:** `crates/app/src/ui/viewer.rs:288` — `window.present()` on a transient
  window apparently doesn't move keyboard focus in this WM/Adw setup; likely needs
  `present_with_time`/`set_focus` or a `map` handler grabbing focus.
- Note: this is new information beyond ui-qa-report P2-7 (which only says Esc works —
  it does, but only after a click).

### P1-2. Zoom is label-only: the image never actually rescales (wheel, +/− buttons, keyboard)
- **Repro:** open viewer, click inside to focus, `move` the pointer out of the way
  (`1140,770`), `shot` (baseline), then click the `+` button 5× (or `scroll … -300`,
  or `key … -k minus`), `move` back to the same spot, `shot` again.
- **Expected:** image visibly larger/smaller; only the % label changes *along with* it.
- **Actual:** zoom label cycles correctly (`Fit` → `130%` → `220%` → `371%` → `600%`),
  but a 700×500 crop of the image area is **byte-identical** (md5) between `Fit` and
  `371%`/`600%` states, on both binaries:
  - `fitB` vs `zoomB`: `f4a3bb46111e3bbee422593bf04bfb89` = same
  - `f1` vs `f2` (new binary): same
  - `20-fit` vs `21-z130`, `25-fitcursor` vs `26-zoomed`: same
  Drag-pan likewise: `27-prepan` vs `28-midpan` identical crop.
- **Screenshot evidence:** `media/19-film2.png` … `media/26-zoomed.png` (labels differ,
  picture doesn't).
- **Suspected location:** `crates/app/src/ui/viewer.rs:365-366` —
  `let zoom = self.zoom.clone(); let pan = self.pan.clone();` inside `load_image`
  **copies the `Cell` value** at closure-construction time instead of sharing it, so the
  draw func always renders with the zoom/pan captured when the image was loaded;
  `set_zoom()` only calls `queue_draw()`. Fix: capture `Rc`/`Cell` clones that are
  re-read (`zoom.get()`) — i.e. clone the `Cell` by `Rc`, or re-set the draw func.

### P2-1. RSS after 10 open/close cycles: grew, but bounded (informational)
- Session `media-1`, viewer opened+closed 10× at `(830,238)` / close `(137,41)`:
  - before: `rss_kb=70380` (68.7 MiB), `hwm_kb=101976`
  - after:  `rss_kb=71864` (70.2 MiB), `hwm_kb=101976` (unchanged)
- +1.5 MiB over 10 cycles, peak not pushed — no unbounded leak seen in this short run.
  (ui-qa-report already tracks viewer/cache growth as P2-10-adjacent; not a new ID.)

### P3-1. Zoom label reads `600%` but `+` at max still "works"
- Clicking `+` while at the 6.0× clamp keeps the label at `600%` (no disabled state /
  no further change) — harmless, but the button gives no feedback that it's clamped.

## Works well
- **Viewer opens as its own `Media` window** (1060×760, transient for main) — matches
  ui-qa-report P2-7; reused that ID rather than filing anew.
- **2-image gallery grid** renders correctly inline (Hugo Okafor, blurhash placeholders,
  rounded tiles, reaction pill under it) — `media/01-start.png`, `media/08-hugo.png`.
- **Filmstrip navigation works:** clicking thumb 2 switches to `Photo · 2 of 2`, resets
  zoom label to `Fit`, moves the active ring — `media/19-film2.png`.
- **Close control works:** `×` at `(137,41)` closes the viewer and returns focus to the
  main window; `tree` shows only `beeper` afterwards; RSS dropped after close
  (91.6 → 86.6 MiB in one cycle).
- **Esc closes the viewer once the viewer has focus** (see P1-1).
- **Blurhash placeholders** decode and paint for both inline tiles and viewer/filmstrip
  thumbs (pinkish gradients visible everywhere; no solid-grey "missing image" boxes).
- **Video thumbnail** with centred play glyph renders inline (Apartment 4B
  `I think we're overthinking it`, `media/…` see `/tmp/cur.png` captured during run —
  not yet copied into `docs/qa/probes/media/`).
- **Log clean for media:** no GTK criticals/panics from viewer open/close/zoom/filmstrip
  (only the pre-existing sidebar `AdwBin 300 vs 138` allocation spam = ui-qa-report P2-2,
  and two `Theme parser error … No property named "display"` = likely P2-3-adjacent).

## Could not test (cut short by interrupts)
- **Galleries of 3, 4, 5+ images** — mock backend only guarantees a 2-run near the tail
  (`backend.rs:1062`); I opened 9 chats (`media/30-trail.png`, `31-…`, `/tmp/scan-*.png`)
  and never found a ≥3 run, so filmstrip overflow / grid layout at 3–5 items is untested.
- **Video playback in the viewer** (GStreamer pipeline, "Preparing video…" path) — not
  reached; only the inline thumbnail was seen.
- **File cards** (`MediaKind::File`, `model.rs:137`) — mock backend never emits
  `MediaKind::File` (`backend.rs:955-958` only Image/Voice/Video), so file cards are
  **unreachable with mock data**; would need a live account or a mock-data addition.
- **Scale 2** — never started (`media-2` was scale 1; the scale-2 run was queued behind
  the coordinator stop).
- **Double-click fit/2× toggle** (`viewer.rs:231`) — partially exercised, results
  confounded by the P1-2 zoom bug.
- **Dark theme** viewer styling.

## Suggested resume order
1. P1-2 zoom (verify fix with a pixel-diff, it's a 3-line suspected fix in `viewer.rs`).
2. P1-1 viewer focus.
3. Scale-2 pass + ≥3-image gallery hunt (may need a mock-data tweak to force a 3-run).
