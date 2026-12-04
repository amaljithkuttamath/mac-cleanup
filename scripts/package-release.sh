#!/bin/bash
# Package the exact direct-edition bundle that passed the Swift integration tests.
set -euo pipefail
app="$PWD/dist/Mac Cleanup.app"
output="$PWD/dist/release"
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
arch=$(uname -m)
name="Mac-Cleanup-${version}-${arch}.zip"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
ditto -c -k --keepParent "$app" "$work/$name"
ditto -x -k "$work/$name" "$work/unpacked"
bundle="$work/unpacked/Mac Cleanup.app"
codesign --verify --deep --strict "$bundle"
lipo -verify_arch "$arch" "$bundle/Contents/MacOS/Macctl"
engine="$bundle/Contents/Helpers/macctl"
lipo -verify_arch "$arch" "$engine"
"$engine" --state-dir "$work/state" version | jq -e --arg v "$version" '.status == "ok" and .data.version == $v' >/dev/null
(cd "$work" && shasum -a 256 "$name" > SHA256SUMS && shasum -a 256 -c SHA256SUMS)
mkdir -p "$output"
mv "$work/$name" "$work/SHA256SUMS" "$output/"
