#!/usr/bin/env bash
# Assert the Rune pin and the read-only gate for the port.
#
# Rune has no releases and no semver: the workspace `rune` dependency and all
# five [patch.crates-io] entries must name the same rev, from the workspace
# root, and Cargo.lock must resolve that rev. A bump is a tested event, never a
# `cargo update` (docs/decisions/ui-toolkit.md, package P9).
set -euo pipefail
cd "$(dirname "$0")/../.."

REV=$(sed -n 's/.*rev = "\([0-9a-f]\{40\}\)".*/\1/p' Cargo.toml | sort -u)
COUNT=$(printf '%s\n' "$REV" | sed '/^$/d' | wc -l)
if [[ "$COUNT" -ne 1 ]]; then
  echo "ERROR: Cargo.toml names $COUNT different Rune revs; all six entries must match." >&2
  printf '  %s\n' $REV >&2
  exit 1
fi
REV=$(printf '%s\n' "$REV" | head -n1)

for pat in 'rune = { git = "https://github.com/anomalyco/rune", rev = "' \
           'winit = { git = "https://github.com/anomalyco/rune", rev = "' \
           'parley_engine = { git = "https://github.com/anomalyco/rune", rev = "' \
           'wgpu-hal = { git = "https://github.com/anomalyco/rune", rev = "' \
           'accesskit_windows = { git = "https://github.com/anomalyco/rune", rev = "' \
           'accesskit_macos = { git = "https://github.com/anomalyco/rune", rev = "'; do
  if ! grep -qF "${pat}${REV}\"" Cargo.toml; then
    echo "ERROR: missing or mismatched pin: ${pat}${REV}\"" >&2
    exit 1
  fi
done

# Cargo.lock must have resolved the git dependency at that rev (and no other).
if ! grep -q "source = \"git+https://github.com/anomalyco/rune?rev=${REV}" Cargo.lock; then
  echo "ERROR: Cargo.lock does not resolve Rune at $REV (run cargo build once, do not update)." >&2
  exit 1
fi
if grep -q 'source = "git+https://github.com/anomalyco/rune?rev=' Cargo.lock \
  && [[ $(grep -o 'source = "git+https://github.com/anomalyco/rune?rev=[0-9a-f]*' Cargo.lock | sort -u | wc -l) -ne 1 ]]; then
  echo "ERROR: Cargo.lock contains more than one Rune rev." >&2
  exit 1
fi

# The default build must be unable to send, exactly as in the GTK crate.
if grep -qE '^default\s*=\s*\[.*live-send' crates/ui-rune/Cargo.toml; then
  echo "ERROR: live-send must not be a default feature of ui-rune." >&2
  exit 1
fi
if ! grep -q 'live-send = \[' crates/ui-rune/Cargo.toml; then
  echo "ERROR: crates/ui-rune must keep the live-send feature gate." >&2
  exit 1
fi
if ! rg -q 'cfg!\(feature = "live-send"\)' crates/ui-rune/src; then
  echo "ERROR: AppState::can_compose must check the live-send feature." >&2
  exit 1
fi

echo "rune pin: OK ($REV; six matching entries, one Cargo.lock source, live-send off by default)"
