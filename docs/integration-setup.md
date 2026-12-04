# Integration setup

The current development build works locally without Apple distribution credentials or OAuth accounts. Setup support does not establish full CleanMyMac parity. Local monitors, storage inspection, Guided Care and fixture-tested reviewed actions do not require a connected cloud account.

## Local build

With Rust 1.94+, Swift 5.9+, Apple command-line tools and cached Rust dependencies:

```sh
./scripts/build-app.sh
open "dist/Mac Cleanup.app"
codesign --verify --deep --strict "dist/Mac Cleanup.app"
```

This defaults to ad-hoc signing and does not install the app, grant privacy access or install a service. It is the locally tested path. The bundle targets macOS 14+; runtime acceptance is limited to the current Apple Silicon host.

## Developer ID and notarization

Use Apple's [notarizing macOS software before distribution](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution) instructions to obtain a Developer ID Application certificate with its private key and prepare an authenticated `notarytool` Keychain profile. Keep credentials in Keychain; never put passwords, private keys, tokens or certificates with private keys in this repository or its configuration records.

Once an actual identity is installed, inspect available signing identities and build explicitly:

```sh
security find-identity -v -p codesigning
MACCTL_SIGNING_IDENTITY='Developer ID Application: Your Name (TEAMID)' ./scripts/build-app.sh
codesign --verify --deep --strict "dist/Mac Cleanup.app"
```

Replace the example with the exact installed identity. `build-app.sh` requires the `Developer ID Application:` identity form, signs the bundled helper and app with hardened runtime and timestamps, and verifies the result. It does not create or install an identity.

After preparing an existing Keychain profile through Apple's documented process, invoke the separate release operation:

```sh
MACCTL_NOTARY_PROFILE='your-existing-keychain-profile' ./scripts/notarize-app.sh
```

**This command uploads the built application archive to Apple's notary service.** It checks Developer ID signatures and hardened runtime on the app/helper, waits for acceptance, staples and validates the ticket, runs a Gatekeeper assessment and creates `dist/notary.XXXXXX/macctl-notarized.zip`. The submission result is kept beside the artifact as `result.plist`. A nonaccepted submission stops the script; inspect its submission ID and Apple's notary log before retrying.

No signing identity or notary profile was supplied for this milestone. Shell syntax and missing-profile failure were tested; Developer ID signing, submission, stapling, Gatekeeper distribution acceptance and download-to-first-launch remain untested. The script is not an installer or automatic release updater.

## OAuth configuration preparation

`integrations.status` exposes setup requirements. `integrations.configure` accepts only public application metadata for `google`, `microsoft` or `dropbox`. It does not accept the `release` provider. Release setup is reported separately with the scripts and environment variables above.

Inspect the exact schemas before saving metadata:

```sh
./target/release/macctl schema --method integrations.status
./target/release/macctl schema --method integrations.configure
printf '%s\n' '{"api_version":1,"request_id":"setup-status","method":"integrations.status","params":{}}' | ./target/release/macctl call --request -
```

If you have registered a public client application, a configuration request has this form:

```json
{
  "api_version": 1,
  "request_id": "prepare-google",
  "method": "integrations.configure",
  "params": {
    "provider": "google",
    "public_client_id": "YOUR_PUBLIC_CLIENT_ID",
    "redirect_uri": "http://127.0.0.1:4545/callback"
  }
}
```

The callback above is an example only: no callback listener or authorization flow is implemented. Save a request with your actual public metadata and pass it to `macctl call --request FILE.json` only if you want that setup record stored. Public client IDs accept 1–512 ASCII letters, digits, dots, underscores or hyphens. Optional callback metadata accepts HTTPS or loopback URLs without credentials, queries or fragments. The API rejects unknown fields, including `client_secret`.

Records live in macctl's current-user state store and remain `connected:false` with `availability:setup_only`. **OAuth authorization, token exchange/storage, account discovery and Gmail/Google Drive/OneDrive/Dropbox adapters are not implemented.** Configuring an ID cannot enable cloud cleanup, email cleanup or unsubscribe. Future tokens must use macOS Keychain; no secrets belong in these public metadata fields. Do not register or authorize accounts merely to test this development surface.

## Optional malware scanner

Current malware scanning can use an already installed supported ClamAV executable. `integrations.status` reports the recognized scanner path or a missing dependency. Installation and definition updates remain the operator's responsibility. `security.definitions` adds read-only local engine/database metadata and manual FreshClam guidance. It does not verify remote freshness or signature integrity, run an update or scan for malware. The current host reports `dependency_missing`. The app does not install a scanner, manage a maintained definition service or provide real-time protection. macOS security posture observations are separate from malware findings.

## System access and remaining adapters

Current-user filesystem access and macOS privacy controls remain authoritative. Permission errors are coverage limits, not proof that a folder is clean. The app does not grant TCC permissions or control all modern login/background items; supported mutations remain limited to owned user LaunchAgents. Browser resource inspection reports processes, not tabs. Safari clearing now covers guarded Default History and WebKit cache only. Date-range browser inspection counts visits from private copied SQLite snapshots; date-range deletion, Safari cookies/named profiles, full Mail stores/Mail Trash, privileged junk and connected account cleanup remain unsupported. BTM inventory reports `permission_required` for normal users without opening an administrator prompt. Available SMART and thermal-pressure observations do not certify all disk/device health.

## Explicit vendor update checks and staging

`updates.available` discovers an installed app's embedded Sparkle feed; online checks require explicit `online:true` and are unavailable in offline mode. `updates.stage` explicitly downloads and writes staging files; it does not install the app. Review each method's schema before use:

```sh
./target/release/macctl schema --method updates.available
./target/release/macctl schema --method updates.stage
```

Public feed checks require no Apple signing or OAuth credentials. These commands expose the current local observations and update scope:

```sh
macctl disk health
macctl security definitions
macctl startup inventory
macctl updates available --path /Applications/Example.app
macctl updates available --params '{"path":"/Applications/Example.app","online":true}'
```

Replace the example app with an installed app. The first `updates available` command reads embedded feed metadata without network access by default; the second explicitly permits a public feed request. Inspect `updates.stage`'s schema before an explicit download/staging request:

```sh
macctl updates stage --params '{"path":"/Applications/Example.app","online":true}'
```

The stage command writes downloaded/staged files for a supported newer update; it does not install one. A later frozen plan and accepted digest authorize installation.

The supported path is public HTTPS, default-channel numeric build versions and bounded ZIP archives. Staging enforces archive constraints, verifies the app signature, records native download quarantine and binds guarded installation to the staged manifest and existing frozen review. Symlink-containing archives, ZIP64, DMG/PKG installers, signed feeds and feeds requiring pre-extraction EdDSA verification are unsupported. Do not bypass those refusals by treating a downloaded file as trusted.

Fifteen updater tests cover fixtures, including quarantine and replacement guards. A read-only online iMazing feed check reported no newer update, so it did not download or install a vendor archive. Feed/ZIP validation, native quarantine persistence, frozen-manifest protection and atomic-swap preservation are fixture-tested; a successful end-to-end remote staging/install/recovery path remains unverified. This path is separate from notarizing macctl itself and does not implement an automatic macctl release updater.
