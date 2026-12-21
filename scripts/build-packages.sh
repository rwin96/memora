#!/usr/bin/env bash
# Builds the release packages in clean containers (Docker or Podman):
#   Ubuntu 24.04 → target/packages/memora_<v>_amd64.deb (+ .sha256)
#                  for Ubuntu 24.04 and 26.04, and Debian 13
#   Fedora 44    → target/packages/memora-<v>-1.fc44.x86_64.rpm (+ .sha256)
#                  for Fedora 44 and 45
# Each package depends on the library versions of the distribution it was
# built on, so each is built on the oldest release it supports.
#   scripts/build-packages.sh [deb|rpm]...   (default: both)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
ENGINE=$(command -v docker || command -v podman)
# MEMORA_CPUS=4 caps each container (and the compiler) at 4 cores: slower,
# but keeps a laptop cool.
CAP=(); [[ -n ${MEMORA_CPUS:-} ]] && CAP=(--cpus "$MEMORA_CPUS" -e CARGO_BUILD_JOBS="$MEMORA_CPUS")
OUT="$ROOT/target/packages"
mkdir -p "$OUT"
TARGETS=("$@"); [[ ${#TARGETS[@]} -gt 0 ]] || TARGETS=(deb rpm)

for t in "${TARGETS[@]}"; do
  case $t in
    deb) IMAGE=ubuntu:24.04
         SETUP='export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq build-essential pkgconf libgtk-4-dev libadwaita-1-dev curl dpkg-dev fakeroot libglib2.0-bin ca-certificates >/dev/null'
         BUILD='scripts/build-deb.sh'; RESULT='target/release/deb/*.deb*' ;;
    rpm) IMAGE=fedora:44
         SETUP='dnf install -y -q gcc pkgconf-pkg-config gtk4-devel libadwaita-devel rpm-build glib2 binutils findutils curl >/dev/null'
         BUILD='scripts/build-rpm.sh'; RESULT='target/release/rpm/*.rpm*' ;;
    *) echo "unknown package type: $t" >&2; exit 1 ;;
  esac
  # A clean copy of the working tree (committed or not), without build output.
  SRC=$(mktemp -d "${TMPDIR:-/tmp}/memora-$t.XXXXXX")
  tar -C "$ROOT" --exclude=./target --exclude=./.git --exclude='HANDOFF*' -cf - . | tar -C "$SRC" -xf -
  echo "== $t on $IMAGE"
  "$ENGINE" run --rm "${CAP[@]}" -v "$SRC:/src:Z" -v "memora-rustup-$t:/root/.rustup" \
    -v "memora-cargo-$t:/root/.cargo" -w /src "$IMAGE" bash -c "set -e
    $SETUP
    command -v cargo >/dev/null || [ -x /root/.cargo/bin/cargo ] ||
      curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal >/dev/null
    export PATH=/root/.cargo/bin:\$PATH
    $BUILD
    chown -R $(id -u):$(id -g) /src/target"
  cp $SRC/$RESULT "$OUT/"
  rm -rf "$SRC"
done
ls -l "$OUT"
