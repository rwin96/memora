#!/usr/bin/env bash
# Installs the Memora Bridge extension for the current user (development).
# On Wayland, GNOME Shell only discovers new extensions after logging out and
# back in; the script enables it so it is active after the next login.
# Remove with: gnome-extensions uninstall memora-bridge@memora.github.io
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
UUID=memora-bridge@memora.github.io
DEST="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$UUID"
mkdir -p "$DEST"
cp -r "$ROOT/extension/$UUID/." "$DEST/"
glib-compile-schemas "$DEST/schemas"
gsettings set org.gnome.shell enabled-extensions \
  "$(python3 -c "import ast,sys; l=ast.literal_eval(sys.argv[1].replace('@as ','')); l.append('$UUID') if '$UUID' not in l else None; print(l)" "$(gsettings get org.gnome.shell enabled-extensions)")"
echo "Installed to $DEST."
if gnome-extensions info "$UUID" >/dev/null 2>&1; then
  echo "GNOME Shell already knows the extension; reloading it."
  gnome-extensions disable "$UUID" || true
  gnome-extensions enable "$UUID"
else
  echo "Log out and back in to activate it (Wayland requirement)."
fi
