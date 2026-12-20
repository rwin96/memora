#!/usr/bin/env bash
# Development install: builds the release binary and registers it for the
# current user (desktop entry + start at login), pointing at this checkout.
# Remove with: scripts/install-dev-app.sh --uninstall
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP_ID=io.github.memora.Memora
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
AUTOSTART="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
ICONS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
if [[ "${1:-}" == "--uninstall" ]]; then
  rm -f "$APPS/$APP_ID.desktop" "$AUTOSTART/$APP_ID.desktop" \
    "$ICONS/scalable/apps/$APP_ID.svg" "$ICONS/symbolic/apps/$APP_ID-symbolic.svg"
  echo "Removed desktop entry, autostart and icons."
  exit 0
fi
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --manifest-path "$ROOT/Cargo.toml" -p memora-app
BIN="$ROOT/target/release/memora"
mkdir -p "$APPS" "$AUTOSTART" "$ICONS/scalable/apps" "$ICONS/symbolic/apps"
install -m 0644 "$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg" "$ICONS/scalable/apps/"
install -m 0644 "$ROOT/data/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg" "$ICONS/symbolic/apps/"
touch "$ICONS"  # lets the icon theme notice the new files
sed "s|^Exec=memora$|Exec=$BIN|" "$ROOT/data/$APP_ID.desktop" > "$APPS/$APP_ID.desktop"
# Login start is silent (--background): no window, just the clipboard service.
{ sed "s|^Exec=$BIN$|Exec=$BIN --background|" "$APPS/$APP_ID.desktop"; echo "X-GNOME-Autostart-enabled=true"; } > "$AUTOSTART/$APP_ID.desktop"
echo "Installed: $APPS/$APP_ID.desktop (starts at login, runs $BIN)"
