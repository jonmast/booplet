#!/usr/bin/env bash
# Assert the Rune pin, its vendored sources and the read-only gate for the port.
#
# Rune has no releases and no semver. Since package P9 it is vendored: `vendor/rune` is a
# byte-for-byte copy of upstream at the rev recorded in `vendor/rune/REV`, wired in by path from
# the workspace root (`rune = { path = ... }` and five `[patch.crates-io]` paths, which Rune
# itself cannot provide: a patch only applies from the workspace being built). A bump is a tested
# event, never a `cargo update` (docs/decisions/ui-toolkit.md, "Bumping Rune").
#
# This gate fails if:
#   - the rev in `vendor/rune/REV` is not the 40-hex rev the ADR pins, or
#   - the workspace gained a `git = "…/rune"` dependency again (that would silently reintroduce
#     the network/local-checkout dependency the vendoring removed), or
#   - a vendored crate is missing, is not the version `Cargo.lock` resolved, or resolved from
#     anywhere but its path (the patch would then not be the patched fork), or
#   - any vendored file differs from `vendor/rune/SHA256SUMS` (i.e. someone edited the fork
#     instead of recording the change as a patch under `vendor/rune/local/` and re-summing), or
#   - the default build could send (`live-write`).
set -euo pipefail
cd "$(dirname "$0")/../.."

VENDOR=vendor/rune
REV=$(tr -d '[:space:]' < "$VENDOR/REV")
if [[ ! "$REV" =~ ^[0-9a-f]{40}$ ]]; then
  echo "ERROR: $VENDOR/REV is not a 40-hex rev: '$REV'" >&2
  exit 1
fi
# The rev is recorded in the ADR and next to the dependency, so a bump cannot update one and
# forget the others.
if ! grep -qF "$REV" docs/decisions/ui-toolkit.md; then
  echo "ERROR: docs/decisions/ui-toolkit.md does not record the vendored rev $REV." >&2
  exit 1
fi
if ! grep -qF "$REV" Cargo.toml; then
  echo "ERROR: Cargo.toml does not record the vendored rev $REV next to the path dependency." >&2
  exit 1
fi

# The workspace depends on Rune only by path. A `git =` entry would re-add a fetch (and could
# disagree with the vendored tree); a registry entry is impossible but equally wrong.
if grep -qF 'github.com/anomalyco/rune"' Cargo.toml crates/*/Cargo.toml; then
  echo "ERROR: a manifest still points Rune at the git remote; it must be a path into $VENDOR." >&2
  grep -nF 'github.com/anomalyco/rune"' Cargo.toml crates/*/Cargo.toml >&2
  exit 1
fi

# The six entries: `rune` itself plus the five crates upstream patches. `tiny-skia-path` is a
# path dependency of Rune's own manifest, not a patch, so the workspace does not name it.
RUNECRATES=(rune rune-motion rune-staging rune-taffy)
PATCHED=(winit parley_engine wgpu-hal accesskit_windows accesskit_macos)
for c in rune; do
  grep -qF "rune = { path = \"$VENDOR/crates/rune\"" Cargo.toml || {
    echo "ERROR: Cargo.toml must depend on rune by path ($VENDOR/crates/rune)." >&2; exit 1; }
done
for c in "${PATCHED[@]}"; do
  grep -qF "$c = { path = \"$VENDOR/vendor/$c\" }" Cargo.toml || {
    echo "ERROR: missing path patch: $c = { path = \"$VENDOR/vendor/$c\" }" >&2; exit 1; }
done

# Every vendored crate is present, version-matches the lock, and the lock resolved it from its
# path (path packages carry no `source` line; the registry/git ones do).
lock_has_path_pkg() { # name version
  local count
  count=$(grep -c "^name = \"$1\"$" Cargo.lock || true)
  if [[ "$count" -ne 1 ]]; then
    echo "ERROR: Cargo.lock has $count entries for $1 (expected exactly 1, from $VENDOR)." >&2
    return 1
  fi
  if grep -A2 "^name = \"$1\"$" Cargo.lock | grep -q '^source = '; then
    echo "ERROR: Cargo.lock resolves $1 from a registry/git source, not from $VENDOR." >&2
    grep -A2 "^name = \"$1\"$" Cargo.lock | grep '^source = ' >&2
    return 1
  fi
  if ! grep -A2 "^name = \"$1\"$" Cargo.lock | grep -qF "version = \"$2\""; then
    echo "ERROR: Cargo.lock resolves $1 at $(grep -A1 "^name = \"$1\"$" Cargo.lock | sed -n 's/version = //p')," >&2
    echo "       but $VENDOR has version $2 (run cargo build once, do not update)." >&2
    return 1
  fi
}
for c in "${RUNECRATES[@]}"; do
  v=$(sed -n 's/^version = "\(.*\)"/\1/p' "$VENDOR/crates/$c/Cargo.toml" | head -n1)
  lock_has_path_pkg "$c" "$v"
done
for c in "${PATCHED[@]}" tiny-skia-path; do
  v=$(sed -n 's/^version = "\(.*\)"/\1/p' "$VENDOR/vendor/$c/Cargo.toml" | head -n1)
  # `tiny-skia-path` legitimately has two lock entries: Rune's patched path copy and resvg's
  # registry copy (the patch is deliberately not global for it).
  if [[ "$c" == tiny-skia-path ]]; then
    grep -q "^name = \"$c\"$" Cargo.lock || {
      echo "ERROR: Cargo.lock has no $c entry for the vendored path copy." >&2; exit 1; }
    grep -A2 "^name = \"$c\"$" Cargo.lock | grep -qF "version = \"$v\"" || {
      echo "ERROR: the vendored $c ($v) is not resolved by Cargo.lock." >&2; exit 1; }
  else
    lock_has_path_pkg "$c" "$v"
  fi
done
if grep -q 'source = "git+https://github.com/anomalyco/rune' Cargo.lock; then
  echo "ERROR: Cargo.lock still has git-sourced Rune packages (stale lock after vendoring)." >&2
  exit 1
fi

# The vendored tree is the pin: SHA256SUMS covers every file except itself, including the local
# patches under `local/` that fork it deliberately (see `vendor/rune/local/README.md`).
if ! ( cd "$VENDOR" && sha256sum --quiet -c SHA256SUMS >/dev/null ); then
  echo "ERROR: $VENDOR differs from SHA256SUMS; do not edit the vendored fork." >&2
  ( cd "$VENDOR" && sha256sum --quiet -c SHA256SUMS 2>&1 | head -20 ) >&2
  echo "       Record the change as a patch under $VENDOR/local/ and re-run the sums" >&2
  echo "       (docs/decisions/ui-toolkit.md, 'Bumping Rune')." >&2
  exit 1
fi
# ... and it covers every file: a dropped-in file is a fork too.
extra=$(comm -13 \
  <(sed -n 's/^[0-9a-f]\{64\}  \.\///p' "$VENDOR/SHA256SUMS" | sort) \
  <(cd "$VENDOR" && find . -type f ! -name SHA256SUMS | sed 's|^\./||' | sort))
if [[ -n "$extra" ]]; then
  echo "ERROR: $VENDOR has files SHA256SUMS does not list:" >&2
  printf '  %s\n' $extra >&2
  exit 1
fi
# ... and every local patch that forks it has a file to re-apply after a bump, with the README
# that says how (a bump that copies upstream over the tree wipes both).
[[ -s "$VENDOR/local/README.md" ]] || {
  echo "ERROR: missing $VENDOR/local/README.md (the local patch record)." >&2; exit 1; }
for p in "$VENDOR"/local/*.patch; do
  [[ -s "$p" ]] || { echo "ERROR: missing local patch $p." >&2; exit 1; }
  grep -qF "$(basename "$p")" "$VENDOR/local/README.md" || {
    echo "ERROR: $p is not described in $VENDOR/local/README.md." >&2; exit 1; }
done
# ... and the six patch files that document how the patched crates differ ship with it.
for c in "${PATCHED[@]}" tiny-skia-path; do
  [[ -s "$VENDOR/vendor/$c.patch" ]] || {
    echo "ERROR: missing provenance patch $VENDOR/vendor/$c.patch" >&2; exit 1; }
done
# The inner workspace root must still list what is copied (a new upstream crate without a
# member/exclude entry would otherwise fail the next build in a confusing way).
for c in "${RUNECRATES[@]}" procwatch; do
  grep -qF "\"crates/$c\"" "$VENDOR/Cargo.toml" || {
    echo "ERROR: $VENDOR/Cargo.toml does not list crates/$c as a member." >&2; exit 1; }
done
for c in "${PATCHED[@]}" tiny-skia-path; do
  grep -qF "\"vendor/$c\"" "$VENDOR/Cargo.toml" || {
    echo "ERROR: $VENDOR/Cargo.toml does not exclude vendor/$c." >&2; exit 1; }
done

# The default build must be unable to send.
if grep -qE '^default\s*=\s*\[.*live-write' crates/ui-rune/Cargo.toml; then
  echo "ERROR: live-write must not be a default feature of ui-rune." >&2
  exit 1
fi
if ! grep -q 'live-write = \[' crates/ui-rune/Cargo.toml; then
  echo "ERROR: crates/ui-rune must keep the live-write feature gate." >&2
  exit 1
fi
if ! grep -rqF 'cfg!(feature = "live-write")' crates/ui-rune/src; then
  echo "ERROR: AppState::can_compose must check the live-write feature." >&2
  exit 1
fi

echo "rune pin: OK ($REV; vendored $VENDOR, 6 patch entries, lock resolves the vendored paths, live-write off by default)"
