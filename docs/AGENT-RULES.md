# Standing rules for agents

Durable rules carried over from the 2026-11-15 overnight run (history:
[archive/2026-11-15-overnight-log.md](archive/2026-11-15-overnight-log.md)). Product
constraints live in [PLAN.md](../PLAN.md); build/check commands in [AGENTS.md](../AGENTS.md).

## Live account

- Read-only by default: the default build uses mock data, `live` reads the real account, and
  `live-write` is the full client (messages, attachments, reactions, edits/redactions, receipts,
  typing, inbox writes, leave). The write build is the user's; no agent runs it against the real
  account.
- Agents never write to the live account: no sends, reactions, receipts, typing, inbox or
  account-data writes, and never a `live-write` (read-write) build against it. Write paths are
  tested against mocks; the user verifies them live. Read-only `live` runs are fine.
- Single-writer store: one live process at a time, ever. Hold `/tmp/blqa/live.lock` via
  `flock -n` for the whole run (`mkdir -p /tmp/blqa && flock -n /tmp/blqa/live.lock <cmd>`).
  The installed app's `booplet` launcher (nix/package.nix) takes the same lock, so a run fails
  fast while the user has the app open.

## Disk

- One shared `CARGO_TARGET_DIR` (`./target` of the main checkout); no per-worktree target
  dirs. The devshells derive it from `git rev-parse --git-common-dir`, so a worktree under
  `/home/jon/beeper-lite-wt/*` shares `/home/jon/beeper-lite/target` automatically (an explicit
  `CARGO_TARGET_DIR` still wins, and a non-git tree falls back to `$PWD/target`).
- Never `cargo clean` unless the user asks. Delete release artifacts after measuring.
  Standing approval (Jon, 2026-11-22): the coordinator may `cargo clean` the shared target and
  run `kache gc` between tasks, when no build is running and free disk is under 8 GB.
- At most two building agents, each reusing a fixed worktree path (`/home/jon/beeper-lite-wt/work`,
  `/home/jon/beeper-lite-wt/work2`) so artifacts carry over between tasks.
- Two worktrees must NOT share a target dir while both are active: cargo hashes workspace
  crates identically regardless of checkout path, so one worktree's build overwrites the
  other's artifacts (stale links, unexecutable test binaries; seen 2026-11-23). When two
  builders run, the second sets an explicit `CARGO_TARGET_DIR=/home/jon/beeper-lite-wt/target-<name>`
  (~6-8 GB each), and each uses `CARGO_BUILD_JOBS=4` (14 GB RAM). A lone builder may use the
  shared target with `CARGO_BUILD_JOBS=6`. Drop to one builder when free disk is under ~20 GB.
- Check `df` before big builds and keep at least 6 GB free.

## Branches and commits

- Larger work goes on a branch in a worktree under `/home/jon/beeper-lite-wt/` and merges to
  `main` only when it builds and passes QA.
- Commit small and often (provider outages lose uncommitted work).

## Gates

- `scripts/qa/check-live-write-tests.sh` (inside `nix develop`) runs the ui-rune unit tests with
  `live-write` on. `cargo test --workspace` compiles the composer's live hand-offs out, so a
  change to the send path can break them while every default-build gate stays green
  (booplet-3fl). CI's tests job runs the same script.
- `scripts/qa/check-orphan-modules.sh` walks the module tree from `src/lib.rs`,
  `src/main.rs` and `src/bin/**` and fails if any `.rs` under `crates/*/src` has no `mod`
  declaration. A mechanical split that forgets one leaves that file uncompiled, and the tests
  it holds disappear from the run without a red build (booplet-8zm). Text-only; CI's gates job
  runs it.

## "If it compiles, it works"

The user's heaviest-weighted criterion, from the runtime-only GTK crashes that drove the Rune
port (d55cf10 RefCell re-entrancy, 1cbf00a string-named property lookup). In UI code: no
`RefCell` borrows held across callbacks, no `unwrap()` on UI paths, no stringly-typed lookups.
Enforce with clippy lints where possible.

## Coordinating subagents

- At most 5 subagents at once. A coordinator plans, reviews and decides; subagents do the work.
- Don't resume a subagent that has already done a lot of work (full context) or has been idle a
  while (cold cache). Start a fresh agent with a self-contained brief and point it at commits and
  docs for history. Resume only short-lived agents interrupted mid-task (e.g. a 503), or for a
  one-line instruction while still running.
- Ask finishing agents to leave state in the repo (report/doc + commits) so a fresh agent can
  pick up.
