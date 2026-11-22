# Port agent brief (historical: the Rune port work packages)

> **Historical.** The GTK app (`crates/app`) has been removed (booplet-e6y, 2026-11-21) and the
> port is complete; Rune is the only UI. The workflow below documents how the port was built.
> "GTK reference" paths are gone and are only meaningful in git history.

You are porting Booplet (a Rust Beeper/Matrix desktop client) from GTK to Rune. Coordinator
decided Rune (docs/decisions/ui-toolkit.md). Work happens on branch `ui/rune` in the worktree
`/home/jon/beeper-lite-wt/ui-rune`. Read first: `docs/port/rune-port.md` (architecture, conventions
§3, your work package in §4, cross-cutting gates), then the GTK reference files listed for your
package. Several package agents work **in this same worktree at the same time**.

## Shared-worktree rules (important)
- Edit only files your package owns, plus add-only hunks to the shared files listed in §4. Re-read a
  shared file right before editing it (another agent may have changed it); keep hunks small.
- Commit only your own paths: `git add <your paths> && git commit -m ...` (or `git commit <paths>`).
  Never `git add -A`/`.`, `stash`, `reset`, `checkout -- <file>`, `rebase`, `commit --amend`, or
  touch another package's files. Never rewrite `main` or `ui/rune` history.
- Shared files (`app.rs`, `keys.rs`, `lib.rs`, `main.rs`, `theme.rs`, `motion.rs`, `anim.rs`,
  `ui-model/src/model.rs`, `scripts/qa/rune-snap.sh`, `docs/qa/rune/.gitignore`) carry several
  packages' hunks. There is no separate integrator: whenever `cargo test -p booplet-rune` and
  `scripts/check-readonly.sh` are green, commit those shared files **in full** as
  `ui-rune: checkpoint shared files (<your package>)`. HEAD must never depend on uncommitted
  shared-file hunks for longer than your next green test run.
- If the tree doesn't compile because of another agent's in-progress edit, wait a minute and retry
  (don't "fix" their file), unless it's a one-line obvious break blocking you for >10 min; then fix
  minimally and mention it in your reply.
- Commit small and often (the provider has frequent outages); leave the tree compiling.

## Build / disk
- `nix develop -c cargo ...` with `CARGO_TARGET_DIR=/home/jon/beeper-lite/target` (shared; the cargo
  lock serialises builds between agents, so expect waits). Never `cargo clean`. Keep >= 6 GB free
  (`df -h /`); if below, stop building and report. No release builds unless your package needs a
  measurement; delete `target/release` artefacts you created afterwards.

## Safety
- The live Beeper account is READ-ONLY. Never run a `live-send` build. Agents do not run live at all
  in this phase unless your package says so; the coordinator does live smoke runs. Mock/fixtures only.
- No pointer/keyboard injection on this host: use Rune's in-process drivers and `--snap`/`--trace`.
- Never commit private names/bodies; live screenshots only under the gitignored `docs/qa/live/`.
- Don't spawn portal dialogs (file pickers) in QA.

## Quality bar
- "If it compiles, it works": no `unwrap`/`expect`/`panic!`/`RefCell` outside tests; typed keys.
- Every visible feature: an in-process test in `crates/ui-rune/tests/` and a snapshot scene in
  `docs/qa/rune/`; motion through `motion::*`, lint clean (`scripts/qa/rune-snap.sh`).
- Make it pop: Beeper-like polish, motion on every state change that a user would notice, but within
  the motion budget. Look at your own snapshots and frame strips critically before claiming done.
- Don't overclaim: the bake-off reviewers caught identical screenshots passed off as evidence. State
  what's unverified.

## Finish
Update your package's checklist status in `docs/port/rune-port.md` (only your section). Reply with:
commits, what tests prove, snapshot paths, known gaps.
