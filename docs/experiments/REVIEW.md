# Bake-off review brief (shared by reviewer agents)

You are an independent reviewer deciding which UI toolkit replaces GTK in beeper-lite. Don't trust
the bake-off agents' self-scores; verify claims against their code, screenshots and logs.

Inputs (read the reports, then inspect code/screens on each branch with `git show`/`git -C <wt>`):
- Rune: `exp/rune-bake` (worktree /home/jon/beeper-lite-wt/rune), docs/experiments/rune/REPORT.md
- Freya: `exp/freya-bake` (/home/jon/beeper-lite-wt/freya), docs/experiments/freya/REPORT.md
- Iced: `exp/iced-bake` (/home/jon/beeper-lite-wt/iced), docs/experiments/iced/REPORT.md
- Slint: `exp/slint-bake` (/home/jon/beeper-lite-wt/slint), docs/experiments/slint/REPORT.md (may be
  still in progress; score it if present)
- Earlier: GPUI `exp/gpui` docs/experiments/gpui/REPORT.md; survey docs/research/ui-toolkit-survey.md;
  brief docs/experiments/BAKEOFF.md; user priorities in PLAN.md and docs/OVERNIGHT.md.

User priorities, in order of weight:
1. "If it compiles, it works": structural crash-safety (state model, typed APIs, no re-entrancy).
2. Bling: good animations throughout, polished look ("make it pop").
3. Performance: low RSS, ~0 idle CPU, fast startup, smooth long lists.
4. Colour emoji (incl. VS16) + selectable message text; Latin only (IME/non-Latin NOT required).
5. macOS as a planned second platform.
6. Maturity/churn risk — the app is itself unreleased; pinning a git rev is acceptable.
CROSS-CUTTING (user, added): **agent feedback loop**. Agents build and maintain this app, so favour
whatever lets an agent find mistakes without a human: compile-time errors > deterministic headless
tests > screenshots > a human looking at it. The user will accept hand-written animations in exchange
for crash-safety, IF the animations are agent-verifiable. For each toolkit assess: can the UI run
headless/in-process with a test driver (e.g. iced_test, Slint's testing backend/MCP, Rune's in-process
test API)? Can animation be driven by an injected clock, so an agent can render frame N at time t to
PNG (frame sheets) and assert interpolated values in unit tests? Can a small set of reusable,
tested animation primitives (fade/slide/spring/presence) keep per-site animation code trivial?
Score "agent verifiability" as its own column, weighted just below crash-safety.
NOT a factor: port effort (agents built the 24k-line GTK UI in about a day; ignore human-week
estimates). Only count *capability risk* (things the toolkit can't do or needs a vendored patch for).

Method: build nothing large (disk is tight; read code and existing artifacts; small `cargo check`
only if essential, shared CARGO_TARGET_DIR=/home/jon/beeper-lite/target, never cargo clean). For
each toolkit list: verified strengths, verified weaknesses, unverified claims, capability risks,
and the workaround each needs (e.g. vendored cosmic-text patch, emoji span splitting). Look at the
actual animation code: how much code per animation, and does it look good in the screenshots/videos?

Output: docs/experiments/review-<your-letter>.md with a weighted scoring table (weights above,
justify each score in one line), a ranked list, the winner, and the top 3 risks of the winner with
mitigations. Commit only that file. Reply with a ~12-line summary.
