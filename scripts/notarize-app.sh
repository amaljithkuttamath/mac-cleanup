#!/bin/sh
# Explicit release operation: uploads only the built application to Apple's notary service.
# Authentication belongs in an existing notarytool Keychain profile, never in this repository.
set -eu
repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
application="${MACCTL_OUTPUT_DIR:-$repo/dist}/Mac Cleanup.app"
profile="${MACCTL_NOTARY_PROFILE:-}"
if [ -z "$profile" ]; then
    echo "Set MACCTL_NOTARY_PROFILE to an existing notarytool Keychain profile. See docs/integration-setup.md." >&2
    exit 2
fi
if [ ! -d "$application" ]; then
    echo "Build Mac Cleanup.app with MACCTL_SIGNING_IDENTITY first." >&2
    exit 2
fi
codesign --verify --deep --strict "$application"
for target in "$application" "$application/Contents/Helpers/macctl"; do
    signature=$(codesign --display --verbose=4 "$target" 2>&1)
    case "$signature" in
        *"Authority=Developer ID Application:"*) ;;
        *) echo "Developer ID Application signature required: $target" >&2; exit 2 ;;
    esac
    case "$signature" in
        *"(runtime)"*) ;;
        *) echo "Hardened runtime required: $target" >&2; exit 2 ;;
    esac
done
release_dir=$(mktemp -d "$repo/dist/notary.XXXXXX")
archive="$release_dir/macctl-submission.zip"
ditto -c -k --keepParent "$application" "$archive"
xcrun notarytool submit "$archive" --keychain-profile "$profile" --wait --output-format plist > "$release_dir/result.plist"
status=$(/usr/libexec/PlistBuddy -c 'Print :status' "$release_dir/result.plist")
if [ "$status" != Accepted ]; then
    echo "Notarization was not accepted. See $release_dir/result.plist and retrieve the notary log by submission ID." >&2
    exit 1
fi
xcrun stapler staple "$application"
xcrun stapler validate "$application"
spctl --assess --type execute --verbose "$application"
ditto -c -k --keepParent "$application" "$release_dir/macctl-notarized.zip"
(cd "$release_dir" && shasum -a 256 macctl-notarized.zip > SHA256SUMS)
printf 'Notarized artifact: %s/macctl-notarized.zip\n' "$release_dir"
