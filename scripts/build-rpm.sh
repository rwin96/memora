#!/usr/bin/env bash
# Builds the Fedora package: target/release/rpm/memora-<version>-1.<dist>.<arch>.rpm
# plus its .sha256. Needs cargo, rpm-build and glib2 (glib-compile-schemas).
# Run on the oldest Fedora you want to support (or use scripts/build-packages.sh,
# which builds in a clean container).
set -euo pipefail
umask 022
ROOT=$(cd "$(dirname "$0")/.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
OUT="$ROOT/target/release/rpm"

cargo build --release --locked --manifest-path "$ROOT/Cargo.toml" -p memora-app
strip --strip-unneeded "$ROOT/target/release/memora"

TOP=$(mktemp -d)
trap 'rm -rf "$TOP"' EXIT
rpmbuild -bb --quiet \
  --define "_topdir $TOP" \
  --define "memora_version $VERSION" \
  --define "memora_root $ROOT" \
  "$ROOT/packaging/memora.spec"
mkdir -p "$OUT"
RPM=$(find "$TOP/RPMS" -name "memora-$VERSION-*.rpm" | head -1)
cp "$RPM" "$OUT/"
NAME=$(basename "$RPM")
(cd "$OUT" && sha256sum "$NAME" > "$NAME.sha256")
echo "Built $OUT/$NAME"
rpm -qp --requires "$OUT/$NAME" | grep -v '^rpmlib' | tr '\n' ' '; echo
