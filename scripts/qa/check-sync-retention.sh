#!/usr/bin/env bash
# Guards the invariant that made the newest messages vanish from an open chat:
# every `booplet` command that runs `/sync` advances the *persisted* sync token, which
# the app shares, so it must also leave the response's events in the shared
# event cache. Otherwise the app starts after those events and its live
# timelines (which can only paginate backwards) never show them.
#
# Read-only: `/sync` with `set_presence=offline`, history GETs and local
# event-cache writes only. No messages, receipts, typing or account-data writes.
#
# Needs a logged-in session (like the other live scripts) and refuses to run
# while the app holds the store.
set -uo pipefail
cd "$(dirname "$0")/../.."

if pgrep -af 'target/(debug|release)/booplet$|target/debug/booplet ' | grep -vq .; then
    echo "check-sync-retention: the app or another booplet run is using the live store; close it first" >&2
    exit 2
fi

BOOPLET_BIN=${BOOPLET_BIN:-${CARGO_TARGET_DIR:-./target}/debug/booplet}
if [[ ! -x $BOOPLET_BIN ]]; then
    echo "check-sync-retention: $BOOPLET_BIN is missing; build with 'cargo build -p booplet-cli'" >&2
    exit 2
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "== booplet inbox-report (syncs through the retaining helper)"
if ! timeout 180 "$BOOPLET_BIN" inbox-report --json >"$tmp/report.json" 2>"$tmp/report.err"; then
    echo "check-sync-retention: 'booplet inbox-report' failed" >&2
    sed -n '1,20p' "$tmp/report.err" >&2
    exit 1
fi
grep -E 'sync events retained' "$tmp/report.err" || {
    echo "check-sync-retention: no retention summary; the syncing command did not report what it kept" >&2
    exit 1
}

echo "== booplet utd-watch (one room, one page; syncs too)"
if ! timeout 180 "$BOOPLET_BIN" utd-watch --rooms 1 --pages 1 >"$tmp/utd.out" 2>"$tmp/utd.err"; then
    echo "check-sync-retention: 'booplet utd-watch' failed" >&2
    sed -n '1,20p' "$tmp/utd.err" >&2
    exit 1
fi
grep -E 'sync events retained' "$tmp/utd.err" || {
    echo "check-sync-retention: 'booplet utd-watch' printed no retention summary" >&2
    exit 1
}

if grep -E 'did not retain every synced room' "$tmp/report.err" "$tmp/utd.err"; then
    echo "check-sync-retention: a diagnostic sync advanced the token without retaining its events" >&2
    exit 1
fi
if grep -E 'missing=[1-9]' "$tmp/report.err" "$tmp/utd.err"; then
    echo "check-sync-retention: rooms were left unretained (the app would lose their newest messages)" >&2
    exit 1
fi

grep -E 'sync events retained' "$tmp/report.err" "$tmp/utd.err" | sed 's/^[^:]*://'
echo "check-sync-retention: OK (every diagnostic sync retained its events in the shared event cache)"
