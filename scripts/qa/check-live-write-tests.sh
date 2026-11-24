#!/usr/bin/env bash
# The composer's live-write hand-offs are compiled out by default, so the plain
# `cargo test --workspace` never exercises them. Run the ui-rune unit tests with
# `live-write` on (mock backend only; no session, no account) so a composer
# change that bypasses `Backend::send_outgoing` cannot rot them silently
# (booplet-3fl).
#
# Run inside the devshell:
#
#   nix develop -c scripts/qa/check-live-write-tests.sh
#
# Extra cargo flags pass through (`--locked --offline` in CI).
set -euo pipefail
cd "$(dirname "$0")/../.."

exec cargo test -p booplet-rune --features live-write --lib "$@"
