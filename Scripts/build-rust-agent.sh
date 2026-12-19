#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:?用法: Scripts/build-rust-agent.sh <应用目录或 macOS .app>}"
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
if [[ "$(plutil -extract CFBundleIdentifier raw "$plist")" != com.yepyeel.wdrop.rust.dev ]]; then
    echo 'Expected the Rust development bundle.' >&2
    exit 1
fi

cargo build --manifest-path "$repo_root/Cargo.toml" --locked --release -p wdrop-mcp
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$target_dir/$helper" "$app/Contents/MacOS/$helper"

if plutil -extract WdropDataDirectory raw "$plist" >/dev/null 2>&1; then
    plutil -replace WdropDataDirectory -string wdrop-rust-dev "$plist"
else
    plutil -insert WdropDataDirectory -string wdrop-rust-dev "$plist"
fi
xcrun xcstringstool compile "$repo_root/wdrop/Localizable.xcstrings" --output-directory "$app/Contents/Resources"
