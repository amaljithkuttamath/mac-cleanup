#!/bin/bash
# Run from the checked-out tag, after downloading the verified build artifact.
set -euo pipefail
tag=${GITHUB_REF_NAME:?missing release tag}
repository=${GITHUB_REPOSITORY:?missing repository}
assets="$PWD/dist/release"
zips=("$assets"/Mac-Cleanup-*.zip)
[[ ${#zips[@]} == 1 && -f "${zips[0]}" ]]
zip=${zips[0]##*/}
expected=$(cd "$assets" && sha256sum "$zip")
[[ "$(cat "$assets/SHA256SUMS")" == "$expected" ]] || { echo "Checksum does not match $zip" >&2; exit 1; }
arch=${zip%.zip}
arch=${arch##*-}
version=${zip#Mac-Cleanup-}
version=${version%-"$arch".zip}

# A versioned release must identify the software that was actually built.
if [[ "$tag" =~ ^v?([0-9]+\.[0-9]+\.[0-9]+)([-+].*)?$ ]] && [[ "${BASH_REMATCH[1]}" != "${version%%[-+]*}" ]]; then
    echo "Release tag $tag does not match app version $version." >&2
    exit 1
fi

# Guard against a tag being deleted or moved while the build was queued.
git fetch --quiet --no-tags --depth=1 origin "refs/tags/$tag"
[[ "$(git rev-parse 'FETCH_HEAD^{commit}')" == "$(git rev-parse 'HEAD^{commit}')" ]] || {
    echo "The remote tag no longer points to the tested commit." >&2
    exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if ! gh release view "$tag" -R "$repository" --json assets,isDraft > "$work/release.json"; then
    flags=()
    if [[ ! "$tag" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ ]]; then flags+=(--prerelease); fi
    cat > "$work/notes.md" <<EOF
Mac Cleanup $version for macOS 14 or later ($arch). The direct-download app includes the Rust CLI and menu bar monitors.

This build is ad-hoc signed. Apple notarization is pending, so Gatekeeper may prevent the downloaded app from opening.

Download the ZIP and SHA256SUMS into the same directory, then run \`shasum -a 256 -c SHA256SUMS\`.
EOF
    gh release create "$tag" -R "$repository" --verify-tag --draft "${flags[@]}" \
        --title "Mac Cleanup $tag" --notes-file "$work/notes.md"
    gh release view "$tag" -R "$repository" --json assets,isDraft > "$work/release.json"
fi

has_asset() { jq -e --arg name "$1" 'any(.assets[]; .name == $name)' "$work/release.json" >/dev/null; }
# A completed release keeps its original bytes even when a full rebuild has different timestamps.
if has_asset "$zip" && has_asset SHA256SUMS; then
    gh release download "$tag" -R "$repository" --dir "$work" --pattern "$zip" --pattern SHA256SUMS
    [[ "$(cat "$work/SHA256SUMS")" == "$(cd "$work" && sha256sum "$zip")" ]] || {
        echo "The existing release ZIP and checksum disagree." >&2
        exit 1
    }
else
    # Recover interrupted uploads by filling missing assets, preserving any existing asset.
    # Check both names before uploading, so an unrelated checksum cannot be paired with our ZIP.
    for name in "$zip" SHA256SUMS; do
        if has_asset "$name"; then
            gh release download "$tag" -R "$repository" --dir "$work" --pattern "$name"
            cmp "$work/$name" "$assets/$name"
        fi
    done
    for name in "$zip" SHA256SUMS; do
        if ! has_asset "$name"; then gh release upload "$tag" -R "$repository" "$assets/$name"; fi
    done
fi
if jq -e '.isDraft' "$work/release.json" >/dev/null; then
    gh release edit "$tag" -R "$repository" --draft=false
fi
