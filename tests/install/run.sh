#!/usr/bin/env bash
# Tests scripts/install.sh the way users run it (curl … | bash) in clean
# Ubuntu 26.04 and Fedora 45 containers, against a local fake GitHub release
# serving the packages from target/packages (scripts/build-packages.sh).
#   tests/install/run.sh [target]...   (default: all)
# Targets: ubuntu26.04 (updates the published 0.1.0), ubuntu24.04, debian13,
# fedora45, fedora44.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
ENGINE=$(command -v docker || command -v podman)
# MEMORA_CPUS=4 caps each container (and the compiler) at 4 cores: slower,
# but keeps a laptop cool.
CAP=(); [[ -n ${MEMORA_CPUS:-} ]] && CAP=(--cpus "$MEMORA_CPUS" -e CARGO_BUILD_JOBS="$MEMORA_CPUS")
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
W=$(mktemp -d "${TMPDIR:-/tmp}/memora-install.XXXXXX")
REL="$W/release"; mkdir -p "$REL"
cp "$ROOT"/target/packages/memora* "$ROOT/scripts/install.sh" "$REL/" || {
  echo "Build the packages first: scripts/build-packages.sh"; exit 1; }
PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
U="http://127.0.0.1:$PORT"

release_json() {  # $1 tag, $2 folder of the release ("" or "bad/")
  local assets=() f
  for f in "$REL"/memora*.deb "$REL"/memora*.rpm; do
    f=$(basename "$f")
    assets+=("{\"name\": \"$f\", \"browser_download_url\": \"$U/$2$f\"}")
    assets+=("{\"name\": \"$f.sha256\", \"browser_download_url\": \"$U/$2$f.sha256\"}")
  done
  local IFS=,
  printf '{\n  "tag_name": "v%s",\n  "html_url": "%s/",\n  "assets": [%s]\n}\n' "$1" "$U" "${assets[*]}"
}
release_json "$VERSION" "" >"$REL/latest.json"
# A "newer" release whose checksum doesn't match its package.
release_json 99.0.0 bad/ >"$REL/tampered.json"
mkdir -p "$REL/bad"
# The same packages, published with wrong checksums.
for f in "$REL"/memora*.deb "$REL"/memora*.rpm; do
  ln -s "../$(basename "$f")" "$REL/bad/"
  echo "0000  $(basename "$f")" >"$REL/bad/$(basename "$f").sha256"
done

python3 -m http.server --bind 127.0.0.1 "$PORT" --directory "$REL" >"$W/http.log" 2>&1 &
HTTP=$!
trap 'kill $HTTP 2>/dev/null' EXIT
sleep 0.5

TARGETS=("$@"); [[ ${#TARGETS[@]} -gt 0 ]] || TARGETS=(ubuntu26.04 ubuntu24.04 debian13 fedora45 fedora44)
STATUS=0
for t in "${TARGETS[@]}"; do
  case $t in
    ubuntu26.04) IMAGE=ubuntu:26.04 KIND=deb OLD=0.1.0 ;;
    ubuntu24.04) IMAGE=ubuntu:24.04 KIND=deb OLD= ;;
    debian13)    IMAGE=debian:13    KIND=deb OLD= ;;
    fedora45)    IMAGE=fedora:45    KIND=rpm OLD= ;;
    fedora44)    IMAGE=fedora:44    KIND=rpm OLD= ;;
    *) echo "unknown target: $t" >&2; exit 2 ;;
  esac
  echo "== $t: install.sh on $IMAGE"
  # A copy, labelled for the container (SELinux), so the repo is untouched.
  T="$W/t-$t"; cp -r "$ROOT/tests/install" "$T"
  "$ENGINE" run --rm "${CAP[@]}" --network host -v "$T:/t:ro,Z" "$IMAGE" \
    bash /t/in-container.sh "$KIND" "$U" "$VERSION" "$OLD" || STATUS=1
done
exit $STATUS
