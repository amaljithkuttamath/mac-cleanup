#!/bin/sh
# Create a disposable folder outside both the app and the XCTest runner containers.
set -eu
repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
sample=$(mktemp -d /private/tmp/mac-cleanup-ui.XXXXXX)
trap 'rm -rf "$sample"' EXIT
folder="$sample/Sample Downloads"
mkdir "$folder"
python3 - "$folder" <<'PY'
from pathlib import Path
import sys
folder = Path(sys.argv[1])
for name, size in [("Draft export.mov", 524288), ("Workshop recording.m4a", 280000),
                   ("Contact sheet.pdf", 94000), ("Storyboard.png", 65000), ("Keep.txt", 2)]:
    (folder / name).write_bytes(b"\0" * size)
PY
TEST_RUNNER_MAC_CLEANUP_UI_FIXTURE="$folder" xcodebuild -project "$repo/app-store/MacCleanup.xcodeproj" \
  -scheme "Mac Cleanup" -destination "platform=macOS,arch=$(uname -m)" -parallel-testing-enabled NO \
  -test-timeouts-enabled YES CODE_SIGN_IDENTITY=- "$@" test
