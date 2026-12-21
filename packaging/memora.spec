# Fedora package for Memora. Built by scripts/build-rpm.sh, which compiles
# the app first and passes the source tree as %{memora_root}.
Name:           memora
Version:        %{memora_version}
Release:        1%{?dist}
Summary:        Clipboard history, kept on your computer
License:        GPL-3.0-or-later
URL:            https://github.com/rwin96/memora
ExclusiveArch:  x86_64 aarch64
# Library dependencies are found automatically from the binary. GNOME Shell
# is only needed on GNOME (the bundled bridge extension); on X11 window
# managers such as i3 Memora reads the clipboard itself.
Recommends:     (gnome-shell >= 46 if gnome-shell)

%description
Memora remembers what you copy (text and images) so you can find it again:
press Super+Shift+V, search in English or Persian, and press Enter to put an
item back on the clipboard. Items can be edited, pinned and deleted.

Your clipboard history stays on this computer: no accounts, no sync, no
telemetry. Works on GNOME Shell 46 to 51 with Wayland (through the bundled
"Memora Bridge" extension) and on X11 window managers such as i3.

%global debug_package %{nil}
%global __brp_strip_static_archive %{nil}

%install
R=%{memora_root}
install -Dm0755 "$R/target/release/memora" %{buildroot}%{_bindir}/memora
install -Dm0644 "$R/data/io.github.memora.Memora.desktop" \
  %{buildroot}%{_datadir}/applications/io.github.memora.Memora.desktop
install -Dm0644 "$R/data/icons/hicolor/scalable/apps/io.github.memora.Memora.svg" \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.memora.Memora.svg
install -Dm0644 "$R/data/icons/hicolor/symbolic/apps/io.github.memora.Memora-symbolic.svg" \
  %{buildroot}%{_datadir}/icons/hicolor/symbolic/apps/io.github.memora.Memora-symbolic.svg
EXT=%{buildroot}%{_datadir}/gnome-shell/extensions/memora-bridge@memora.github.io
install -Dm0644 -t "$EXT" "$R/extension/memora-bridge@memora.github.io/extension.js" \
  "$R/extension/memora-bridge@memora.github.io/metadata.json" \
  "$R/extension/memora-bridge@memora.github.io/core.js" \
  "$R/extension/memora-bridge@memora.github.io/core.css"
install -Dm0644 -t "$EXT/schemas" "$R/extension/memora-bridge@memora.github.io/schemas/"*.gschema.xml
install -Dm0644 -t "$EXT/icons" "$R/extension/memora-bridge@memora.github.io/icons/"*.svg
glib-compile-schemas "$EXT/schemas"
install -Dm0644 "$R/README.md" %{buildroot}%{_docdir}/memora/README.md
install -Dm0644 "$R/LICENSE" %{buildroot}%{_licensedir}/memora/LICENSE

%files
%{_bindir}/memora
%{_datadir}/applications/io.github.memora.Memora.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.memora.Memora.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.memora.Memora-symbolic.svg
%{_datadir}/gnome-shell/extensions/memora-bridge@memora.github.io/
%doc %{_docdir}/memora/README.md
%license %{_licensedir}/memora/LICENSE
