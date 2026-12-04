# Release candidate verification

Version 0.2.0, build 1. Tested December 2, 2026, on an Apple Silicon Mac with Xcode 26.5 and Rust 1.94.0.

| Check | Result |
| --- | --- |
| Rust formatting and workspace Clippy with warnings as errors | Passed |
| Locked Rust workspace tests | 169 passed. Ran serially because executor tests share the per-user mutation lock. |
| Additional host checks | All 3 passed, covering native Trash preflight, read-only APFS snapshot inventory, and live monitors. |
| Direct app tests | 20 Swift tests passed against the newly built Rust engine, including reviewed cleanup, skipped changed files, background progress and recovery. |
| Direct ZIP | Verified SHA-256 and strict nested code signatures after extraction. The packaged arm64 CLI returned version 0.2.0. |
| Store build | Universal arm64 and x86_64 Xcode archive. Verified the privacy manifest and signed sandbox and user-selected read/write entitlements. |
| Store tests | Ranked file sizes, package and link exclusion, stale and out-of-scope refusal, and moving a disposable file to Trash. Native UI exercised the system folder picker, selection, review, cancel and confirmed Trash. |
| Menu bar | Closed the main window in each packaged edition, pressed its real status item and reopened the main window from the popover. |

Both candidates use local ad-hoc signatures. Distribution signing, notarization, Gatekeeper validation of a downloaded notarized copy, App Store Connect validation, and TestFlight require a developer account. Runtime coverage on an Intel Mac and on the minimum supported macOS 14 release is outstanding.
