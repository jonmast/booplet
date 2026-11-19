# booplet-rune

The Rune port of Booplet: inbox, virtualised timeline, multi-line composer,
Ctrl+K switcher and the responsive shell.

- Architecture, conventions, verification and the parallel work packages:
  [`docs/port/rune-port.md`](../../docs/port/rune-port.md)
- Why Rune: [`docs/decisions/ui-toolkit.md`](../../docs/decisions/ui-toolkit.md)
- Bake-off numbers and screenshots: [`docs/experiments/rune/REPORT.md`](../../docs/experiments/rune/REPORT.md)

```sh
# tests (mock; no display, session or network)
nix develop -c cargo test -p booplet-rune -p booplet-ui-model

# golden snapshots + motion sheet + trace lint
scripts/qa/rune-snap.sh

# one frame at a virtual time
target/debug/booplet-rune --snap out.png --size 400x900 --scale 2 --at 0.4
```

Mock by default. `--features live` + `BEEPER_LIVE=1` opens the stored session
read-only. `live-send` is off by default and must never be run by an agent
(`scripts/check-readonly.sh`).
