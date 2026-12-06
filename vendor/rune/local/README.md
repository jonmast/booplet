# Local patches to the vendored Rune tree

`vendor/rune` is upstream Rune at the rev in `vendor/rune/REV`, with the patches in this
directory applied on top. Everything else is byte-for-byte upstream. `SHA256SUMS` covers the
tree **as it is here**, so `scripts/qa/check-rune-pin.sh` still fails on any edit that is not
recorded as a patch in this directory.

| Patch | What it changes | Why |
|---|---|---|
| `0001-hover-group-hidden-action-takes-no-press.patch` | `runtime/paint/build.rs` (and a comment in `runtime/paint/build/finish.rs`): a node revealed by a hover group (`El::group_opacity(0.0, 1.0)`) takes presses at its hovered level only while its group is hovered, and at its rest level otherwise | Booplet's message action bar and inbox row actions rest at zero opacity and are revealed by the row's `hover_group`, with no `on_hover_change` and so no view commit. Upstream computed the *hit* opacity with the group assumed hovered, so a press whose point never arrived as a hover (a touch tap, a press after a scroll carried content under a still pointer) could land on an invisible action. Filed upstream as "a hover group's hidden control must not take a press nobody can see" |

## Applying them after a bump

The "Bumping Rune" runbook in [`docs/decisions/ui-toolkit.md`](../../../docs/decisions/ui-toolkit.md)
copies the new upstream tree over `vendor/`, which **deletes this directory's patches with the
rest of the old tree**. After copying:

```sh
for p in vendor/rune/local/*.patch; do patch -p1 -d vendor/rune <"$p"; done
cd vendor/rune && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
```

Then re-read each patch: if upstream fixed it (check `git log <old>..<new>` for
`group_factor`/`hit_opacity`), drop the patch and say so in the bump commit instead of carrying
it. Then run the gates as usual (`scripts/qa/check-rune-pin.sh`, the app's tests, the snapshot
matrix).
