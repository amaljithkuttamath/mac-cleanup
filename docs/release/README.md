# Mac Cleanup release

The direct edition includes the Rust CLI, whole-Mac maintenance tools and their existing permission checks. The Mac App Store edition is a separate native target that runs within App Sandbox and scans folders selected in the system picker. Its menu bar shows available disk space. The editions have distinct bundle IDs and state.

## Publish a tag to GitHub

Push a tag on the commit you want to release. For example, after checking out that commit:

```sh
git tag v0.2.0-rc.2
git push origin v0.2.0-rc.2
```

GitHub Actions runs the macOS build and tests, packages the tested direct app with its bundled CLI, then checks the signature and CLI version again after extracting the ZIP. The release job attaches the architecture-specific ZIP and `SHA256SUMS` to the matching GitHub Release. Verify the download by running `shasum -a 256 -c SHA256SUMS` in the directory containing both files.

Use a plain version tag such as `v0.2.0` for a stable release. Other tags, including `v0.2.0-rc.2`, create prereleases. A version tag must match the app’s base version in `Cargo.toml`. Builds use ad-hoc signing until Apple distribution credentials are configured. Push tags from your Git client so GitHub emits the push event.

The workflow stages a new release as a draft and publishes it after upload. An existing release keeps its title, notes, and published assets. Retry an interrupted upload with **Re-run failed jobs** to reuse the same ZIP. A matching uploaded pair is verified and preserved.

## Direct download

On the target Mac architecture, run:

```sh
cargo fetch --locked
export MACCTL_OUTPUT_DIR="$PWD/dist/direct"
./scripts/build-app.sh
codesign --verify --deep --strict "$MACCTL_OUTPUT_DIR/Mac Cleanup.app"
"$MACCTL_OUTPUT_DIR/Mac Cleanup.app/Contents/Helpers/macctl" version
```

For public distribution, set the installed Developer ID Application identity in `MACCTL_SIGNING_IDENTITY`, rebuild in a fresh output directory, and then run `scripts/notarize-app.sh` with the same `MACCTL_OUTPUT_DIR` and an authenticated `MACCTL_NOTARY_PROFILE`. Use the ZIP produced **after** stapling and Gatekeeper assessment. Verify the downloaded ZIP and launch it on a clean Mac. The local candidate is Apple Silicon. The direct packaging script builds for the host architecture. [Signing and notarization setup](../integration-setup.md)

## Mac App Store

Open `app-store/MacCleanup.xcodeproj` in Xcode and select the **Mac Cleanup** scheme. The project is checked in. XcodeGen is only needed to regenerate the project after editing `project.yml`.

1. Set the signing team on the MacCleanup target and register its unique identifier. The project uses `dev.macctl.desktop.store`. Select the release version and increment the build number for each upload.
2. Run `./scripts/test-store.sh` in an unlocked macOS session to test the real folder picker, review, cancellation and Trash operation with generated files. The folder-scoped app requires only App Sandbox and user-selected read/write access.
   To test menu bar behavior in either packaged edition, run `swift scripts/test-menu.swift "/absolute/path/to/Mac Cleanup.app"` in an unlocked session with Accessibility enabled for the test runner. This opens a separate test instance, closes its window, presses the actual status item and reopens the window.
3. Use Product → Archive, then Distribute App → App Store Connect. Validate the distribution-signed archive, upload it, and verify it through TestFlight. The local ad-hoc archive is for inspection and testing.
4. Create the macOS listing with the verified scope in [the listing draft](store-listing.md). Publish the [support](support.md) and [privacy](privacy.md) content at public URLs, add a monitored support contact, complete the age rating, pricing and release settings, and attach a current screenshot from the Store edition.
5. Submit the tested build and review notes. Confirm the public product name and App Store Connect availability first. Apple’s guidance for a name containing “Mac” calls for a distinctive additional word. “Cleanup” describes this utility’s function. [Apple trademark guidelines](https://www.apple.com/legal/intellectual-property/guidelinesfor3rdparties.html)

Local release checks run without uploading or publishing.

[GitHub Actions](../../.github/workflows/ci.yml) runs the Rust checks, builds and tests the direct app with its bundled CLI, and tests and archives the folder-scoped edition.
