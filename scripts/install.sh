#!/usr/bin/env bash
# Memora installer and updater.
#
#   curl -fsSL https://github.com/rwin96/memora/releases/latest/download/install.sh | bash
#
# Installs the newest Memora release (or updates an older one) for Ubuntu and
# Fedora, then sets it up for your desktop: GNOME 46 to 51 on Wayland (turns on
# the Memora Bridge extension) or an X11 window manager such as i3 (binds
# Super+Shift+V). Asks for your password once, for the package manager.
#
# Options, after `bash -s --`:
#   --yes            don't ask questions (accept the defaults)
#   --no-autostart   don't start Memora at login
#   --uninstall      remove Memora (your clipboard history is kept)
set -euo pipefail
# The whole script sits in this block, so bash reads all of it before running
# any: a cut-off download can't run half a script, and nothing that reads
# standard input later (when piped from curl) can eat the rest of it.
{

REPO=rwin96/memora
API=${MEMORA_INSTALL_API:-https://api.github.com/repos/$REPO/releases/latest}
APP_ID=io.github.memora.Memora
UUID=memora-bridge@memora.github.io
BIN=/usr/bin/memora
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"

YES=0 AUTOSTART=1 UNINSTALL=0
for arg in "$@"; do
  case $arg in
    --yes|-y) YES=1 ;;
    --no-autostart) AUTOSTART=0 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) echo "Usage: install.sh [--yes] [--no-autostart] [--uninstall]"; exit 0 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

if [[ -t 1 ]]; then B=$'\e[1m' G=$'\e[32m' Y=$'\e[33m' R=$'\e[31m' N=$'\e[0m'; else B= G= Y= R= N=; fi
say()  { printf '%s==>%s %s\n' "$B$G" "$N" "$*"; }
note() { printf '    %s\n' "$*"; }
warn() { printf '%s!!%s  %s\n' "$B$Y" "$N" "$*" >&2; }
die()  { printf '%sxx%s  %s\n' "$B$R" "$N" "$*" >&2; exit 1; }

# Questions go to the terminal even when the script itself comes from a pipe.
ask() {  # ask "Question?" → 0 for yes (default yes)
  [[ $YES = 1 ]] && return 0
  local reply
  if [[ -r /dev/tty ]] && { true </dev/tty; } 2>/dev/null; then
    printf '%s?%s  %s [Y/n] ' "$B" "$N" "$1" >/dev/tty
    read -r reply </dev/tty || reply=
  else
    return 0
  fi
  [[ -z $reply || $reply =~ ^[Yy] ]]
}

[[ $EUID -ne 0 ]] || die "Run this as your normal user, not root: it asks for your password when it needs it."
command -v curl >/dev/null || die "curl is needed."

# ---- system -------------------------------------------------------------
[[ -r /etc/os-release ]] || die "Can't tell which Linux this is (no /etc/os-release)."
# shellcheck disable=SC1091
. /etc/os-release
case " ${ID:-} ${ID_LIKE:-} " in
  *" ubuntu "*|*" debian "*) KIND=deb ;;
  *" fedora "*) KIND=rpm ;;
  *) die "Memora has packages for Ubuntu and Fedora only (this is ${PRETTY_NAME:-unknown}). See the README to build it from source." ;;
esac
case $(uname -m) in
  x86_64) ARCH_DEB=amd64 ARCH_RPM=x86_64 ;;
  *) die "Memora packages are built for x86_64 only (this is $(uname -m))." ;;
esac

installed_version() {
  if [[ $KIND = deb ]]; then
    dpkg-query -W -f='${Status} ${Version}' memora 2>/dev/null | sed -n 's/^install ok installed //p'
  else
    rpm -q --qf '%{VERSION}' memora 2>/dev/null || true
  fi | grep -E '^[0-9]' || true
}

# ---- uninstall ----------------------------------------------------------
remove_i3_setup() {
  local cfg="$CONFIG/i3/config"
  rm -f "$CONFIG/i3/memora.conf"
  if [[ -f $cfg ]] && grep -q "memora.conf" "$cfg"; then
    sed -i "\|^include .*/i3/memora.conf\$|d; \|^# Memora clipboard history|d" "$cfg"
    command -v i3-msg >/dev/null && i3-msg -q reload 2>/dev/null || true
  fi
}

if [[ $UNINSTALL = 1 ]]; then
  pkill -u "$(id -u)" -x memora 2>/dev/null || true
  if [[ -n $(installed_version) ]]; then
    say "Removing the Memora package (your password may be needed)"
    if [[ $KIND = deb ]]; then sudo apt-get remove -y memora </dev/null; else sudo dnf remove -y memora </dev/null; fi
  fi
  rm -f "$CONFIG/autostart/$APP_ID.desktop"
  remove_i3_setup
  say "Memora is removed. Your clipboard history is still in $DATA/memora; delete that folder to erase it."
  exit 0
fi

# ---- desktop ------------------------------------------------------------
SESSION=${XDG_SESSION_TYPE:-} DESKTOP=${XDG_CURRENT_DESKTOP:-}
MODE=none
if [[ ":${DESKTOP,,}:" == *":gnome:"* ]]; then
  [[ $SESSION = wayland ]] || die "On GNOME, Memora needs a Wayland session (this one is ${SESSION:-unknown}). Choose \"GNOME\" (not \"on Xorg\") at the login screen."
  SHELL_MAJOR=$(gnome-shell --version 2>/dev/null | grep -oE '[0-9]+' | head -1 || true)
  case $SHELL_MAJOR in
    46|47|48|49|50|51) MODE=gnome ;;
    "") die "GNOME Shell was not found." ;;
    *) die "Memora supports GNOME Shell 46 to 51; this is GNOME Shell $SHELL_MAJOR." ;;
  esac
elif [[ $SESSION = x11 ]]; then
  MODE=x11
elif [[ $SESSION = wayland ]]; then
  die "Memora works on GNOME (Wayland) and on X11 window managers such as i3. ${DESKTOP:-This desktop} on Wayland isn't supported yet."
else
  warn "Can't tell your desktop (run this from a terminal inside your desktop session to set it up too)."
fi

# ---- latest release -----------------------------------------------------
say "Looking for the latest Memora release"
JSON=$(curl -fsSL -H "Accept: application/vnd.github+json" "$API") || die "Could not reach GitHub ($API)."
LATEST=$(grep -oE '"tag_name" *: *"[^"]+"' <<<"$JSON" | head -1 | sed -E 's/.*"v?([^"]+)"$/\1/')
[[ -n $LATEST ]] || die "GitHub sent an unexpected answer."
urls() { grep -oE '"browser_download_url" *: *"[^"]+"' <<<"$JSON" | sed -E 's/.*"([^"]+)"$/\1/'; }
if [[ $KIND = deb ]]; then
  PKG_URL=$(urls | grep -E "/memora_[^/]+_${ARCH_DEB}\.deb$" | head -1 || true)
else
  PKG_URL=$(urls | grep -E "/memora-[^/]+\.${ARCH_RPM}\.rpm$" | head -1 || true)
fi
[[ -n $PKG_URL ]] || die "Release $LATEST has no .$KIND package for this system."
SHA_URL=$(urls | grep -Fx "$PKG_URL.sha256" | head -1 || true)
[[ -n $SHA_URL ]] || die "Release $LATEST has no checksum for its package; not installing it."

CURRENT=$(installed_version)
newer() { [[ $1 != "$2" && $(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1) = "$1" ]]; }

# ---- install or update --------------------------------------------------
if [[ -n $CURRENT ]] && ! newer "$LATEST" "$CURRENT"; then
  say "Memora $CURRENT is installed and up to date"
  CHANGED=0
else
  if [[ -n $CURRENT ]]; then say "Updating Memora $CURRENT → $LATEST"; else say "Installing Memora $LATEST"; fi
  TMP=$(mktemp -d)
  trap 'rm -rf "$TMP"' EXIT
  # apt reads the package as its own unprivileged user (_apt): let it.
  chmod 755 "$TMP"
  FILE="$TMP/$(basename "$PKG_URL")"
  curl -fL --progress-bar -o "$FILE" "$PKG_URL" || die "Download failed."
  curl -fsSL -o "$FILE.sha256" "$SHA_URL" || die "Checksum download failed."
  EXPECTED=$(cut -d' ' -f1 <"$FILE.sha256")
  ACTUAL=$(sha256sum "$FILE" | cut -d' ' -f1)
  [[ -n $EXPECTED && $EXPECTED = "$ACTUAL" ]] || die "The download is damaged (checksum mismatch). Try again later."
  chmod 644 "$FILE"
  note "Checksum verified."
  say "Installing the package: enter your password if asked"
  if [[ $KIND = deb ]]; then
    # No "recommended" extras: GNOME Shell is recommended for GNOME users,
    # who have it, and must not be pulled onto i3 systems.
    sudo apt-get install -y --no-install-recommends "$FILE" </dev/null ||
      die "apt-get could not install Memora."
  else
    sudo dnf install -y "$FILE" </dev/null || die "dnf could not install Memora."
  fi
  CHANGED=1
fi

# ---- per-user setup -----------------------------------------------------
# A source checkout installed with scripts/install-dev-app.sh or
# install-dev-extension.sh would shadow the package: offer to retire it.
DEV_ENTRY="$DATA/applications/$APP_ID.desktop"
if [[ -f $DEV_ENTRY ]] && ! grep -qE "^Exec=($BIN|memora)( |$)" "$DEV_ENTRY"; then
  if ask "A Memora built from source is set up in your home folder and would hide the installed one. Switch to the installed Memora?"; then
    mv "$DEV_ENTRY" "$DEV_ENTRY.source-build.bak"
    rm -f "$DATA/icons/hicolor/scalable/apps/$APP_ID.svg" "$DATA/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg"
    note "Moved its menu entry to $DEV_ENTRY.source-build.bak"
  fi
fi
DEV_EXT="$DATA/gnome-shell/extensions/$UUID"
if [[ -d $DEV_EXT ]] && ask "A development copy of the Memora Bridge extension in your home folder would hide the installed one. Remove it?"; then
  rm -rf "$DEV_EXT"
  note "Removed $DEV_EXT"
fi

if [[ $AUTOSTART = 1 ]]; then
  mkdir -p "$CONFIG/autostart"
  cat >"$CONFIG/autostart/$APP_ID.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Memora
Comment=Your clipboard, remembered
Exec=$BIN --background
Icon=$APP_ID
Terminal=false
NoDisplay=true
X-GNOME-Autostart-enabled=true
EOF
  note "Memora starts at login (turn it off in Memora → Preferences)."
fi

RELOGIN=0
case $MODE in
  gnome)
    enabled=$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || echo "@as []")
    if [[ $enabled != *"'$UUID'"* ]]; then
      if [[ $enabled == "@as []" || $enabled == "[]" ]]; then new="['$UUID']"; else new="${enabled%]}, '$UUID']"; fi
      if gnome-extensions enable "$UUID" 2>/dev/null ||
         gsettings set org.gnome.shell enabled-extensions "$new" 2>/dev/null; then
        note "Turned on the Memora Bridge GNOME Shell extension."
      else
        warn "Turn on \"Memora Bridge\" in the Extensions app after logging back in."
      fi
    fi
    # GNOME loads new or updated extensions only at login.
    [[ $CHANGED = 1 ]] && RELOGIN=1
    ;;
  x11)
    cfg="$CONFIG/i3/config"; [[ -f $cfg ]] || cfg="$HOME/.i3/config"
    if [[ ${DESKTOP,,} == *i3* || -f $cfg ]] && [[ -f $cfg ]]; then
      snippet="$CONFIG/i3/memora.conf"
      mkdir -p "$CONFIG/i3"
      cat >"$snippet" <<EOF
# Memora clipboard history: written by the Memora installer, safe to edit.
# The shortcut opens and closes the popup of the running Memora.
bindsym Mod4+Shift+v exec --no-startup-id $BIN --toggle
# The popup floats, centred, without an i3 border (it draws its own).
for_window [class="(?i)memora" title="^Memora\$"] floating enable, border none, move position center
EOF
      if ! grep -qxF "include $snippet" "$cfg"; then
        printf '\n# Memora clipboard history (scripts/install-i3.sh)\ninclude %s\n' "$snippet" >>"$cfg"
      fi
      i3-msg -q reload 2>/dev/null || true
      note "i3: Super+Shift+V opens Memora (change it in $snippet)."
    else
      note "Bind a key in your window manager to: $BIN --toggle"
    fi
    ;;
esac

# (Re)start Memora in this session so it runs the new version now.
if [[ -n ${DISPLAY:-}${WAYLAND_DISPLAY:-} ]]; then
  if pkill -u "$(id -u)" -x memora 2>/dev/null; then
    for _ in $(seq 50); do pgrep -u "$(id -u)" -x memora >/dev/null || break; sleep 0.1; done
  fi
  setsid -f "$BIN" --background >/dev/null 2>&1 </dev/null || true
fi

echo
say "Memora $(installed_version) is ready."
if [[ $RELOGIN = 1 ]]; then
  note "Log out and back in once, so GNOME loads the Memora extension."
  note "Then press Super+Shift+V to open Memora."
else
  note "Press Super+Shift+V to open Memora, or start it from your app menu."
fi
note "Run this command again any time to update."
exit 0
}
