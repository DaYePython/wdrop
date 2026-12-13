#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
output_root="${1:-$repo_root/.build/rust}"
app="$output_root/wdrop-dev.app"

mkdir -p "$output_root"
output_root="$(cd "$output_root" && pwd)"
app="$output_root/wdrop-dev.app"

cd "$repo_root"
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release -p wdrop

rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$repo_root/target/release/wdrop" "$app/Contents/MacOS/wdrop"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleExecutable</key>
	<string>wdrop</string>
	<key>CFBundleIdentifier</key>
	<string>com.yepyeel.wdrop.rust.dev</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>wdrop-dev</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>1.0.0</string>
	<key>CFBundleVersion</key>
	<string>1</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$app"
echo "Built $app"
