#!/usr/bin/env bash
# Runs the headless GNOME Shell end-to-end suite (tests/testbed/e2e.py) on
# each supported GNOME Shell version, each in a clean container of a
# distribution that ships it. Memora is built inside each container, against
# that distribution's libraries, exactly as users would get it.
#   tests/testbed/run-matrix.sh [46 47 48 49 50 51]...   (default: all)
# Needs Docker or Podman. Results: target/testbed-matrix/<version>.log
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
ENGINE=$(command -v docker || command -v podman)
# MEMORA_CPUS=4 caps each container (and the compiler) at 4 cores: slower,
# but keeps a laptop cool.
CAP=(); [[ -n ${MEMORA_CPUS:-} ]] && CAP=(--cpus "$MEMORA_CPUS" -e CARGO_BUILD_JOBS="$MEMORA_CPUS")
OUT="$ROOT/target/testbed-matrix"
mkdir -p "$OUT"

APT='export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq --no-install-recommends
  gnome-shell dbus dbus-user-session dconf-service dconf-gsettings-backend libglib2.0-bin
  gir1.2-gtk-4.0 python3-gi mesa-utils libgl1-mesa-dri libegl-mesa0 fonts-dejavu-core xauth
  build-essential pkgconf libgtk-4-dev libadwaita-1-dev curl ca-certificates >/dev/null'
DNF='dnf install -y -q --setopt=install_weak_deps=False
  gnome-shell dbus-daemon dconf glib2 gtk4 python3-gobject mesa-dri-drivers mesa-libEGL
  dejavu-sans-fonts gcc pkgconf-pkg-config gtk4-devel libadwaita-devel curl findutils >/dev/null'
# Fedora releases past their end of life are served from the archive.
ARCHIVE='rm -f /etc/yum.repos.d/fedora-cisco-openh264.repo && sed -i -e "s|^metalink=|#metalink=|" -e "s|^#baseurl=http://download.example/pub/fedora/linux|baseurl=https://archives.fedoraproject.org/pub/archive/fedora/linux|" /etc/yum.repos.d/fedora*.repo &&'

image() {
  case $1 in
    46) echo "ubuntu:24.04|$APT" ;;            # Ubuntu 24.04 LTS
    47) echo "fedora:41|$ARCHIVE $DNF" ;;
    48) echo "debian:13|$APT" ;;                # Debian 13
    49) echo "fedora:43|$DNF" ;;
    50) echo "ubuntu:26.04|$APT" ;;            # Ubuntu 26.04 LTS
    51) echo "fedora:45|$DNF" ;;
    *) return 1 ;;
  esac
}

VERSIONS=("$@"); [[ ${#VERSIONS[@]} -gt 0 ]] || VERSIONS=(46 47 48 49 50 51)
declare -A RESULT
for v in "${VERSIONS[@]}"; do
  spec=$(image "$v") || { echo "unknown GNOME version: $v" >&2; exit 2; }
  IMAGE=${spec%%|*} SETUP=$(tr "\n" " " <<<"${spec#*|}")
  # A clean copy of the working tree (committed or not), without build output.
  SRC=$(mktemp -d "${TMPDIR:-/tmp}/memora-gnome$v.XXXXXX")
  tar -C "$ROOT" --exclude=./target --exclude=./.git --exclude='HANDOFF*' -cf - . | tar -C "$SRC" -xf -
  LOGS="$OUT/$v"; rm -rf "$LOGS"; mkdir -p "$LOGS"
  echo "== GNOME $v on $IMAGE"
  "$ENGINE" run --rm "${CAP[@]}" -v "$SRC:/src:Z" -v "$LOGS:/logs:Z" -v "memora-rustup-gnome$v:/root/.rustup" \
    -v "memora-cargo-gnome$v:/root/.cargo" -v "memora-target-gnome$v:/target" \
    -e CARGO_TARGET_DIR=/target -w /src "$IMAGE" bash -c "set -e
    $SETUP
    command -v cargo >/dev/null || [ -x /root/.cargo/bin/cargo ] ||
      curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal >/dev/null
    export PATH=/root/.cargo/bin:\$PATH
    echo \"gnome-shell: \$(gnome-shell --version)\"
    cargo build --release --locked -q -p memora-app
    # No systemd runs here: GNOME Shell takes /run/systemd/seats (left by
    # the packages) as a sign of logind and fails without it. Older Shells
    # also want a system bus.
    rm -rf /run/systemd/seats
    mkdir -p /run/dbus && dbus-daemon --system --fork
    useradd -m -u 1500 tester
    mkdir -p /run/user/1500 && chown tester /run/user/1500 && chmod 700 /run/user/1500
    chmod -R a+rX /target /src && chown tester /logs
    su tester -c 'cd /src && export TMPDIR=/logs XDG_RUNTIME_DIR=/run/user/1500 MEMORA_APP=/target/release/memora \
      && MEMORA_SKIP_BUILD=1 tests/testbed/run-e2e.sh' || true
    chmod -R a+rwX /logs
  " >"$OUT/$v.log" 2>&1
  RESULT[$v]=$(grep -E 'checks passed|^gnome-shell:' "$OUT/$v.log" | tr '\n' ' ')
  [[ -n ${RESULT[$v]} ]] || RESULT[$v]="did not run (see $OUT/$v.log)"
  echo "   ${RESULT[$v]}"
  grep -E '\[FAIL\]' "$OUT/$v.log" | head -5
  rm -rf "$SRC"
done
echo
for v in "${VERSIONS[@]}"; do echo "GNOME $v: ${RESULT[$v]}"; done
