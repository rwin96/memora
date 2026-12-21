#!/usr/bin/env bash
# Builds the Ubuntu/Debian package: target/release/deb/memora_<version>_<arch>.deb
#
# The package installs:
#   /usr/bin/memora                                        the app
#   /usr/share/applications/io.github.memora.Memora.desktop
#   /usr/share/icons/hicolor/{scalable,symbolic}/apps/     the app icon
#   /usr/share/gnome-shell/extensions/memora-bridge@memora.github.io/
#                                                          the GNOME Shell bridge
#   /usr/share/doc/memora/                                 README and licence
#
# Run on the oldest Ubuntu you want to support: the package depends on the
# library versions of the build machine (worked out by dpkg-shlibdeps).
set -euo pipefail
umask 022
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP_ID=io.github.memora.Memora
UUID=memora-bridge@memora.github.io
export PATH="$HOME/.cargo/bin:$PATH"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
ARCH=$(dpkg --print-architecture)
OUT="$ROOT/target/release/deb"
PKG="$OUT/memora_${VERSION}_${ARCH}"

cargo build --release --locked --manifest-path "$ROOT/Cargo.toml" -p memora-app

rm -rf "$PKG"
install -Dm0755 "$ROOT/target/release/memora" "$PKG/usr/bin/memora"
strip --strip-unneeded "$PKG/usr/bin/memora"
install -Dm0644 "$ROOT/data/$APP_ID.desktop" "$PKG/usr/share/applications/$APP_ID.desktop"
install -Dm0644 "$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg" \
  "$PKG/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
install -Dm0644 "$ROOT/data/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg" \
  "$PKG/usr/share/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg"

EXT="$PKG/usr/share/gnome-shell/extensions/$UUID"
mkdir -p "$EXT/schemas"
install -m0644 "$ROOT/extension/$UUID/extension.js" "$ROOT/extension/$UUID/metadata.json" \
  "$ROOT/extension/$UUID/core.js" "$ROOT/extension/$UUID/core.css" "$EXT/"
install -m0644 "$ROOT/extension/$UUID/schemas/"*.gschema.xml "$EXT/schemas/"
install -d "$EXT/icons"
install -m0644 "$ROOT/extension/$UUID/icons/"*.svg "$EXT/icons/"
glib-compile-schemas "$EXT/schemas"

DOC="$PKG/usr/share/doc/memora"
install -Dm0644 "$ROOT/README.md" "$DOC/README.md"
install -Dm0644 "$ROOT/LICENSE" "$DOC/copyright"

# Library dependencies from the binary, plus the desktop it needs.
mkdir -p "$PKG/DEBIAN" "$OUT/shlibs/debian"
printf 'Source: memora\n\nPackage: memora\nArchitecture: any\n' > "$OUT/shlibs/debian/control"
LIBS=$(cd "$OUT/shlibs" && dpkg-shlibdeps -O "$PKG/usr/bin/memora" 2>/dev/null \
  | sed -n 's/^shlibs:Depends=//p')
SIZE=$(du -sk --exclude=DEBIAN "$PKG" | cut -f1)

cat > "$PKG/DEBIAN/control" <<EOF
Package: memora
Version: $VERSION
Architecture: $ARCH
Maintainer: Memora developers <noreply@github.com>
Installed-Size: $SIZE
Depends: $LIBS
Recommends: gnome-shell (>= 46)
Section: utils
Priority: optional
Homepage: https://github.com/rwin96/memora
Description: Clipboard history, kept on your computer
 Memora remembers what you copy (text and images) so you can find it again:
 press Super+Shift+V, search in English or Persian, and press Enter to put
 an item back on the clipboard. Items can be edited, pinned and deleted.
 .
 Your clipboard history stays on this computer: no accounts, no sync, no
 telemetry. Works on GNOME Shell 46 to 51 with Wayland, through the bundled
 "Memora Bridge" GNOME Shell extension (log out and back in once after
 installing), and on X11 window managers such as i3.
EOF

# Owned by root, whoever builds it.
fakeroot dpkg-deb --build --root-owner-group "$PKG" "$PKG.deb" >/dev/null
rm -rf "$OUT/shlibs"
(cd "$OUT" && sha256sum "$(basename "$PKG.deb")" > "$(basename "$PKG.deb").sha256")
echo "Built $PKG.deb"
dpkg-deb --info "$PKG.deb" | sed -n '/Depends/p'
