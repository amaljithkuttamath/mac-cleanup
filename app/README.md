# Mac Cleanup native development app

SwiftUI/AppKit desktop client, targeting macOS 14+. Build from the repository root:

```sh
./scripts/build-app.sh
open "dist/Mac Cleanup.app"
```

Use Rust 1.94+, Swift 5.9+ and Apple command-line developer tools. The script's Rust build is offline, so dependencies must already be cached. It builds the Rust CLI and Swift executable, packages `dist/Mac Cleanup.app`, bundles `Contents/Helpers/macctl`, and applies/verifies an ad-hoc signature by default. Optional Developer ID signing and explicit notarization are documented in [integration setup](../docs/integration-setup.md); neither release path has been exercised without credentials. It does not install the app, alter permissions or install a login service/schedule.

## Structure and transport

`MacctlApp` owns the native window, Overview, searchable 44-tool library, tables, action/review sheets, Settings and menu bar companion. `MacctlKit` owns the catalog, schema fields, JSON/response models, frozen review and engine transport.

`EngineClient` launches the bundled helper at its exact bundle path with versioned API-1 JSON requests, validates the response version/request ID and performs blocking work away from the main thread. It uses no shell or PATH lookup. The actual CLI implements the `current_exe` worker protocol, so accepted durable jobs can continue after the UI quits. The proposed C ABI is not implemented.

State is shared with the CLI at `~/Library/Application Support/macctl`. `MACCTL_UI_TEST_STATE` can isolate development UI state. This isolates records, not access to the filesystem: use only disposable targets when testing changes. The app starts on Overview; appearance, menu bar visibility and offline preference persist. Menu bar visibility defaults on. No automatic cleanup or broad launch scan runs.

## Local workflows

Guided Care composes read-only module assessments in a durable job and links cleanup findings to their saved scan. Space Map measures a selected root, exposes bounded coverage, supports folder navigation and Quick Look, and sends exact selections to frozen review. Monitors share a five-second sampling model between the window and companion, with CPU history, memory, battery, per-interface network, mounted volumes and available HID devices. Alerts are local; system notification delivery is opt-in and unverified.

Screen Cleaning absorbs input inside Mac Cleanup, offers a three-second Escape hold and a 60-second timeout, and leaves system shortcuts available. Similar images use bounded Vision analysis; users select a keeper before reviewing image Trash actions. Cloud/email settings are public configuration preparation only, with no account authorization or connected adapter.

## Verification

From the repository root, after building the engine:

```sh
MACCTL_TEST_ENGINE="$PWD/target/release/macctl" swift test --package-path app --disable-sandbox --cache-path "$PWD/app/.build/cache"
codesign --verify --deep --strict "dist/Mac Cleanup.app"
```

The environment variable enables the real-engine integration tests; without it those tests skip. See the [release verification report](../docs/release/verification.md) for the tested version, platform coverage, and recovery checks.
