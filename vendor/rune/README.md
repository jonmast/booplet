# Vendored Rune (package P9)

Rune is pinned by exact git rev, has no releases and is not on crates.io. This tree is the
upstream source at that rev, copied in so a build needs neither the network nor a local checkout.

- **Upstream:** <https://github.com/anomalyco/rune>
- **Rev:** `2c4cf4d91a1a696408a5dc2d4d4699a18fa25b91` (`dev`, 2026-11-15 03:51 UTC) — also in
  [`REV`](REV) and `docs/decisions/ui-toolkit.md`. The rev the bake-off was measured and
  gate-tested on.
- **Size:** 29 MB / 1.6k files, of which 21 MB is `crates/rune` and 6.8 MB the patched crates.
  Upstream's 143 MB `.git` is not included.

## What is here and how it is wired

```
crates/rune            the runtime (rune)
crates/rune-motion     springs/presence/matched (rune-motion)
crates/rune-staging    per-frame GPU uploads (rune-staging)
crates/rune-taffy      Rune's layout store (rune-taffy)
crates/procwatch       optional `frame-profile` dep; needed for manifest resolution
vendor/winit             winit 0.30.13          + vendor/winit.patch
vendor/parley_engine     parley_engine 0.12.0   + vendor/parley_engine.patch
vendor/wgpu-hal          wgpu-hal 30.0.1        + vendor/wgpu-hal.patch
vendor/accesskit_windows accesskit_windows 0.35.2 + .patch
vendor/accesskit_macos   accesskit_macos 0.27.2 + .patch
vendor/tiny-skia-path    tiny-skia-path 0.11.4  + .patch   (a path dep of `rune` itself)
```

`Cargo.toml` at beeper-lite's root owns the wiring:

- `rune = { path = "vendor/rune/crates/rune", features = ["tooling"] }`
- `[patch.crates-io]` names the four patched third-party crates by path (winit, parley_engine,
  wgpu-hal, accesskit_windows, accesskit_macos), replacing the five `git = …, rev = …` entries the
  pin used before vendoring. `tiny-skia-path` needs no patch entry: `crates/rune/Cargo.toml`
  already names it as a path dependency (`../../vendor/tiny-skia-path`).
- The root workspace has `exclude = ["vendor"]`, so these crates are not workspace members and
  `cargo build --workspace`/`cargo test --workspace` cannot start building Rune's own test suite.
- `vendor/rune/Cargo.toml` is the minimal workspace root the vendored crates need (they inherit
  `edition`, `license` and `[lints]` from Rune's workspace). It mirrors upstream's
  `[workspace.package]`/`[workspace.lints]` verbatim; only `members` and the patch table are
  trimmed. A `[patch]` only applies from the workspace actually being built, which is why the
  patch table is at beeper-lite's root and not here.

The patch table is applied to the **whole** workspace, GTK app included — but none of the five
patched crates is in the GTK app's tree, so `crates/app` is unaffected (it keeps building, see
the CI job). The vendored sources are copies: no line is edited.

## Provenance and the integrity check

`SHA256SUMS` is a sha256 of every file here (paths relative to this directory). Cargo does not
verify it; `scripts/qa/check-rune-pin.sh` does, so an edit to a vendored source is a red gate
instead of a silent fork:

```sh
cd vendor/rune && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
```

Re-copying the same rev reproduces the same tree, therefore the same sums. A bump regenerates
them together with the new `REV`.

## Bumping Rune

Never `cargo update` the Rune entries. The full, ordered checklist lives in
`docs/decisions/ui-toolkit.md` ("Bumping Rune") — the short form:

```sh
REV=<new 40-hex rev>; SRC=~/.cargo/git/checkouts/rune-*/$REV   # produced by `cargo fetch`
rsync -a --delete "$SRC/crates/rune" "$SRC/crates/rune-motion" "$SRC/crates/rune-staging" \
  "$SRC/crates/rune-taffy" "$SRC/crates/procwatch" vendor/rune/crates/
rsync -a --delete "$SRC/vendor/accesskit_macos" "$SRC/vendor/accesskit_windows" \
  "$SRC/vendor/parley_engine" "$SRC/vendor/tiny-skia-path" "$SRC/vendor/wgpu-hal" \
  "$SRC/vendor/winit" vendor/rune/vendor/
cp "$SRC"/vendor/*.patch vendor/rune/vendor/
printf '%s\n' "$REV" > vendor/rune/REV
# then: the bump checklist in the ADR (build, matrix diff, trace diff, changelog, commit)
```

If upstream adds or removes a workspace crate or a patched crate, update the members/exclude
lists in `vendor/rune/Cargo.toml`, the paths in the root `Cargo.toml`, and
`scripts/qa/check-rune-pin.sh` in the same commit. The pin script lists the expected crates.
