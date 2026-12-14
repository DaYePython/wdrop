#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
work="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-updates.XXXXXX")"
trap 'rm -rf "$work"' EXIT
native=rust-app/native/updates
xcrun swiftc -swift-version 6 -parse-as-library "$native/UpdateHandoff.swift" "$native/tests/Handoff.swift" -o "$work/handoff"
"$work/handoff"
app="$work/Fixture.app"
mkdir -p "$app/Contents/MacOS"
plist="$app/Contents/Info.plist"
plutil -create xml1 "$plist"
plutil -insert CFBundleIdentifier -string "com.yepyeel.wdrop.test.$(uuidgen)" "$plist"
plutil -insert CFBundleExecutable -string Fixture "$plist"
plutil -insert CFBundleName -string Fixture "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleVersion -string 1 "$plist"
plutil -insert CFBundleShortVersionString -string 1.0 "$plist"
export WDROP_UPDATE_FEED_URL='' WDROP_UPDATE_PUBLIC_KEY='' WDROP_SIGN_IDENTITY=-
"$native/embed.sh" "$app"
if plutil -extract SUFeedURL raw "$plist" >/dev/null 2>&1 || [[ -d "$app/Contents/PlugIns" ]]; then
    echo 'Development build unexpectedly enables updates' >&2
    exit 1
fi
export WDROP_UPDATE_FEED_URL=https://example.invalid/feed.xml
if "$native/embed.sh" "$app" 2>/dev/null; then
    echo 'Feed without a public key was accepted' >&2
    exit 1
fi
echo 'PASS unconfigured development bundle and missing key rejection'

if [[ -z "${WDROP_SPARKLE_FRAMEWORK:-}" ]]; then
    echo 'SKIP native Sparkle fixture (set WDROP_SPARKLE_FRAMEWORK to run it)'
    exit 0
fi
# Reuse the same Rust platform implementation and locked dependencies as the application.
mkdir -p "$work/src"
cp "$native/tests/fixture.rs" "$work/src/main.rs"
cp Cargo.lock "$work/"
cat > "$work/Cargo.toml" <<EOF
[package]
name = "wdrop-update-fixture"
version = "0.1.0"
edition = "2024"
[dependencies]
wdrop-persistence = { path = "$PWD/rust-app/crates/wdrop-persistence" }
wdrop-platform-macos = { path = "$PWD/rust-app/crates/wdrop-platform-macos", features = ["native-smoke"] }
objc2 = "0.6.5"
objc2-app-kit = "0.3.2"
objc2-foundation = "0.3.2"
dispatch2 = "0.3.1"
block2 = "0.6.2"
EOF
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --offline --quiet --manifest-path "$work/Cargo.toml"
cp "$CARGO_TARGET_DIR/debug/wdrop-update-fixture" "$app/Contents/MacOS/Fixture"
python3 "$native/tests/appcast.py" "$work"
