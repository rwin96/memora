#!/usr/bin/env bash
# Runs inside a clean container (as root) for tests/install/run.sh.
#   in-container.sh deb|rpm BASE_URL VERSION [OLD_VERSION]
# With OLD_VERSION, that published release is installed first and updated.
set -uo pipefail
KIND=$1 U=$2 VERSION=$3 OLD=${4:-}
PASS=0 FAIL=0
ok()  { PASS=$((PASS+1)); echo "  ok   $*"; }
bad() { FAIL=$((FAIL+1)); echo "  FAIL $*"; }
check() { local name=$1; shift; if "$@"; then ok "$name"; else bad "$name"; fi; }

# A normal user with sudo, like a desktop user, and an i3 config.
if [[ $KIND = deb ]]; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq && apt-get install -y -qq sudo curl ca-certificates >/dev/null
else
  dnf install -y -q sudo curl util-linux shadow-utils >/dev/null
fi
useradd -m tester
echo 'tester ALL=(ALL) NOPASSWD: ALL' >/etc/sudoers.d/tester
su - tester -c 'mkdir -p ~/.config/i3 && printf "set \$mod Mod4\nbindsym \$mod+v split v\n" > ~/.config/i3/config'

version() {
  if [[ $KIND = deb ]]; then dpkg-query -W -f='${Version}' memora 2>/dev/null
  else rpm -q --qf '%{VERSION}' memora 2>/dev/null | grep -E '^[0-9]'; fi
}
# Runs the installer exactly as the README says, as the user, in an i3 session.
install_sh() {  # $1 = API file, $2… = extra env/args
  local api=$1; shift
  su - tester -c "curl -fsSL $U/install.sh | env MEMORA_INSTALL_API=$U/$api XDG_SESSION_TYPE=${S:-x11} XDG_CURRENT_DESKTOP=${D:-i3} $* bash -s -- --yes" 2>&1
}

if [[ -n $OLD && $KIND = deb ]]; then
  # Start from a real published release, to test updating it.
  curl -fsSL -o /tmp/old.deb "https://github.com/rwin96/memora/releases/download/v$OLD/memora_${OLD}_amd64.deb"
  apt-get install -y -qq /tmp/old.deb >/dev/null 2>&1
  check "starts with the published $OLD installed" [ "$(version)" = "$OLD" ]
fi

OUT=$(install_sh latest.json); RC=$?
echo "$OUT" | sed 's/^/    | /' | tail -12
check "installer succeeds" [ $RC = 0 ]
check "Memora $VERSION is installed" [ "$(version)" = "$VERSION" ]
[[ -n $OLD ]] && check "…as an update from $OLD" grep -q "Updating Memora $OLD → $VERSION" <<<"$OUT"
check "checksum verified" grep -q "Checksum verified" <<<"$OUT"
[[ $KIND = deb ]] && check "apt can read the package (no 'unsandboxed as root' note)" bash -c "! grep -q unsandboxed <<<\"\$0\"" "$OUT"
check "binary in /usr/bin" [ -x /usr/bin/memora ]
check "bridge extension with its top-bar icon" [ -f /usr/share/gnome-shell/extensions/memora-bridge@memora.github.io/icons/memora-symbolic.svg ]
check "…its code and style, loadable without logging out" bash -c "cd /usr/share/gnome-shell/extensions/memora-bridge@memora.github.io && [ -f extension.js ] && [ -f core.js ] && [ -f core.css ] && grep -q 'export class Bridge' core.js"
check "extension supports GNOME 46 to 51" grep -q '"46", "47", "48", "49", "50", "51"' /usr/share/gnome-shell/extensions/memora-bridge@memora.github.io/metadata.json
H=/home/tester
check "starts at login (silently)" grep -qx "Exec=/usr/bin/memora --background" "$H/.config/autostart/io.github.memora.Memora.desktop"
check "i3: Super+Shift+V bound to the installed binary" grep -q "bindsym Mod4+Shift+v exec --no-startup-id /usr/bin/memora --toggle" "$H/.config/i3/memora.conf"
check "i3: config includes it once" [ "$(grep -c '^include .*/i3/memora.conf$' "$H/.config/i3/config")" = 1 ]
check "i3: the user's own bindings are kept" grep -q 'bindsym $mod+v split v' "$H/.config/i3/config"
[[ $KIND = deb && -z $OLD ]] && check "GNOME Shell is not pulled onto a system without it (i3)" bash -c "! dpkg -s gnome-shell >/dev/null 2>&1"
[[ $KIND = rpm ]] && check "rpm does not require GNOME Shell (works on i3)" bash -c "! rpm -q --requires memora | grep -q '^gnome-shell'"

OUT=$(install_sh latest.json); RC=$?
check "running it again: already up to date" grep -q "is installed and up to date" <<<"$OUT"
check "…and the i3 include is still there once" [ "$(grep -c '^include .*/i3/memora.conf$' "$H/.config/i3/config")" = 1 ]

OUT=$(install_sh tampered.json); RC=$?
check "a damaged download is refused" [ $RC != 0 ]
check "…saying why" grep -q "checksum mismatch" <<<"$OUT"
check "…and the installed version is untouched" [ "$(version)" = "$VERSION" ]

# A stand-in `gnome-shell --version`, to test the GNOME version check.
mkdir -p /opt/fake && printf '#!/bin/sh\necho "GNOME Shell $FAKE_SHELL"\n' >/opt/fake/gnome-shell
chmod +x /opt/fake/gnome-shell
OUT=$(S=wayland D=GNOME install_sh latest.json PATH=/opt/fake:/usr/bin:/bin FAKE_SHELL=46.0); RC=$?
check "GNOME Shell 46 (Ubuntu 24.04) is accepted" bash -c "[ $RC = 0 ] && grep -q 'is ready' <<<\"\$0\"" "$OUT"
OUT=$(S=wayland D=GNOME install_sh latest.json PATH=/opt/fake:/usr/bin:/bin FAKE_SHELL=45.3); RC=$?
check "GNOME Shell 45 is refused clearly" bash -c "[ $RC != 0 ] && grep -q 'supports GNOME Shell 46 to 51' <<<\"\$0\"" "$OUT"
OUT=$(S=x11 D=GNOME install_sh latest.json); RC=$?
check "GNOME on Xorg is refused with advice" bash -c "[ $RC != 0 ] && grep -q 'needs a Wayland session' <<<\"\$0\"" "$OUT"
OUT=$(S=wayland D=sway install_sh latest.json); RC=$?
check "other Wayland desktops are refused clearly" bash -c "[ $RC != 0 ] && grep -q \"isn't supported yet\" <<<\"\$0\"" "$OUT"
OUT=$(su - tester -c "sudo bash -c 'curl -fsSL $U/install.sh | bash'" 2>&1); RC=$?
check "running as root is refused" bash -c "[ $RC != 0 ] && grep -q 'not root' <<<\"\$0\"" "$OUT"

su - tester -c "mkdir -p ~/.local/share/memora && echo keep > ~/.local/share/memora/memora.db"
OUT=$(su - tester -c "curl -fsSL $U/install.sh | bash -s -- --uninstall" 2>&1); RC=$?
check "uninstall succeeds" [ $RC = 0 ]
check "…removes the package" [ -z "$(version)" ]
check "…removes the login entry" [ ! -e "$H/.config/autostart/io.github.memora.Memora.desktop" ]
check "…removes the i3 setup" bash -c "[ ! -e $H/.config/i3/memora.conf ] && ! grep -q memora $H/.config/i3/config"
check "…keeps the clipboard history" [ -f "$H/.local/share/memora/memora.db" ]

echo "  $KIND: $PASS passed, $FAIL failed"
[[ $FAIL = 0 ]]
