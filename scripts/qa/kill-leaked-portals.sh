#!/usr/bin/env bash
# Kill xdg-desktop-portal processes that QA sessions' private D-Bus daemons
# activated. They can inherit a real-session XDG_RUNTIME_DIR/WAYLAND_DISPLAY,
# so their dialogs (e.g. the file chooser) would appear on the real desktop.
# The user's own portals (on /run/user/$UID/bus) are left alone.
#
#   kill-leaked-portals.sh [BUS_ADDRESS]
#
# With BUS_ADDRESS (the session's dbus.addr), only processes whose
# DBUS_SESSION_BUS_ADDRESS matches that bus are killed. Without it, every
# non-user-session bus is swept (manual cleanup).
set -u
user_bus="/run/user/$(id -u)/bus"
filter=${1:-}
# Compare only the transport part, not the guid.
filter=${filter%%,*}
killed=0
for pid in $(pgrep -f 'xdg-desktop-portal|xdg-document-portal|xdg-permission-store'); do
  bus=$(tr '\0' '\n' <"/proc/$pid/environ" 2>/dev/null | grep '^DBUS_SESSION_BUS_ADDRESS=' || true)
  bus=${bus#DBUS_SESSION_BUS_ADDRESS=}
  bus=${bus%%,*}
  case "$bus" in
    "" | "$user_bus") continue ;;
  esac
  if [ -n "$filter" ] && [ "$bus" != "$filter" ]; then
    continue
  fi
  kill "$pid" 2>/dev/null && killed=$((killed + 1))
done
echo "killed $killed leaked portal process(es)"
