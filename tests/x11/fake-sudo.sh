#!/usr/bin/env bash
# Stands in for sudo in tests/x11/e2e.sh: accepts `-S -k -p '' -- cmd…`,
# reads the password from stdin, and records the command instead of running
# it. The right password is "test-password".
while [[ $# -gt 0 && "$1" != "--" ]]; do shift; done
shift
IFS= read -r password
if [[ "$password" != "test-password" ]]; then
  echo "Sorry, try again." >&2
  echo "sudo: 1 incorrect password attempt" >&2
  exit 1
fi
pkg="${*: -1}"
{ echo "$*"; sha256sum "$pkg" | cut -d' ' -f1; } >"$MEMORA_WORK/fake-sudo.log"
