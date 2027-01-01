#!/bin/sh
# Run after cargo build --release --locked. Only the executable and its checksum are release assets.
set -eu
name="Shiftover-linux-$(uname -m)"
mkdir -p dist
cp "${CARGO_TARGET_DIR:-target}/release/shiftover" "dist/$name"
chmod 755 "dist/$name"
(cd dist && sha256sum "$name" > SHA256SUMS-linux.txt)

# Exercise the release binary using only the distributed file, without touching real sessions.
SHIFTOVER_HOME=$(mktemp -d)
export SHIFTOVER_HOME
trap 'rm -rf "$SHIFTOVER_HOME"' EXIT
status=$(echo '{"session_id":"check","context_window":{"used_percentage":31}}' | "dist/$name" statusline one)
[ "$status" = "Account 1 | chat length 31%" ] || { echo "Status line check failed: $status" >&2; exit 1; }
reply=$(echo '{"jsonrpc":"2.0","id":7,"method":"ping"}' | "dist/$name" helpers one)
case "$reply" in
  *error*) echo "Helper check failed: $reply" >&2; exit 1 ;;
  *'"id":7'*) ;;
  *) echo "Helper check failed: $reply" >&2; exit 1 ;;
esac
