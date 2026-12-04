<p align="center">
  <img src="app-store/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="96" height="96" alt="Mac Cleanup app icon">
</p>
<h1 align="center">Mac Cleanup</h1>
<p align="center">Find what’s taking up space on your Mac. Review what goes. Keep an eye on the rest from the menu bar.</p>
<p align="center">
  <a href="https://github.com/amaljithkuttamath/mac-cleanup/actions/workflows/ci.yml"><img src="https://github.com/amaljithkuttamath/mac-cleanup/actions/workflows/ci.yml/badge.svg?branch=main" alt="macOS build and test status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-276763" alt="MIT license"></a>
</p>
<p align="center">
  <a href="https://github.com/amaljithkuttamath/mac-cleanup/releases/tag/v0.2.0-rc.1">Download the prerelease</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="docs/cli.md">CLI &amp; API reference</a>
</p>

![Mac Cleanup Overview with Scan for Cleanup and the five categories it inspects](docs/images/overview.png)

## Clean up your Mac

1. **Scan from Overview.** See how much space is eligible for review across caches, logs, Xcode files, Mail downloads, Trash and device backups.
2. **Review the files.** **Clean All…** opens a review of eligible items. You can also select individual files or categories. The review shows which items can move to Trash and which require permanent removal.
3. **Confirm and check the result.** Cleanup rechecks files before acting and reports what it cleaned or skipped. Files moved to Trash continue to use disk space until Trash is emptied.

Space Explorer breaks a folder down by size. The direct edition also includes duplicate detection, application inspection and a menu bar companion for storage, CPU, memory, battery and network activity.

## Two editions

| | Direct download | Folder-scoped edition |
|---|---|---|
| File access | Maintenance tools use the access granted to your macOS account | Choose a folder in the macOS picker |
| Cleanup | Category scans, selected-file review, and recovery tools | Review the largest visible files and move a selection to Finder’s Trash |
| Menu bar | System monitors and shortcuts to tools | Available disk space and a shortcut to the main window |
| Availability | Apple Silicon prerelease with the Rust CLI bundled | Xcode project for Apple Silicon and Intel |

The current direct ZIP is ad-hoc signed. Apple notarization is pending, so Gatekeeper may prevent the downloaded app from opening. Both editions target macOS 14 or later. The folder-scoped edition is available to build locally. [Release notes and checksum](https://github.com/amaljithkuttamath/mac-cleanup/releases/tag/v0.2.0-rc.1)

### A closer look

| Direct edition · Menu bar | Folder-scoped edition · File review |
|:---:|:---:|
| <img src="docs/images/menu-bar.png" width="295" alt="Menu bar popover showing available storage, CPU, memory, battery and network readings"> | <img src="docs/release/folder-cleanup.jpg" width="520" alt="Sample Downloads folder with five files ranked by size and one selected for review"> |

## Build from source

For the full app, use a Mac with Rust 1.94 or later, Xcode command-line tools with Swift 5.9 or later, and Python 3. Run the following in the repository root.

```sh
cargo fetch --locked
./scripts/build-app.sh
open "dist/Mac Cleanup.app"
```

For the folder-scoped app, open the project in Xcode, select the **Mac Cleanup** scheme, and run it on **My Mac**.

```sh
open app-store/MacCleanup.xcodeproj
```

## Use the CLI with an agent

The full app ships with `macctl`. A Cargo release build also puts it at `target/release/macctl`. These commands list the supported methods, inspect a schema, and read system details.

```sh
cargo build --release --locked -p macctl-cli
cli=./target/release/macctl
"$cli" capabilities
"$cli" schema --method storage.tree
printf '%s\n' '{"api_version":1,"request_id":"example","method":"system.info","params":{}}' |
  "$cli" --format json call --request -
```

API version 1 returns structured data, coverage, warnings and errors. For cleanup, an agent prepares a plan, inspects its exact targets, and applies it with the accepted digest and an idempotency key. [Commands, exit codes and worked examples](docs/cli.md)

## Development

The macOS workflow checks Rust formatting and Clippy, runs the Rust tests, packages the full Swift app, tests it against the bundled engine, and builds an archive of the folder-scoped app. The release guide also covers testing the real folder picker and menu bar on an unlocked Mac. [Workflow](.github/workflows/ci.yml) · [Release guide](docs/release/README.md) · [Verification report](docs/release/verification.md)
