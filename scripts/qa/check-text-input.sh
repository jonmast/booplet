#!/usr/bin/env bash
# Every text field draws its ink from the palette.
#
# Rune's `text_input` defaults to white text, which vanishes on the light
# palette's white cards (QA round 1, P1-2). The port's fields go through
# `view::widgets::text_input`, which takes the skin and sets `.color(sk.text)`.
# A call to Rune's own constructor (bare `text_input(`, `rune::text_input(`) or
# a `text_input` imported from `rune` bypasses that, so fail here.
set -euo pipefail
cd "$(dirname "$0")/../.."

WRAPPER=crates/ui-rune/src/view/widgets.rs

hits=$(
  grep -rn --include='*.rs' 'text_input' crates/ui-rune/src \
    | grep -v "^${WRAPPER}:" \
    | grep -v 'widgets::text_input(' \
    | grep -v '^[^:]*:[0-9]*: *//' \
    || true
)

if [[ -n "$hits" ]]; then
  echo "check-text-input: a text field bypasses view::widgets::text_input" >&2
  echo "  (Rune's text_input paints white; the wrapper sets Skin::text)" >&2
  echo "$hits" >&2
  exit 1
fi

echo "check-text-input: OK (every field uses view::widgets::text_input)"
