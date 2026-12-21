#!/usr/bin/env bash
# Runs the Memora end-to-end integration test inside an isolated, headless
# GNOME Shell (own D-Bus session, own dconf/XDG dirs, own Wayland socket).
# It never touches the user's real session, settings or clipboard.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
# MEMORA_SKIP_BUILD=1 with MEMORA_APP: test that binary (run-matrix.sh).
if [[ -z ${MEMORA_SKIP_BUILD:-} ]]; then
  cargo build --release --manifest-path "$ROOT/Cargo.toml" -p memora-app
  export MEMORA_APP="$ROOT/target/release/memora"
fi
T=$(mktemp -d "${TMPDIR:-/tmp}/memora-e2e.XXXXXX")
export XDG_CONFIG_HOME="$T/config" XDG_DATA_HOME="$T/data" XDG_CACHE_HOME="$T/cache" XDG_STATE_HOME="$T/state"
export MEMORA_TESTBED="$T" MEMORA_ROOT="$ROOT"
unset WAYLAND_DISPLAY DISPLAY
echo "testbed: $T"
exec dbus-run-session -- python3 -I "${1:-$ROOT/tests/testbed/e2e.py}"
