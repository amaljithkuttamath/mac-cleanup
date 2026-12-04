# Mac Cleanup

Storage & System Monitor for macOS, powered by the `macctl` CLI.

A standalone Rust Mac maintenance engine with an agent-friendly CLI and a working native SwiftUI/AppKit development app. The desktop client calls the bundled CLI through versioned API-1 JSON, without a shell or PATH lookup.

Version 0.2 implements inspection and guarded execution across storage, cleanup, developer caches, apps, duplicates, Trash, startup, processes, privacy, security, diagnostics, and automation. This is a development release, ad-hoc signed locally, not Developer ID signed or notarized for consumer distribution. Provider limitations are explicit; see [release verification](docs/release/verification.md).

For the full direct download and folder-scoped App Store edition, see the [release guide](docs/release/README.md).

## Build and discover

Rust 1.94+, macOS, and Apple command-line developer tools:

```sh
cargo build --release --locked
./target/release/macctl version
./target/release/macctl capabilities
./target/release/macctl schema --method plan.create
./target/release/macctl schema --method action.apps.update
```

`dist/macctl` contains the locally built development binary when provided. Run as your ordinary user, without `sudo`. This release has been exercised on Apple Silicon; other architectures and a minimum macOS version are not certified.

## Inspect, select, plan, apply

```sh
macctl system info
macctl overview --max-age 60s
macctl scan --root "$HOME/Downloads" --budget 10s
macctl scans list --limit 20
macctl candidates list --scan s_RETURNED_ID --min-bytes 104857600
macctl plan create --scan s_RETURNED_ID --select c_SELECTED_ID --mode trash
macctl plan inspect p_RETURNED_ID
macctl plan validate p_RETURNED_ID
macctl plan apply p_RETURNED_ID --accept-digest sha256:RETURNED_DIGEST --idempotency-key UNIQUE_KEY
macctl operations inspect op_RETURNED_ID
macctl operations undo-plan op_RETURNED_ID
```

The final command creates a new recovery plan; review and apply its new digest. Irreversible deletion and snapshot removal additionally require `--allow-irreversible`. Directory selections without a supported activity guard require an explicit `acknowledge_activity_unknown` option. Generic file selection does not claim that a file is disposable or unused.

Plans freeze exact identities and directory manifests, expire after 30 minutes, and bind host/user, preconditions, and policy versions. Whole-plan preflight runs before mutation; each action checks again immediately before execution. New directory children are never silently added to deletion. Native Trash destinations, action receipts, failures, and uncertain outcomes are journaled. Repeated idempotency keys return the existing operation; retries and undo require new plans. Concurrent same-user writers can still race; this is not a filesystem transaction.

## Domain commands

| Domain | Examples | Execution support |
|---|---|---|
| Storage | `storage volumes`, `storage large --root PATH`, `storage old --root PATH`, `storage cloud`, `storage snapshots --volume /` | Exact selected files, supported iCloud eviction, exact APFS snapshot UUID deletion |
| Cleanup/developer | `cleanup categories`, `cleanup candidates`, `developer inventory`, `scan --modules cleanup,developer` | Known cache cleanup with ownership/activity evidence; explicit file review for uncertain data |
| Applications/updates | `apps list`, `apps inspect /Applications/Example.app`, `updates check` | Uninstall/reset by explicit components, evidence-backed leftovers, staged signed app replacement |
| Duplicates | `duplicates scan --root PATH`, `duplicates groups RESULT_ID` | Exact hashes plus byte comparison, explicit keeper; hardlinks counted once |
| Trash/recovery | `trash list`, `trash inspect ENTRY_ID`, `trash restore ENTRY_ID`, `trash purge ENTRY_ID` | Selected restore/purge plans, operation reconciliation/retry/undo |
| Startup/processes | `startup list`, `performance sample`, `processes list` | Owned user LaunchAgent enable/disable/remove; identity-bound graceful process termination |
| Privacy/security | `privacy inventory`, `security posture`, `security scan --root PATH` | Supported browser stores; optional ClamAV detection/quarantine and reviewed restore |
| Maintenance/diagnostics | `maintenance tasks`, `diagnostics collect`, `diagnostics inspect RESULT_ID` | Enumerated DNS cache refresh; selected redacted local diagnostic results |
| Automation | `policies list`, `schedules list`, `jobs list` | Versioned bounded policies, timezone schedules, durable workers/cancellation/events |

Domain commands accept `--params '{...}'` or `--request parameters.json`. Mutating domain shortcuts such as `apps uninstall /Applications/Example.app` **create plans**. Use `schema` for exact options. `security restore OPERATION_ID` is a shortcut for an operation undo plan.

`scan --modules all` discovers known cleanup/developer locations without an implicit whole-home traversal. With `--root`, it also performs metadata storage scanning within that root. Content hashing, security scanning, and updates remain explicit operations. Scans are bounded by time/entries; incomplete coverage is persisted and reported. Incomplete scans cannot authorize cleanup plans. Candidate filters include category, risk, minimum bytes, and automatic eligibility; pagination cursors bind to the scan and filters.

## Agent protocol and jobs

```sh
printf '%s\n' '{"api_version":1,"request_id":"run-42","method":"system.info","params":{}}' | macctl call --request -
macctl scan --root "$HOME/Downloads" --background
macctl jobs inspect j_RETURNED_ID
macctl jobs events j_RETURNED_ID --after 0
macctl jobs cancel j_RETURNED_ID
```

JSON is default when piped. `--format ndjson` emits request, scan, and action events followed by one terminal result. Durable job lifecycle replay uses `jobs events`; detailed action recovery stays in operation records. `--fields id,digest` projects top-level **data** fields while retaining the response envelope. `--timeout 30s` is cooperative: scans and execution stop at safe boundaries; a native provider call may finish after the deadline. `--offline` is preserved in detached jobs and schedules. `--no-input` is accepted; the CLI never prompts for plan acceptance.

Requests reject unknown fields and are capped at 1 MiB. API version 1 is independent of binary version. Responses contain `status`, `data`, `meta`, `warnings`, and `error`; partial coverage is explicit. Paths support lossless base64 bytes. Unknown measurements are null. Errors have stable codes; human text is not needed for control flow.

| Exit | Meaning |
|---|---|
| 0 | Success |
| 1 | Internal failure |
| 2 | Invalid input or missing resource |
| 3 | Partial result/operation |
| 4 | Permission or unsafe state |
| 5 | Stale plan or resource |
| 6 | Conflict/busy |
| 7 | Unsupported capability/API or missing supported host integration |
| 8 | I/O/execution failure |
| 130 | Cancelled before work |

### Cleanup

Send `{"api_version":1,"method":"cleanup.inspect","params":{}}` for a read-only scan of caches and logs, Xcode files, local Mail downloads, device backups and Trash. Use `jobs.start` to run it in the background. Both the result and its groups distinguish measured allocated bytes from bytes in items available for review. Check each group's coverage and issues before interpreting an empty result.

Each selectable row names its action. Prepare the exact paths with `plan.create`. Reviewed `cleanup.trash` moves eligible files to Trash. `cleanup.purge` permanently removes selected items already in Trash and requires irreversible confirmation at apply. The native app starts with an empty selection. Clean All opens one review of every eligible listed item across categories. Clean Selected uses the current selection, which persists when browsing categories or filtering. The review identifies moves to Trash and permanent removals, and requires separate acceptance of permanent removal.

### Folder measurements

`storage.tree` defaults to a bounded preview for agents. Request `{"path":"/absolute/folder","mode":"full","limit":1000}` to walk the entire accessible tree. `limit` controls returned rows. Full mode rejects `max_entries` and `budget_ms`. Run it through `jobs.start` for live `visited_entries` in `jobs.inspect` and cooperative cancellation via `jobs.cancel`.

Check `traversal_finished` before interpreting a folder distribution. A preview stopped by an entry or time limit returns `false` and a `stop_reason`. After the walk finishes, `coverage` can still be `partial` because of read errors. `error_count` counts all issues and `errors` contains up to 256 examples. The result reports allocated file blocks and logical file lengths separately, skips symlinks and other volumes, and counts hard links once. `omitted_allocated_bytes` includes measured children beyond the row limit.

## Policies and schedules

A policy is explicit delegated authority bounded by roots, categories, action kinds, risk, item count, and bytes. No unrestricted cleanup preset exists. Policy runs persist the same plans and operations as manual execution; later failures retain completed operation IDs. Policy versions are checked again at apply, including derived retry plans.

```json
{
  "policy": {
    "name": "Reviewed npm cache",
    "roots": ["/Users/you/.npm/_cacache"],
    "categories": ["developer.npm.cache"],
    "action_kinds": ["files.trash"],
    "max_items": 100,
    "max_bytes": 1073741824,
    "allowed_risks": ["low"],
    "modules": ["developer"]
  }
}
```

Save the example with your real canonical root, then use `policies create --request policy.json`. `policies run POLICY_ID` scans, plans, and applies only eligible candidates. Active or unknown writers are excluded. Schedules pin a policy/version and accept either an interval or local `daily_at` with an IANA timezone. Overlapping execution is excluded; missed occurrences coalesce. `schedules install` explicitly installs a user LaunchAgent. Keep the binary at a stable path before installing it.

## State and engine integration

State defaults to `~/Library/Application Support/macctl`; `--state-dir PATH` overrides it. Private SQLite stores hold scans, frozen plans, operations, policies, schedules, and jobs. Inspection history can be deleted by exact selection with `history prune --params '{"scan_ids":["s_ID"]}'`; execution, policy, quarantine, and recovery records are preserved. No automatic history retention or FSEvents watcher is installed. Cached results never replace mutation preflight.

```rust
use macctl_core::Request;
use macctl_engine::{CancellationToken, Engine};

let cancel = CancellationToken::default();
let engine = Engine::new(state_dir)
    .with_cancellation(cancel.clone())
    .with_event_sink(|event| { /* forward to your UI */ });
let response = engine.execute(Request {
    api_version: 1,
    request_id: Some("ui-42".into()),
    method: "system.info".into(),
    params: serde_json::json!({}),
});
```

Run blocking engine work off the UI thread. Embedded hosts default to no CLI worker protocol: queue jobs with `detach:false` and call `jobs.work` from a host worker. Only an executable implementing macctl's worker arguments should enable `with_worker_protocol(true)`. This prevents an embedded app from accidentally relaunching itself with CLI arguments. The current desktop app instead invokes its bundled CLI helper, which implements that worker protocol and launches durable CLI workers.

The workspace separates protocol (`core`), service composition (`engine`), metadata (`macos`), persistence (`store`), guarded mutations (`executor`), resource adapters (`providers`, `native-storage`), automation, and CLI presentation. There is no HTTP daemon, arbitrary shell endpoint, telemetry, or privilege escalation.

## Native development app

Build and open the native app from the repository root, with Rust dependencies already cached for the offline build and Swift 5.9+ available:

```sh
./scripts/build-app.sh
open "dist/Mac Cleanup.app"
```

The script builds Rust and Swift, bundles the engine at `Contents/Helpers/macctl`, and applies and verifies an ad-hoc signature by default. An explicit `MACCTL_SIGNING_IDENTITY` enables Developer ID signing; the separate notarization script requires an existing Keychain profile and uploads the app to Apple. See [integration setup](docs/integration-setup.md). It does not install the app, change OS permissions, or install schedules. The app targets macOS 14+ and has been exercised on the current Apple Silicon development Mac; Intel and macOS 14 runtime acceptance remain open.

Overview provides three primary workflows and six category shortcuts. All Tools exposes 44 searchable entries; native tables, file pickers, review sheets, Activity, Settings and a menu bar companion connect to real engine observations and durable jobs. Available disk capacity comes from Foundation. Appearance supports System, Light and Dark. Some specialized tools still expose structured details and provider limits; this is a working development app, not a finished consumer release.

The local parity extension adds conservative embedded-Sparkle feed checks and guarded ZIP update staging, limited Safari cleanup and date-range browser visit inspection, available SMART/thermal observations, and Guided Care with per-module outcomes, a bounded interactive Space Map, five-second native monitors, specialized cleanup/project/orphan/volume-Trash inspections, Vision similar-image groups with explicit keepers, browser process observations and Screen Cleaning. Integration settings save public setup metadata only; OAuth authorization and cloud/email adapters are not implemented. This is still **not full CleanMyMac parity**; see [integration availability](docs/integration-setup.md) and [release verification](docs/release/verification.md).

See the [native app build notes](app/README.md) and [folder-scoped edition screenshot](docs/release/folder-cleanup.jpg).

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

Tests use disposable files/databases and test-owned processes. macOS process inspection must be available; restricted tool sandboxes may correctly deny those tests. Native Trash, browser cleanup, signed vendor updates, launchd mutation, cloud eviction, and real snapshot deletion are not exercised on user data by the default suite. See the [release verification](docs/release/verification.md) before distributing the app.
