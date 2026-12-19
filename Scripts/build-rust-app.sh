#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
output_root="${1:-$repo_root/.build/rust}"

mkdir -p "$output_root"
output_root="$(cd "$output_root" && pwd)"

cd "$repo_root"
target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
target_dir="${target_dir}${CARGO_BUILD_TARGET:+/$CARGO_BUILD_TARGET}/release"
if [[ "$(uname -s)" != Darwin ]]; then
    binary=wdrop
    case "$(uname -s)" in
        MINGW*|MSYS*|CYGWIN*) binary=wdrop.exe ;;
    esac
    cargo build --locked --release -p wdrop
    bash Scripts/build-rust-agent.sh "$output_root"
    install -m 755 "$target_dir/$binary" "$output_root/$binary"
    echo "已构建 $output_root/$binary"
    exit 0
fi
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release -p wdrop

stage="$(mktemp -d "$output_root/.wdrop.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
app="$stage/wdrop-dev.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$target_dir/wdrop" "$app/Contents/MacOS/wdrop"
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
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIconName</key>
	<string>AppIcon</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>wdrop-dev</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>1.4.3</string>
	<key>CFBundleVersion</key>
	<string>1</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSServices</key>
	<array>
		<dict>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>Add to wdrop-dev Shelf</string>
			</dict>
			<key>NSMessage</key>
			<string>addToShelf</string>
			<key>NSPortName</key>
			<string>wdrop-dev</string>
			<key>NSRequiredContext</key>
			<dict>
				<key>NSApplicationIdentifier</key>
				<string>com.apple.finder</string>
			</dict>
			<key>NSSendFileTypes</key>
			<array>
				<string>public.item</string>
			</array>
		</dict>
		<dict>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>Pin to wdrop-dev Library</string>
			</dict>
			<key>NSMessage</key>
			<string>pinToLibrary</string>
			<key>NSPortName</key>
			<string>wdrop-dev</string>
			<key>NSRequiredContext</key>
			<dict>
				<key>NSApplicationIdentifier</key>
				<string>com.apple.finder</string>
			</dict>
			<key>NSSendFileTypes</key>
			<array>
				<string>public.item</string>
			</array>
		</dict>
	</array>
</dict>
</plist>
PLIST

# To enable Sparkle, set WDROP_UPDATE_FEED_URL, WDROP_UPDATE_PUBLIC_KEY and
# WDROP_SPARKLE_FRAMEWORK (the full path to Sparkle.framework, including headers).
rust-app/native/updates/embed.sh "$app"
Scripts/build-rust-agent.sh "$app"
xcrun xcstringstool compile --output-directory "$app/Contents/Resources" wdrop/ServicesMenu.xcstrings
# Use the Swift target's Icon Composer artwork, including the macOS mask and optical margins.
xcrun actool wdrop/AppIcon.icon --compile "$app/Contents/Resources" \
    --output-partial-info-plist "$stage/icon.plist" --app-icon AppIcon \
    --development-region en --target-device mac --minimum-deployment-target 14.0 \
    --platform macosx --bundle-identifier com.yepyeel.wdrop.rust.dev --output-format human-readable-text
identity="${WDROP_SIGN_IDENTITY:--}"
codesign --force --identifier "wdrop-mcp" --sign "$identity" "$app/Contents/MacOS/wdrop-mcp"
codesign --force --sign "$identity" "$app"
codesign --verify --strict --deep "$app"
destination="$output_root/wdrop-dev.app"
if [[ -d "$destination" ]]; then
    mv "$destination" "$stage/previous.app"
fi
if ! mv "$app" "$destination"; then
    if [[ -d "$stage/previous.app" ]]; then
        mv "$stage/previous.app" "$destination"
    fi
    exit 1
fi
echo "Built $destination"
