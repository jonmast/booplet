# QA harness (Booplet / Rune)

Rune is verified offscreen: `--snap`/`--strip`/`--trace` render frames without a
compositor, display or account, and the in-process tests drive the same state
machine. The GTK app and its headless-Wayland session harness were removed
(booplet-e6y); the scripts here are the Rune ones.

```console
scripts/qa/rune-snap.sh        # build + golden matrix, motion strips, trace lint
scripts/qa/rune-snap-strict.sh # fail when docs/qa/rune differs from the goldens
scripts/qa/rune-idle.sh 60     # idle CPU of a real window in a private headless sway
```

- **Goldens:** outputs go to `docs/qa/rune/` and are committed; a layout or
  motion change appears as an image diff. `RUNE_SNAP_STRICT=1` fails on any
  change. The offscreen binary runs with a throwaway HOME/XDG tree
  (`lib.sh` `qa_sandbox_home`), so it never reads or writes the developer's real
  dotfiles or stores.
- **Text/layout gates:** `check-element-keys.sh` and `check-text-input.sh` are
  run by `rune-snap.sh` and CI. `check-orphan-modules.sh` is the split guard: a
  source file no `mod` declares is never compiled, so moved tests silently leave
  the run (booplet-8zm); it is text-only, so CI's gates job runs it too.
- **Read-only gates:** `scripts/check-readonly.sh` and
  `scripts/qa/check-rune-pin.sh`; `check-sync-retention.sh` is the live CLI
  retention check and needs a logged-in session.
- **Idle CPU:** `rune-idle.sh` starts a private headless sway
  (`WLR_BACKENDS=headless`), opens `target/debug/booplet-rune`, and samples its
  CPU time over N seconds of no input. Mock data only.
