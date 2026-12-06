# Vendored Rune (package P9)

Rune is pinned by exact git rev, has no releases and is not on crates.io. This tree is the
upstream source at that rev, copied in so a build needs neither the network nor a local checkout.

- **Upstream:** <https://github.com/anomalyco/rune>
- **Rev:** `d8ddf640d0ce12484654522433c08d3dbcdac420` (`dev`, 2026-12-06 01:50 UTC) — also in
  [`REV`](REV) and `docs/decisions/ui-toolkit.md`. The first bump from the bake-off's
  `2c4cf4d91a1a696408a5dc2d4d4699a18fa25b91` (`docs/research/rune-upgrade.md`).
- **Size:** 71 MB / 3.7k files, of which 44 MB is `crates/rune`, 13 MB the other Rune crates and
  14 MB the patched crates. Upstream's `.git` is not included.

Upstream publishes nothing yet: no tags, no GitHub releases, and the `rune-ui` development
snapshots its `scripts/publish-crates.sh` can stage are not on crates.io (`rune` on crates.io is
the unrelated rune-rs language). Re-check that before the next bump.

## What is here and how it is wired

```
crates/rune            the runtime (rune)
crates/rune-core       shared types           crates/rune-edit     text editing/keys
crates/rune-gpu        renderer               crates/rune-image    image decode
crates/rune-justify    justification          crates/rune-media    audio/video
crates/rune-motion     springs/presence       crates/rune-spell    spelling
crates/rune-staging    per-frame GPU uploads  crates/rune-taffy    layout store
crates/rune-text       shaping/fonts
crates/procwatch       optional `frame-profile` dep; needed for manifest resolution
vendor/wgpu-hal               wgpu-hal 30.0.1               + vendor/wgpu-hal.patch
vendor/naga                   naga 30.0.1                   + .patch
vendor/winit                  winit 0.30.13                 + .patch
vendor/sctk-adwaita           sctk-adwaita 0.10.1           + .patch
vendor/parley_engine          parley_engine 0.12.0          + .patch
vendor/accesskit_windows      accesskit_windows 0.35.2      + .patch
vendor/accesskit_atspi_common accesskit_atspi_common 0.21.1 + .patch
vendor/accesskit_unix         accesskit_unix 0.24.1         + .patch
vendor/accesskit_macos        accesskit_macos 0.27.2        + .patch
vendor/tiny-skia-path         rune-tiny-skia-path 0.11.4    + .patch   (a path dep of rune-text)
```

The crate set is the path-dependency closure of `crates/rune` in upstream's workspace; upstream's
other crates (rune-kit, rune-cli, rune-mac, …) are not copied.

`Cargo.toml` at booplet's root owns the wiring:

- `rune = { path = "vendor/rune/crates/rune", features = ["tooling"] }`
- `[patch.crates-io]` names the nine patched third-party crates by path, mirroring upstream's root
  patch table. `tiny-skia-path` needs no patch entry: `crates/rune-text/Cargo.toml` names it as a
  path dependency, under the package name `rune-tiny-skia-path`.
- The root workspace has `exclude = ["vendor"]`, so these crates are not workspace members and
  `cargo build --workspace`/`cargo test --workspace` cannot start building Rune's own test suite.
- `vendor/rune/Cargo.toml` is the minimal workspace root the vendored crates need (they inherit
  `edition`, `license`, `[lints]` and their dependency versions from Rune's workspace). It mirrors
  upstream's `[workspace.package]`, external `[workspace.dependencies]` and `[workspace.lints]`
  verbatim; only `members`, the internal dependency entries and the patch table are trimmed. A
  `[patch]` only applies from the workspace actually being built, which is why the patch table is
  at booplet's root and not here.
- `Cargo.lock` keeps the wgpu family at 30.0.1, as upstream's lock does: the vendored `naga` is
  30.0.1, and with wgpu 30.0.2 the patch goes unused (`check-rune-pin.sh` fails on any
  `[[patch.unused]]`).

The patch table is applied to the **whole** workspace. The vendored sources are copies: no line is
edited except through the recorded patches in `local/`.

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
SRC=/tmp/rune-up; git -C $SRC checkout <new 40-hex rev>   # a clone of upstream
rm -rf vendor/rune/crates vendor/rune/vendor && mkdir vendor/rune/crates vendor/rune/vendor
for c in procwatch rune rune-core rune-edit rune-gpu rune-image rune-justify rune-media \
  rune-motion rune-spell rune-staging rune-taffy rune-text; do rsync -a "$SRC/crates/$c" vendor/rune/crates/; done
for v in accesskit_atspi_common accesskit_macos accesskit_unix accesskit_windows naga \
  parley_engine sctk-adwaita tiny-skia-path wgpu-hal winit; do rsync -a "$SRC/vendor/$v" vendor/rune/vendor/; done
cp "$SRC"/vendor/*.patch vendor/rune/vendor/
git -C $SRC rev-parse HEAD > vendor/rune/REV
# then: the bump checklist in the ADR (local patches, sums, build, matrix diff, trace diff, commit)
```

Recompute the crate list from upstream's `crates/rune/Cargo.toml` path closure each time; it grew
from four crates to twelve between the first two pins.

If upstream adds or removes a workspace crate or a patched crate, update the members/exclude
lists in `vendor/rune/Cargo.toml`, the paths in the root `Cargo.toml`, and
`scripts/qa/check-rune-pin.sh` in the same commit. The pin script lists the expected crates.
