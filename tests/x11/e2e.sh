#!/usr/bin/env bash
# End-to-end test of the X11 backend in a headless X server running i3.
# Isolated: its own X display, D-Bus session and data/config folders, so it
# never touches the real session or history.
# Needs: Xvfb, i3, xclip, xdotool, xprop, mousepad, ImageMagick (import).
#   tests/x11/e2e.sh [build-dir]     (default: target/release/memora)
# Screenshots go to $MEMORA_SHOTS (default: the temp folder).
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${1:-$ROOT/target/release/memora}
W=$(mktemp -d "${TMPDIR:-/tmp}/memora-x11.XXXXXX")
SHOTS=${MEMORA_SHOTS:-$W}
mkdir -p "$SHOTS"
DISP=:${MEMORA_X11_DISPLAY:-77}

if [[ -z "${MEMORA_X11_INNER:-}" ]]; then
  Xvfb "$DISP" -screen 0 1920x1080x24 -nolisten tcp >"$W/xvfb.log" 2>&1 &
  XVFB=$!
  trap 'kill $XVFB 2>/dev/null' EXIT
  for _ in $(seq 50); do [[ -e /tmp/.X11-unix/X${DISP#:} ]] && break; sleep 0.1; done
  env -i HOME="$HOME" PATH="$PATH" USER="$USER" LANG=en_US.UTF-8 \
    DISPLAY="$DISP" XDG_SESSION_TYPE=x11 XDG_CURRENT_DESKTOP=i3 \
    XDG_DATA_HOME="$W/data" XDG_CONFIG_HOME="$W/config" XDG_CACHE_HOME="$W/cache" \
    XDG_RUNTIME_DIR="$W/run" MEMORA_X11_INNER=1 MEMORA_WORK="$W" MEMORA_SHOTS="$SHOTS" \
    GSETTINGS_BACKEND=memory GDK_BACKEND=x11 NO_AT_BRIDGE=1 ${GSK_RENDERER:+GSK_RENDERER=$GSK_RENDERER} \
    dbus-run-session -- "$0" "$BIN"
  exit $?
fi

# ---- inside the isolated session ----------------------------------------
mkdir -p "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/i3" && chmod 700 "$XDG_RUNTIME_DIR"
STATE="$MEMORA_WORK/state.json"
PASS=0 FAIL=0
ok()   { PASS=$((PASS+1)); echo "  ok   $*"; }
bad()  { FAIL=$((FAIL+1)); echo "  FAIL $*"; }
check() { local name=$1; shift; if "$@"; then ok "$name"; else bad "$name"; fi; }
jq_()  { python3 -c "import json,sys; s=json.load(open('$STATE')); print($1)"; }
wait_for() { for _ in $(seq 40); do eval "$1" && return 0; sleep 0.15; done; return 1; }
popup() { xdotool search --onlyvisible --name '^Memora$' 2>/dev/null | head -1; }
clip()  { xclip -selection clipboard -o 2>/dev/null; }
entries() { jq_ "len(s['entries'])" 2>/dev/null || echo 0; }

# i3 with the same rule scripts/install-i3.sh writes.
cat >"$XDG_CONFIG_HOME/i3/config" <<'EOF'
font pango:monospace 9
for_window [class="(?i)memora" title="^Memora$"] floating enable, border none, move position center
EOF
i3 -c "$XDG_CONFIG_HOME/i3/config" >"$MEMORA_WORK/i3.log" 2>&1 &
sleep 1

# A fake GitHub "latest release" (9.9.9) on a local web server, and a fake
# sudo, so the update test never touches the network or real root access.
REL="$MEMORA_WORK/release"; mkdir -p "$REL"
PKG=memora-9.9.9-1.fc45.x86_64.rpm
PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
head -c 300000 /dev/urandom >"$REL/$PKG"
(cd "$REL" && sha256sum "$PKG" >"$PKG.sha256")
U="http://127.0.0.1:$PORT"
printf '{"tag_name":"v9.9.9","html_url":"%s/","assets":[{"name":"%s","browser_download_url":"%s/%s"},{"name":"%s.sha256","browser_download_url":"%s/%s.sha256"}]}' \
  "$U" "$PKG" "$U" "$PKG" "$PKG" "$U" "$PKG" >"$REL/latest.json"
python3 -m http.server --bind 127.0.0.1 "$PORT" --directory "$REL" >"$MEMORA_WORK/http.log" 2>&1 &
export MEMORA_TEST_UPDATE_URL="$U/latest.json" MEMORA_TEST_UPDATE_KIND=rpm \
  MEMORA_TEST_SUDO="$ROOT/tests/x11/fake-sudo.sh" MEMORA_WORK \
  MEMORA_TEST_RELAUNCH="$MEMORA_WORK/relaunched.sh"
printf '#!/bin/sh\ntouch "%s/relaunched"\n' "$MEMORA_WORK" >"$MEMORA_WORK/relaunched.sh"
chmod +x "$MEMORA_WORK/relaunched.sh"

MEMORA_TEST_STATE="$STATE" "$BIN" --background >"$MEMORA_WORK/memora.log" 2>&1 &
MEMORA_PID=$!
wait_for '[[ -f $STATE ]]' || { echo "Memora did not start"; cat "$MEMORA_WORK/memora.log"; exit 1; }
check "backend available" [ "$(jq_ "s['bridge_available']")" = True ]
check "no warning banner" [ "$(jq_ "s['notice']")" = None ]

echo "-- capture"
mousepad >/dev/null 2>&1 &
wait_for 'xdotool search --onlyvisible --class mousepad >/dev/null'
sleep 0.5
printf 'hello from mousepad' | xclip -selection clipboard
wait_for '[[ $(entries) -ge 1 ]]'
check "text captured" [ "$(jq_ "s['entries'][0]['text']")" = "hello from mousepad" ]
SRC=$(jq_ "s['entries'][0]['source_app']")
check "source app is mousepad's desktop id ($SRC)" grep -qi mousepad <<<"$SRC"

printf 'سلام دنیا، این یک آزمایش است' | xclip -selection clipboard
wait_for '[[ $(entries) -ge 2 ]]'
check "Persian text captured" [ "$(jq_ "s['entries'][0]['text']")" = "سلام دنیا، این یک آزمایش است" ]

N=$(entries)
printf 'hunter2' | xclip -selection clipboard -t x-kde-passwordManagerHint
sleep 1
check "password-hinted copy skipped" [ "$(entries)" = "$N" ]

printf 'ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' | xclip -selection clipboard
sleep 1
check "token-looking text skipped" [ "$(entries)" = "$N" ]

magick -size 64x48 xc:'#A496FF' "$MEMORA_WORK/img.png"
xclip -selection clipboard -t image/png -i "$MEMORA_WORK/img.png"
wait_for '[[ $(entries) -gt $N ]]'
check "image captured" [ "$(jq_ "s['entries'][0]['kind']")" = image ]
check "image size read (64 px)" [ "$(jq_ "s['entries'][0]['width']")" = 64 ]

printf '#FF8FBF' | xclip -selection clipboard; sleep 0.6
printf 'fn main() {\n    println!("hi");\n}\n' | xclip -selection clipboard; sleep 0.6
printf 'https://github.com/rwin96/memora' | xclip -selection clipboard; sleep 0.8

echo "-- popup"
"$BIN" --toggle
wait_for '[[ -n $(popup) ]]'
P=$(popup)
check "popup shown by --toggle" [ -n "$P" ]
check "popup WM_CLASS matches the i3 rule" grep -qi memora <<<"$(xprop -id "$P" WM_CLASS)"
check "popup is focused" [ "$(xdotool getactivewindow 2>/dev/null)" = "$P" ]
check "popup floats in i3" grep -q '"floating":"user_on"' <<<"$(i3-msg -t get_tree)"
eval "$(xdotool getwindowgeometry --shell "$P")"
CX=$((X + WIDTH / 2)) CY=$((Y + HEIGHT / 2))
check "popup centred ($CX,$CY)" [ $((CX > 900 && CX < 1020 && CY > 480 && CY < 600)) = 1 ]
sleep 0.6
import -window root "$MEMORA_SHOTS/x11-01-popup.png"

xdotool type --delay 40 'hello'
sleep 0.6
import -window root "$MEMORA_SHOTS/x11-02-search.png"
xdotool key Return
wait_for '[[ -z $(popup) ]]'
check "Enter closes the popup" [ -z "$(popup)" ]
wait_for '[[ "$(clip)" = "hello from mousepad" ]]'
check "Enter copied the found item" [ "$(clip)" = "hello from mousepad" ]
sleep 0.5
check "own copy-back not re-captured as new" [ "$(jq_ "sum(1 for e in s['entries'] if e['text']=='hello from mousepad')")" = 1 ]
check "copied item moved to the top" [ "$(jq_ "s['entries'][0]['text']")" = "hello from mousepad" ]

"$BIN" --toggle; wait_for '[[ -n $(popup) ]]'
xdotool key alt+3; sleep 0.6
import -window root "$MEMORA_SHOTS/x11-03-images.png"
xdotool key Return
wait_for '[[ -z $(popup) ]]'
sleep 0.3
check "image copied back as PNG" grep -qx image/png <<<"$(xclip -selection clipboard -t TARGETS -o)"
xclip -selection clipboard -t image/png -o >"$MEMORA_WORK/back.png" 2>/dev/null
check "copied-back image is the same picture" [ "$(magick identify -format %wx%h "$MEMORA_WORK/back.png" 2>/dev/null)" = 64x48 ]

echo "-- focus"
"$BIN" --toggle; wait_for '[[ -n $(popup) ]]'
xdotool key Down; sleep 0.3
import -window root "$MEMORA_SHOTS/x11-04-stage.png"
xdotool windowactivate --sync "$(xdotool search --onlyvisible --class mousepad | head -1)"
wait_for '[[ -z $(popup) ]]'
check "popup closes when another window takes focus" [ -z "$(popup)" ]

"$BIN" --toggle; wait_for '[[ -n $(popup) ]]'
"$BIN" --toggle; wait_for '[[ -z $(popup) ]]'
check "--toggle closes an open popup" [ -z "$(popup)" ]

"$BIN" --toggle; wait_for '[[ -n $(popup) ]]'
xdotool key Escape; wait_for '[[ -z $(popup) ]]'
check "Esc closes the popup" [ -z "$(popup)" ]

echo "-- inline edit"
"$BIN" --toggle; wait_for '[[ -n $(popup) ]]'
xdotool key alt+1; sleep 0.3
xdotool type --delay 40 'hello from'; sleep 0.8
xdotool key Right; sleep 0.5
xdotool key End; xdotool type --delay 30 ' edited'; sleep 0.3
import -window root "$MEMORA_SHOTS/x11-05-edit.png"
xdotool windowactivate --sync "$(xdotool search --onlyvisible --class mousepad | head -1)"; sleep 0.6
check "popup stays open while editing, even unfocused" [ -n "$(popup)" ]
xdotool windowactivate --sync "$(popup)"; sleep 0.3
xdotool key Return
wait_for '[[ "$(clip)" = "hello from mousepad edited" ]]'
check "Enter saves the edit and copies it" [ "$(clip)" = "hello from mousepad edited" ]

echo "-- image files and browser copies"
# File managers copy a file as its path (Thunar, Nautilus) or file:// URI.
F="$MEMORA_WORK/files"; mkdir -p "$F/My Pictures"
magick -size 400x240 gradient:'#8F7BFF'-'#F06CA8' "$F/base.png"
newest() { jq_ "s['entries'][0]['$1']"; }
copy_file_as_text() {  # $1 = text to copy; waits for a new entry
  local n; n=$(entries)
  printf '%s' "$1" | xclip -selection clipboard
  wait_for "[[ \$(entries) -gt $n ]]"
}
for fmt in png jpg webp gif bmp tiff svg ico jxl avif heic; do
  file="$F/pic-$fmt.$fmt"
  case $fmt in
    svg) printf '<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><rect width="300" height="200" fill="#A496FF"/><circle cx="150" cy="100" r="60" fill="#F06CA8"/></svg>' >"$file" ;;
    ico) magick "$F/base.png" -resize 64x64 "$file" ;;
    avif) command -v avifenc >/dev/null && avifenc -q 60 "$F/base.png" "$file" >/dev/null 2>&1 ;;
    heic) command -v heif-enc >/dev/null && heif-enc -q 60 "$F/base.png" -o "$file" >/dev/null 2>&1 ;;
    *) magick "$F/base.png" "$file" ;;
  esac
  if [[ ! -s "$file" ]]; then echo "  skip $fmt file copy (no encoder installed)"; continue; fi
  copy_file_as_text "$file"
  check "$fmt file copied by path → image" [ "$(newest kind)" = image ]
done
mv "$F/pic-png.png" "$F/My Pictures/عکس من.png"
copy_file_as_text "file://$(python3 -c 'import sys,urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$F/My Pictures/عکس من.png")"
check "file:// URI with spaces and Persian name → image" [ "$(newest kind)" = image ]
"$BIN" --toggle; wait_for '[[ -n $(popup) ]]'
xdotool key alt+3; sleep 0.8
import -window root "$MEMORA_SHOTS/x11-07-image-file.png"
xdotool key Escape; wait_for '[[ -z $(popup) ]]'

copy_file_as_text "$F/missing.png"
check "path to a missing image stays text" [ "$(newest kind)" = text ]
printf 'not a picture' >"$F/fake.png"
copy_file_as_text "$F/fake.png"
check "undecodable 'image' file stays text" [ "$(newest kind)" = text ]
copy_file_as_text "$F/pic-gif.gif"$'\n'"$F/pic-bmp.bmp"
check "several files stay text" [ "$(newest kind)" = text ]

magick -size 320x200 xc:'#33AA77' "$F/web.png"
N=$(entries)
python3 "$ROOT/tests/x11/offer.py" --text 'https://example.com/pics/cat.png?w=320' --image "$F/web.png" image/png & OFFER=$!
wait_for "[[ \$(entries) -gt $N ]]"
check "browser 'Copy image' (picture + its URL) → image" [ "$(newest kind)" = image ]
check "…the right picture (320 px)" [ "$(newest width)" = 320 ]
wait $OFFER
N=$(entries)
python3 "$ROOT/tests/x11/offer.py" --text $'Name\tScore\nAli\t20' --image "$F/web.png" image/png & OFFER=$!
wait_for "[[ \$(entries) -gt $N ]]"
check "spreadsheet cells (text + bitmap) stay text" [ "$(newest kind)" = text ]
wait $OFFER

echo "-- open links"
# A fake default browser that records what it is asked to open.
OPENED="$MEMORA_WORK/opened.txt"; : >"$OPENED"
mkdir -p "$XDG_DATA_HOME/applications"
printf '#!/bin/sh\nprintf "%%s\\n" "$@" >>"%s"\n' "$OPENED" >"$MEMORA_WORK/browser.sh"
chmod +x "$MEMORA_WORK/browser.sh"
cat >"$XDG_DATA_HOME/applications/test-browser.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Test Browser
Exec=$MEMORA_WORK/browser.sh %u
MimeType=x-scheme-handler/http;x-scheme-handler/https;
NoDisplay=true
EOF
printf '[Default Applications]\nx-scheme-handler/http=test-browser.desktop\nx-scheme-handler/https=test-browser.desktop\n' \
  >"$XDG_CONFIG_HOME/mimeapps.list"
newest_is() { wait_for "[[ \"\$(jq_ \"s['entries'][0]['text']\")\" = '$1' ]]"; }
open_popup() { "$BIN" --toggle; wait_for '[[ -n $(popup) ]]'; sleep 0.4; }
first_row() {  # centre of the popup's first row, in screen coordinates
  eval "$(xdotool getwindowgeometry --shell "$(popup)")"
  RX=$((X + 175)) RY=$((Y + 127))
}

printf 'https://example.org/memora?q=1&lang=fa' | xclip -selection clipboard
newest_is 'https://example.org/memora?q=1&lang=fa'
open_popup
import -window root "$MEMORA_SHOTS/x11-links-popup.png"
xdotool key ctrl+Return
wait_for '[[ -z $(popup) ]]'
check "Ctrl+Enter on a link closes the popup" [ -z "$(popup)" ]
wait_for '[[ -s $OPENED ]]'
check "…and opens it in the default browser" grep -qxF 'https://example.org/memora?q=1&lang=fa' "$OPENED"

printf 'www.example.net/page' | xclip -selection clipboard
newest_is 'www.example.net/page'
open_popup
first_row
xdotool mousemove "$RX" "$RY" keydown ctrl click 1 keyup ctrl
wait_for '[[ -z $(popup) ]]'
wait_for 'grep -q example.net "$OPENED"'
check "Ctrl+click on a link opens it (www. gets https://)" grep -qxF 'https://www.example.net/page' "$OPENED"
check "…without copying it again" [ "$(clip)" = 'www.example.net/page' ]

printf 'https://example.com/preview-click' | xclip -selection clipboard
newest_is 'https://example.com/preview-click'
open_popup
eval "$(xdotool getwindowgeometry --shell "$(popup)")"
xdotool mousemove $((X + 400)) $((Y + 288)); sleep 0.4
import -window root "$MEMORA_SHOTS/x11-links-preview-hover.png"
xdotool click 1
wait_for 'grep -q preview-click "$OPENED"'
check "clicking the blue link in the preview opens it" grep -qxF 'https://example.com/preview-click' "$OPENED"
wait_for '[[ -z $(popup) ]]'
check "…and closes the popup" [ -z "$(popup)" ]

printf 'https://example.com/from-menu' | xclip -selection clipboard
newest_is 'https://example.com/from-menu'
open_popup
first_row
xdotool mousemove "$RX" "$RY"; sleep 0.3; xdotool click 3; sleep 0.6
import -window root "$MEMORA_SHOTS/x11-links-menu.png"
xdotool mousemove "$RX" $((RY + 55)) click 1  # "Open Link", under "Copy"
wait_for 'grep -q from-menu "$OPENED"'
check "right-click menu → Open Link" grep -qxF 'https://example.com/from-menu' "$OPENED"
wait_for '[[ -z $(popup) ]]'

printf 'just some words' | xclip -selection clipboard
newest_is 'just some words'
printf 'https://example.com/not-this' | xclip -selection clipboard
newest_is 'https://example.com/not-this'
LINES_BEFORE=$(wc -l <"$OPENED")
open_popup
xdotool key Down ctrl+Return
wait_for '[[ -z $(popup) ]]'
wait_for '[[ "$(clip)" = "just some words" ]]'
check "Ctrl+Enter on plain text still just copies it" [ "$(clip)" = 'just some words' ]
sleep 0.8
check "…and opens nothing" [ "$(wc -l <"$OPENED")" = "$LINES_BEFORE" ]
N=$(entries)
open_popup
first_row  # copying the text moved it to the top: the link is the 2nd row
xdotool mousemove "$RX" $((RY + 44)) click 1
wait_for '[[ -z $(popup) ]]'
check "a plain click on a link still copies it" wait_for '[[ "$(clip)" = "https://example.com/not-this" ]]'
check "…and opens nothing" [ "$(wc -l <"$OPENED")" = "$LINES_BEFORE" ]

echo "-- paste after choosing"
TGT="$MEMORA_WORK/target.json"
python3 "$ROOT/tests/x11/target.py" "$TGT" & TARGET=$!
wait_for '[[ -n $(xdotool search --onlyvisible --name "^Paste Target$" 2>/dev/null) ]]'
TW=$(xdotool search --onlyvisible --name '^Paste Target$' | head -1)
tgt() { python3 -c "import json; print(json.load(open('$TGT'))['$1'])"; }
choose_newest() {  # $1 = text made newest; picks it in the popup with Enter
  printf '%s' "$1" | xclip -selection clipboard
  wait_for "[[ \"\$(jq_ \"s['entries'][0]['text']\")\" = '$1' ]]"
  xdotool windowactivate --sync "$2"; sleep 0.3
  "$BIN" --toggle; wait_for '[[ -n $(popup) ]]'; sleep 0.3
  xdotool key Return; wait_for '[[ -z $(popup) ]]'
}
choose_newest "first pick" "$TW"; sleep 1.2
check "off by default: choosing only copies" [ -z "$(tgt text)" ]
gapplication action io.github.memora.Memora paste-on-copy
choose_newest "pasted by Memora" "$TW"
wait_for '[[ "$(tgt text)" = "pasted by Memora" ]]'
check "on: the item is pasted into the previous window" [ "$(tgt text)" = "pasted by Memora" ]
check "…with Ctrl+V" grep -q '"ctrl+v"' "$TGT"
check "…and that window has focus again" [ "$(xdotool getactivewindow)" = "$TW" ]
setxkbmap -layout ir,us
choose_newest "pasted under Persian" "$TW"
wait_for '[[ "$(tgt text)" = *"pasted under Persian" ]]'
check "pastes while the Persian layout is active" grep -q 'pasted under Persian' "$TGT"
setxkbmap -layout us
kill $TARGET
TERM_STATE="$MEMORA_WORK/term.json"
python3 "$ROOT/tests/x11/target.py" "$TERM_STATE" --class kitty --title "Fake Terminal" & FAKE_TERM=$!
wait_for '[[ -n $(xdotool search --onlyvisible --name "^Fake Terminal$" 2>/dev/null) ]]'
FT=$(xdotool search --onlyvisible --name '^Fake Terminal$' | head -1)
choose_newest "for the terminal" "$FT"
wait_for "grep -q 'ctrl+shift+v' '$TERM_STATE'"
check "terminals get Ctrl+Shift+V" grep -q '"ctrl+shift+v"' "$TERM_STATE"
kill $FAKE_TERM
gapplication action io.github.memora.Memora paste-on-copy

echo "-- library"
"$BIN" & sleep 1.5
LIB=$(xdotool search --onlyvisible --name 'Clipboard History' | head -1)
check "launching again opens the library" [ -n "$LIB" ]
sleep 0.5
import -window root "$MEMORA_SHOTS/x11-06-library.png"

echo "-- updates"
checks() { grep -c 'GET /latest.json' "$MEMORA_WORK/http.log"; }
wait_for '[[ "$(jq_ "s[\"update\"]")" = Available ]]'
check "opening the library checked once (the popup never does)" [ "$(checks)" = 1 ]
check "library offers the update (9.9.9 > current)" [ "$(jq_ "s['update']")" = Available ]
sleep 0.5
import -window root "$MEMORA_SHOTS/x11-08-update-banner.png"
gapplication action io.github.memora.Memora preferences; sleep 1
xdotool key End; sleep 0.3
for _ in 1 2 3 4 5 6 7 8; do xdotool key Page_Down; done; sleep 0.8
import -window root "$MEMORA_SHOTS/x11-11-preferences-updates.png"
xdotool key Escape; sleep 0.6
gapplication action io.github.memora.Memora install-update
wait_for "grep -q 'GET /$PKG.sha256' '$MEMORA_WORK/http.log'"
check "package and checksum downloaded" grep -q "GET /$PKG " "$MEMORA_WORK/http.log"
sleep 1
import -window root "$MEMORA_SHOTS/x11-09-password.png"
xdotool type --delay 30 'wrong-password'; xdotool key Return
sleep 1.5
check "wrong password: nothing installed" [ ! -e "$MEMORA_WORK/fake-sudo.log" ]
import -window root "$MEMORA_SHOTS/x11-10-password-again.png"
xdotool type --delay 30 'test-password'; xdotool key Return
wait_for '[[ -e $MEMORA_WORK/fake-sudo.log ]]'
check "installs with dnf as root after the right password" grep -q "^dnf install -y .*/memora/updates/$PKG\$" "$MEMORA_WORK/fake-sudo.log"
check "installs exactly the verified download" [ "$(sed -n 2p "$MEMORA_WORK/fake-sudo.log")" = "$(cut -d' ' -f1 "$REL/$PKG.sha256")" ]
wait_for '! kill -0 $MEMORA_PID 2>/dev/null'
check "Memora quits to restart into the new version" bash -c "! kill -0 $MEMORA_PID 2>/dev/null"
wait_for '[[ -e $MEMORA_WORK/relaunched ]]'
check "…and the new version starts after it exits" [ -e "$MEMORA_WORK/relaunched" ]
check "password never written to the log" bash -c "! grep -q -e test-password -e wrong-password '$MEMORA_WORK/memora.log'"

echo
echo "$PASS passed, $FAIL failed  (logs and screenshots: $MEMORA_WORK, $MEMORA_SHOTS)"
grep -E "panicked|CRITICAL" "$MEMORA_WORK/memora.log" && FAIL=$((FAIL+1))
pkill -P $$ 2>/dev/null
[[ $FAIL = 0 ]]
