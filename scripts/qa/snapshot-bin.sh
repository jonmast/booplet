#!/usr/bin/env bash
# Build beeper-lite-app and freeze the debug binary in /tmp/blqa/bin.
#
#   scripts/qa/snapshot-bin.sh
#
# Never runs `cargo clean` and never uses an ad-hoc nix-shell. The build always
# goes through the workspace flake devshell, which owns the GTK stack and the
# shared CARGO_TARGET_DIR. If target/debug/beeper-lite is already newer than
# every source input, the build is skipped and the existing binary is reused.
set -euo pipefail

. "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"

qa_root_init

TARGET="$REPO_ROOT/target/debug/beeper-lite"
SNAPSHOT_DIR="$BLQA_BIN"
LOCK="$BLQA_ROOT/.snapshot.lock"

SHORT_SHA=$(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo nogit)
DIRTY=""
if [ -n "$(git -C "$REPO_ROOT" status --porcelain --untracked-files=normal -- \
            crates Cargo.toml Cargo.lock flake.nix flake.lock 2>/dev/null)" ]; then
    DIRTY="-dirty"
fi
SNAP_NAME="beeper-lite-${SHORT_SHA}${DIRTY}"
SNAP="$SNAPSHOT_DIR/$SNAP_NAME"

newest_source() {
    local newest=0 t
    while IFS= read -r t; do
        [ -n "$t" ] || continue
        [ "$t" -gt "$newest" ] && newest=$t
    done < <(
        find "$REPO_ROOT/crates" -type f \
            \( -name '*.rs' -o -name 'Cargo.toml' -o -name '*.css' -o -name '*.ui' \) \
            -printf '%T@\n' 2>/dev/null | cut -d. -f1
        for f in Cargo.toml Cargo.lock flake.nix flake.lock; do
            [ -f "$REPO_ROOT/$f" ] && stat -c '%Y' "$REPO_ROOT/$f"
        done
    )
    printf '%s\n' "$newest"
}

build_if_needed() {
    local newest
    newest=$(newest_source)
    if [ -x "$TARGET" ] && [ "$(stat -c '%Y' "$TARGET")" -ge "$newest" ]; then
        msg "target binary is up to date; skipping cargo build"
        return 0
    fi
    msg "building beeper-lite-app via nix develop (never cargo clean)…"
    if ! ( cd "$REPO_ROOT" && nix develop -c cargo build -p beeper-lite-app ); then
        die "cargo build failed"
    fi
    [ -x "$TARGET" ] || die "build succeeded but $TARGET is missing"
}

publish_snapshot() {
    local tmp
    if [ -f "$SNAP" ] && cmp -s "$TARGET" "$SNAP"; then
        msg "snapshot already matches $SNAP_NAME"
    else
        tmp="$SNAPSHOT_DIR/.$SNAP_NAME.tmp.$$"
        cp -f "$TARGET" "$tmp"
        chmod 755 "$tmp"
        # Atomic replace: sessions running an older inode are unaffected.
        mv -f "$tmp" "$SNAP"
        msg "published $SNAP_NAME"
    fi
    ln -sfn "$SNAP_NAME" "$SNAPSHOT_DIR/.current.$$"
    mv -fT "$SNAPSHOT_DIR/.current.$$" "$SNAPSHOT_DIR/current"
}

(
    flock 9
    build_if_needed
    publish_snapshot
) 9>"$LOCK"

msg "current -> $(readlink "$SNAPSHOT_DIR/current")"
printf '%s\n' "$SNAP"
