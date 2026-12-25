#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:?用法: Scripts/build-rust-agent.sh <应用目录或 macOS .app>}"
bundle_id="${WDROP_BUNDLE_ID:-com.yepyeel.wdrop.rust.dev}"
data_directory="${WDROP_APP_DATA_DIRECTORY:-wdrop-rust-dev}"
export WDROP_APP_DATA_DIRECTORY="$data_directory"
if [[ "$(uname -s)" == Darwin && -n "${WDROP_TARGET_ARCH:-}" ]]; then
    rust_arch="$WDROP_TARGET_ARCH"
    if [[ "$rust_arch" == arm64 ]]; then rust_arch=aarch64; fi
    rust_target="$rust_arch-apple-darwin"
    CARGO_BUILD_TARGET="$rust_target"
    export CARGO_BUILD_TARGET
fi
target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
target_dir="${target_dir}${CARGO_BUILD_TARGET:+/$CARGO_BUILD_TARGET}/release"
helper=wdrop-mcp
case "$(uname -s)" in
    Darwin) export MACOSX_DEPLOYMENT_TARGET=14.0 ;;
    MINGW*|MSYS*|CYGWIN*) helper=wdrop-mcp.exe ;;
esac

if [[ "$(uname -s)" != Darwin ]]; then
    cargo build --manifest-path "$repo_root/Cargo.toml" --locked --release -p wdrop-mcp
    mkdir -p "$app"
    install -m 755 "$target_dir/$helper" "$app/$helper"
    exit 0
fi

plist="$app/Contents/Info.plist"
if [[ "$(plutil -extract CFBundleIdentifier raw "$plist")" != "$bundle_id" ]]; then
    echo "Expected Rust bundle $bundle_id." >&2
    exit 1
fi

cargo build --manifest-path "$repo_root/Cargo.toml" --locked --release -p wdrop-mcp
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$target_dir/$helper" "$app/Contents/MacOS/$helper"

if plutil -extract WdropDataDirectory raw "$plist" >/dev/null 2>&1; then
    plutil -replace WdropDataDirectory -string "$data_directory" "$plist"
else
    plutil -insert WdropDataDirectory -string "$data_directory" "$plist"
fi
xcrun xcstringstool compile "$repo_root/wdrop/Localizable.xcstrings" --output-directory "$app/Contents/Resources"
