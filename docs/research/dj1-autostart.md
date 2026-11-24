# Start on login: the XDG autostart entry (booplet-dj1)

Question: how does Booplet offer "start on login", and how does a login start in
the tray without ever leaving the app invisible? Follow-up to booplet-e16 (close
to tray). Checked against the freedesktop **Desktop Application Autostart
Specification** (<https://specifications.freedesktop.org/autostart-spec/>, the
current published version) and the package's own launcher
(`nix/package.nix`), 2026-11-23.

## What the spec says, and what Booplet writes

An application autostarts by placing a `.desktop` file in the **autostart
directory**. The spec defines it as `$XDG_CONFIG_HOME/autostart`, and — because
it is an XDG base directory — when `$XDG_CONFIG_HOME` is unset or empty the
default is `$HOME/.config/autostart`. The spec also inherits the XDG rule that a
relative value is invalid and must be ignored. Booplet resolves the directory in
`crates/ui-rune/src/autostart.rs::dir_from` (pure, unit-tested for set/unset/
empty/relative) and only the real binary asks the environment
(`autostart_dir`); fixtures, tests and headless tooling keep `None`, so no test
can write into a developer's `~/.config`.

The file must contain a `[Desktop Entry]` group. The spec makes `Type` and
`Name` mandatory, and `Exec` the program to launch; `Version` is the
desktop-entry format version. Booplet writes exactly one file,
`booplet.desktop`:

```ini
[Desktop Entry]
Type=Application
Version=1.0
Name=Booplet
Comment=Beeper desktop client
Exec="booplet" --hidden
Terminal=false
Categories=Network;InstantMessaging;
X-GNOME-Autostart-enabled=true
X-Booplet-Managed=true
```

* `Exec` follows the spec's quoting rules: the program is always double-quoted,
  `"`, `` ` ``, `$` and `\` are escaped inside it, and a literal `%` is written
  `%%` (a single `%` starts a field code such as `%f`). `--hidden` is the launch
  flag; Rune ignores arguments it does not own, so no toolkit registration is
  needed.
* `X-GNOME-Autostart-enabled` is GNOME's opt-out switch; other implementations
  ignore it, and it keeps the entry on where GNOME reads it.
* `X-Booplet-Managed=true` is Booplet's ownership marker. The spec has no
  standard "written by the app" flag, so this is the contract: `install` refuses
  to overwrite a file without it, and `remove` refuses to delete one. A user's
  own entry (or a hand-edit that took the marker out) is never touched; the
  Settings switch says so instead of silently doing nothing.

**Which program.** The packaged app installs a `booplet` launcher beside
`booplet-rune` (`nix/package.nix`): the launcher takes the single-instance
`/tmp/blqa/live.lock`, hands a second launch to the running instance and runs
the wrapped binary with its library/font environment. The entry must therefore
name that launcher, not `current_exe()` (which is the wrapped store binary).
`autostart::exec_program` prefers a sibling `booplet` and writes it bare, like
the package's own desktop entry (`exec = "booplet"`, resolved through `$PATH`);
a development build with no sibling writes its absolute path. Either way the
entry is only ever one file in the user's own config tree.

## Starting hidden, without a trap door

`main` accepts `--hidden` (and `--start-minimized` as an alias) and hands it to
`mac::run`; `AppState::start_hidden` runs from `on_ready`, once the tray probe
has answered and the settings store is loaded. It hides the window **only** when
the close policy would also hide it on close: the "Close to tray" setting on, a
StatusNotifierItem icon registered, and a host answering yes
(`tray::start_hidden`, the same three conditions as `tray::close_action`).
Anything less — no tray, no host, probe unanswered, or the setting off — leaves
the window visible. An autostarted app is never invisible with no way back.

The window is created normally and hidden a frame later rather than with
`App::windowless()`: `windowless` defers creation until `AppHandle::open`, so
`on_ready` (and therefore the tray probe and the settings load) would not run
before the decision, and a build without a tray would have no window to fall
back to. The cost is a one-frame flash at login on a machine whose compositor
does not map the window before the first frame; a hidden window then renders no
frames and the GPU is released (the close-to-tray path booplet-e16 already
proves).

Turning the switch off removes the entry; resetting Settings to their defaults
removes it too, because the reset turns the preference off. If the entry cannot
be written (no config directory, an unreadable one), the preference still
round-trips and the surface says what happened.

## What the user verifies on Hyprland

1. Settings → Notifications → **Start on login** on, **Close to tray** on, with
   a tray host (waybar's tray module).
2. `~/.config/autostart/booplet.desktop` exists with `Exec=… --hidden` and the
   marker; log out and back in: Booplet appears only as a tray icon, sync and
   notifications work, and a click on the icon opens the window.
3. Turn the switch off: the file is gone, and the next login starts nothing.
4. With no tray host (stop waybar), the same login opens the window visibly.
