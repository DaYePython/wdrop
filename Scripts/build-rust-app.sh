#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
output_root="${1:-$repo_root/.build/rust}"
bundle_id="${WDROP_BUNDLE_ID:-com.yepyeel.wdrop.rust.dev}"
app_name="${WDROP_APP_NAME:-wdrop-dev}"
data_directory="${WDROP_APP_DATA_DIRECTORY:-wdrop-rust-dev}"
product_version="${WDROP_PRODUCT_VERSION:-$(awk -F'"' '/^version = / {print $2; exit}' "$repo_root/Cargo.toml")}"
build_number="${WDROP_BUILD_NUMBER:-1}"
revision="${WDROP_BUILD_REVISION:-0}"

mkdir -p "$output_root"
output_root="$(cd "$output_root" && pwd)"

cd "$repo_root"
if [[ "$(uname -s)" == Darwin && -n "${WDROP_TARGET_ARCH:-}" ]]; then
    rust_arch="$WDROP_TARGET_ARCH"
    if [[ "$rust_arch" == arm64 ]]; then rust_arch=aarch64; fi
    export CARGO_BUILD_TARGET="$rust_arch-apple-darwin"
fi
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
if [[ -n "${WDROP_RUST_BINARY:-}" ]]; then
    rust_binary="$WDROP_RUST_BINARY"
else
    WDROP_UPDATE_VERSION="$product_version" MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release -p wdrop
    rust_binary="$target_dir/wdrop"
fi

stage="$(mktemp -d "$output_root/.wdrop.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
app="$stage/$app_name.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$rust_binary" "$app/Contents/MacOS/wdrop"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleExecutable</key>
	<string>wdrop</string>
	<key>CFBundleIdentifier</key>
	<string>$bundle_id</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIconName</key>
	<string>AppIcon</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>$app_name</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$product_version</string>
	<key>CFBundleVersion</key>
	<string>$build_number</string>
	<key>WdropDataDirectory</key>
	<string>$data_directory</string>
	<key>WdropBuildRevision</key>
	<string>$revision</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSLocalNetworkUsageDescription</key>
	<string>Discover nearby wdrop devices and sync clipboard text with devices you pair.</string>
	<key>NSServices</key>
	<array>
		<dict>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>Add to $app_name Shelf</string>
			</dict>
			<key>NSMessage</key>
			<string>addToShelf</string>
			<key>NSPortName</key>
			<string>$app_name</string>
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
				<string>Pin to $app_name Library</string>
			</dict>
			<key>NSMessage</key>
			<string>pinToLibrary</string>
			<key>NSPortName</key>
				<string>$app_name</string>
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
xcrun xcstringstool compile --output-directory "$app/Contents/Resources" wdrop/Localizable.xcstrings
# Use the Swift target's Icon Composer artwork, including the macOS mask and optical margins.
xcrun actool wdrop/AppIcon.icon --compile "$app/Contents/Resources" \
    --output-partial-info-plist "$stage/icon.plist" --app-icon AppIcon \
    --development-region en --target-device mac --minimum-deployment-target 14.0 \
    --platform macosx --bundle-identifier "$bundle_id" --output-format human-readable-text
identity="${WDROP_SIGN_IDENTITY:--}"
sign_args=(--force --sign "$identity")
if [[ "$identity" != - ]]; then
    sign_args+=(--options runtime --timestamp)
fi
for helper in wdrop-agent wdrop-mcp; do
    if [[ -f "$app/Contents/MacOS/$helper" ]]; then
        codesign "${sign_args[@]}" --identifier "$helper" "$app/Contents/MacOS/$helper"
    fi
done
codesign "${sign_args[@]}" "$app"
codesign --verify --strict --deep "$app"
destination="$output_root/$app_name.app"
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
