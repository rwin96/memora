#!/usr/bin/env bash
# Reports whether the Memora bridge and app are active in this session.
set -uo pipefail
echo "Session: ${XDG_SESSION_TYPE:-?} / ${XDG_CURRENT_DESKTOP:-?}"
state=$(gnome-extensions info memora-bridge@memora.github.io 2>/dev/null | sed -n 's/^ *State: //p')
echo "Bridge extension: ${state:-not loaded (log out and back in after installing)}"
if caps=$(gdbus call --session -d org.gnome.Shell -o /io/github/memora/Bridge \
    -m io.github.memora.Bridge1.GetCapabilities 2>&1); then
  echo "Bridge D-Bus: OK $caps"
else
  echo "Bridge D-Bus: unavailable"
fi
if gdbus introspect --session -d io.github.memora.Memora -o /io/github/memora/Memora >/dev/null 2>&1; then
  echo "Memora app: running"
else
  echo "Memora app: not running (start it from the app grid or run target/release/memora)"
fi
