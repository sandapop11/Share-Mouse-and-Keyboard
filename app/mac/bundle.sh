#!/bin/bash
# Builds dist/ShareMouse.app for Apple Silicon and Intel Macs. Run on a Mac.
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
for t in "${targets[@]}"; do
    cargo build --release --locked --target "$t"
done
app=dist/ShareMouse.app
rm -rf dist
mkdir -p "$app/Contents/MacOS"
lipo -create target/{aarch64,x86_64}-apple-darwin/release/sharemouse -output "$app/Contents/MacOS/sharemouse"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sed "s/@VERSION@/$version/" mac/Info.plist > "$app/Contents/Info.plist"
# No Apple developer account: signed only so that it runs on Apple Silicon.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" dist/ShareMouse-mac.zip
