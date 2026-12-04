#!/bin/sh
# Build a local application. Ad-hoc signing is the default; release signing is explicit.
set -eu
repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo"
if [ "${MACCTL_SKIP_RUST_BUILD:-0}" != 1 ]; then
    cargo build --release --locked --offline -p macctl-cli
fi
engine="${MACCTL_ENGINE_BINARY:-$repo/target/release/macctl}"
if [ ! -x "$engine" ]; then
    echo "Engine binary is missing: $engine" >&2
    exit 1
fi
swift build --package-path app --configuration release --disable-sandbox --cache-path "$repo/app/.build/cache"
swift_bin=$(swift build --package-path app --configuration release --show-bin-path --cache-path "$repo/app/.build/cache")
output_dir=${MACCTL_OUTPUT_DIR:-"$repo/dist"}
application="$output_dir/Mac Cleanup.app"
mkdir -p "$application/Contents/MacOS" "$application/Contents/Helpers" "$application/Contents/Resources"
cp "$swift_bin/Macctl" "$application/Contents/MacOS/Macctl"
cp "$engine" "$application/Contents/Helpers/macctl"
resources="$application/Contents/Resources"
python3 scripts/bundle-notices.py "$resources/Acknowledgments.txt"
icon_work=$(mktemp -d)
trap 'rm -rf "$icon_work"' EXIT
mkdir "$icon_work/AppIcon.iconset"
cp app-store/Resources/Assets.xcassets/AppIcon.appiconset/*.png "$icon_work/AppIcon.iconset/"
iconutil -c icns "$icon_work/AppIcon.iconset" -o "$resources/AppIcon.icns"
cat > "$application/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Mac Cleanup</string>
<key>CFBundleDisplayName</key><string>Mac Cleanup</string>
<key>CFBundleIdentifier</key><string>dev.macctl.desktop</string>
<key>CFBundleExecutable</key><string>Macctl</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
<key>NSHumanReadableCopyright</key><string>Copyright © 2026 macctl contributors</string>
<key>NSDesktopFolderUsageDescription</key><string>Inspect Desktop files when you choose this location for a scan or cleanup.</string>
<key>NSDocumentsFolderUsageDescription</key><string>Inspect Documents when you choose this location for a scan or cleanup.</string>
<key>NSDownloadsFolderUsageDescription</key><string>Inspect Downloads when you choose this location for a scan or cleanup.</string>
<key>NSRemovableVolumesUsageDescription</key><string>Inspect files on a removable drive you choose.</string>
<key>NSNetworkVolumesUsageDescription</key><string>Inspect files on a shared drive you choose.</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.2.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
version=$("$engine" version | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["version"])')
build_number=${MACCTL_BUILD_NUMBER:-1}
case "$build_number" in
    ""|0*|*[!0-9]*) echo "MACCTL_BUILD_NUMBER must be a positive integer." >&2; exit 2 ;;
esac
plutil -replace CFBundleShortVersionString -string "$version" "$application/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$build_number" "$application/Contents/Info.plist"
identity="${MACCTL_SIGNING_IDENTITY:--}"
if [ "$identity" = - ]; then
    codesign --force --sign - "$application/Contents/Helpers/macctl"
    codesign --force --sign - "$application"
else
    case "$identity" in
        "Developer ID Application:"*) ;;
        *) echo "Release signing requires a Developer ID Application identity." >&2; exit 2 ;;
    esac
    codesign --force --options runtime --timestamp --sign "$identity" "$application/Contents/Helpers/macctl"
    codesign --force --options runtime --timestamp --sign "$identity" "$application"
fi
codesign --verify --deep --strict "$application"
printf 'Built %s\n' "$application"
