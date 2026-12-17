#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked -p wdrop-platform-macos --features native-smoke --example native_status
fixture=$(mktemp -d "${TMPDIR:-/tmp}/wdrop-login.XXXXXXXX")
trap 'rm -rf "$fixture"' EXIT
app="$fixture/wdrop-login-test.app"
mkdir -p "$app/Contents/MacOS"
plist="$app/Contents/Info.plist"
plutil -create xml1 "$plist"
plutil -insert CFBundleIdentifier -string "com.yepyeel.wdrop.test.login.$(uuidgen)" "$plist"
plutil -insert CFBundleExecutable -string LoginFixture "$plist"
plutil -insert CFBundleName -string wdrop-login-test "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleVersion -string 1 "$plist"
plutil -insert LSUIElement -bool YES "$plist"
cp "${CARGO_TARGET_DIR:-target}/debug/examples/native_status" "$app/Contents/MacOS/LoginFixture"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
"$app/Contents/MacOS/LoginFixture" --login-item
