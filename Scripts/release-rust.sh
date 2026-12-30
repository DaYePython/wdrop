#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:?usage: Scripts/release-rust.sh <version> <build-number> [revision]}"
build_number="${2:?usage: Scripts/release-rust.sh <version> <build-number> [revision]}"
revision="${3:-0}"
if [[ ! "$version" =~ ^[0-9]+[.][0-9]+[.][0-9]+$ || ! "$build_number" =~ ^[1-9][0-9]*$ || ! "$revision" =~ ^[0-9]+$ ]]; then
    echo 'Expected a release version, a positive build number and a numeric revision.' >&2
    exit 1
fi
cd "$repo_root"
rust_toolchain="${WDROP_RUST_TOOLCHAIN:-1.98.1}"
rust_cargo="$(rustup which cargo --toolchain "$rust_toolchain")"
export PATH="${rust_cargo%/*}:$PATH"
export RUSTUP_TOOLCHAIN="$rust_toolchain"
repository="${WDROP_UPDATE_REPOSITORY:-${GITHUB_REPOSITORY:?Set WDROP_UPDATE_REPOSITORY to owner/repo}}"
sign_release="${WDROP_SIGN_RELEASE:-false}"
if [[ "$sign_release" != true && "$sign_release" != false ]]; then
    echo 'WDROP_SIGN_RELEASE must be true or false.' >&2
    exit 1
fi

# Sparkle signing is independent from the optional Apple Developer ID signature.
feed="${WDROP_UPDATE_FEED_URL:-}"
public_key="${WDROP_UPDATE_PUBLIC_KEY:-}"
sign_args=(--force --sign -)
if [[ "$sign_release" == true ]]; then
    team="${APPLE_TEAM_ID:?Set APPLE_TEAM_ID to the Developer ID team}"
    feed="${feed:-${UPDATE_FEED_URL:?Set UPDATE_FEED_URL to the Sparkle appcast for this repository}}"
    public_key="${public_key:-${UPDATE_PUBLIC_KEY:?Set UPDATE_PUBLIC_KEY to the Sparkle Ed25519 public key}}"
    : "${WDROP_SPARKLE_FRAMEWORK:?Set WDROP_SPARKLE_FRAMEWORK to Sparkle.framework}"
    identity="$(security find-identity -v -p codesigning | awk -F'"' -v team="$team" '/Developer ID Application/ && index($2, "(" team ")") {print $2; exit}')"
    if [[ -z "$identity" ]]; then
        echo 'No Developer ID Application identity matches APPLE_TEAM_ID.' >&2
        exit 1
    fi
    sign_args=(--force --options runtime --timestamp --sign "$identity")
fi
if [[ -n "$feed" || -n "$public_key" ]]; then
    : "${WDROP_SPARKLE_FRAMEWORK:?Set WDROP_SPARKLE_FRAMEWORK to Sparkle.framework}"
    if [[ -z "$feed" || -z "$public_key" ]]; then
        echo 'WDROP_UPDATE_FEED_URL and WDROP_UPDATE_PUBLIC_KEY must be provided together.' >&2
        exit 1
    fi
fi

output="$repo_root/.build/release/$version"
work="$repo_root/.build/rust-release/$version"
dmg="$output/wdrop-$version.dmg"
rm -rf "$work/universal"
mkdir -p "$output" "$work"

for arch in arm64 x86_64; do
    WDROP_BUNDLE_ID=com.yepyeel.wdrop \
        WDROP_APP_NAME=wdrop \
        WDROP_APP_DATA_DIRECTORY=wdrop \
        WDROP_PRODUCT_VERSION="$version" \
        WDROP_BUILD_NUMBER="$build_number" \
        WDROP_BUILD_REVISION="$revision" \
        WDROP_TARGET_ARCH="$arch" \
        WDROP_UPDATE_REPOSITORY="$repository" \
        WDROP_UPDATE_FEED_URL="$feed" \
        WDROP_UPDATE_PUBLIC_KEY="$public_key" \
        WDROP_SIGN_IDENTITY=- \
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$work/cargo-target}" \
        Scripts/build-rust-app.sh "$work/$arch"
done

app="$work/universal/wdrop.app"
mkdir -p "${app%/*}"
ditto "$work/arm64/wdrop.app" "$app"

for executable in wdrop wdrop-mcp; do
    lipo -create \
        "$work/arm64/wdrop.app/Contents/MacOS/$executable" \
        "$work/x86_64/wdrop.app/Contents/MacOS/$executable" \
        -output "$app/Contents/MacOS/$executable"
done

if [[ -n "$feed" ]]; then
    plugin="Contents/PlugIns/WdropUpdates.bundle/Contents/MacOS/WdropUpdates"
    lipo -create "$work/arm64/wdrop.app/$plugin" "$work/x86_64/wdrop.app/$plugin" -output "$app/$plugin"

    framework_path="$app/Contents/Frameworks/Sparkle.framework"
    for component in "$framework_path"/Versions/Current/{XPCServices/*.xpc,Updater.app,Autoupdate} "$framework_path" "$app/Contents/PlugIns/WdropUpdates.bundle"; do
        codesign "${sign_args[@]}" "$component"
    done
fi
codesign "${sign_args[@]}" --identifier wdrop-mcp "$app/Contents/MacOS/wdrop-mcp"
codesign "${sign_args[@]}" "$app"
codesign --verify --deep --strict "$app"
Scripts/check-minimum-system.sh "$app" arm64 x86_64

Scripts/make-dmg.sh "$app" "$dmg"
if [[ "$sign_release" == true ]]; then
    codesign --force --timestamp --sign "$identity" "$dmg"
fi

if [[ "$sign_release" == true && "${SKIP_NOTARIZATION:-0}" != 1 ]]; then
    if [[ -n "${ASC_KEY_PATH:-}" ]]; then
        xcrun notarytool submit "$dmg" --key "$ASC_KEY_PATH" --key-id "${ASC_KEY_ID:?}" \
            --issuer "${ASC_ISSUER_ID:?}" --wait
    elif [[ -n "${NOTARY_PROFILE:-}" ]]; then
        xcrun notarytool submit "$dmg" --keychain-profile "$NOTARY_PROFILE" --wait
    elif [[ -n "${NOTARY_APPLE_ID:-}" && -n "${NOTARY_APP_PASSWORD:-}" ]]; then
        xcrun notarytool submit "$dmg" --apple-id "$NOTARY_APPLE_ID" \
            --password "$NOTARY_APP_PASSWORD" --team-id "$team" --wait
    else
        echo 'No Apple notarization credentials are configured.' >&2
        exit 1
    fi
    xcrun stapler staple "$dmg"
fi
plugin_python="${WDROP_PPOCR_PYTHON:-python3.11}"
plugin_arch=arm64
plugin_environment="$work/ppocrv6-$plugin_arch"
    arch "-$plugin_arch" "$plugin_python" -m venv "$plugin_environment"
    arch "-$plugin_arch" "$plugin_environment/bin/python" -m pip install \
        --disable-pip-version-check -r Scripts/requirements-ppocrv6.txt
    plugin_args=(--version "$version" --output-dir "$output")
    if [[ "$sign_release" == true ]]; then
        plugin_args+=(--sign-identity "$identity")
    fi
    arch "-$plugin_arch" "$plugin_environment/bin/python" \
        Scripts/build-ppocrv6-plugin.py "${plugin_args[@]}"

echo "Built $dmg"
