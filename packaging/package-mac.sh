#!/bin/bash
# Run on a Mac with Rust and Apple's command line tools. Builds dist/Shiftover.app for both kinds of Mac, and its zip.
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
target="${CARGO_TARGET_DIR:-target}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Keep this Mac's user name out of the app.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=home"
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin --target x86_64-apple-darwin

app=dist/Shiftover.app
rm -rf "$app" dist/Shiftover-mac.zip
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/Shiftover" \
  "$target/aarch64-apple-darwin/release/shiftover" "$target/x86_64-apple-darwin/release/shiftover"
sed "s/VERSION/${version%%-*}/" packaging/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

mkdir "$work/icon.iconset"
for size in 16 32 128 256; do
  sips -z $size $size assets/icon.png --out "$work/icon.iconset/icon_${size}x${size}.png" > /dev/null
done
cp "$work/icon.iconset/icon_32x32.png" "$work/icon.iconset/icon_16x16@2x.png"
cp "$work/icon.iconset/icon_256x256.png" "$work/icon.iconset/icon_128x128@2x.png"
iconutil -c icns "$work/icon.iconset" -o "$app/Contents/Resources/icon.icns"

# "-" signs it for running only. It isn't an Apple developer signature, so the first opening needs the user's OK.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" dist/Shiftover-mac.zip
(cd dist && shasum -a 256 Shiftover-mac.zip > SHA256SUMS-mac.txt)

# Try the app from the zip, without touching real chats.
ditto -x -k dist/Shiftover-mac.zip "$work/try"
run="$work/try/Shiftover.app/Contents/MacOS/Shiftover"
export SHIFTOVER_HOME="$work/home"
[ "$("$run" --version)" = "$version" ] || { echo "Version check failed"; exit 1; }
status="$(echo '{"session_id":"check","context_window":{"used_percentage":31}}' | "$run" statusline one)"
[ "$status" = "Account 1 | chat length 31%" ] || { echo "Status line check failed: $status"; exit 1; }
echo '{"jsonrpc":"2.0","id":7,"method":"ping"}' | "$run" helpers one | grep -q '"id":7' || { echo "Helper check failed"; exit 1; }

# Open the window too. It has to still be running after a few seconds.
"$run" & window=$!
sleep 8
kill -0 $window || { echo "The window didn't stay open"; cat "$SHIFTOVER_HOME/errors.log" || true; exit 1; }
screencapture -x dist/window.png || true
kill $window
cat "$SHIFTOVER_HOME/errors.log" 2>/dev/null || true
echo "Ready: dist/Shiftover-mac.zip"
