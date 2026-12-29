#!/bin/bash
# Invoked on a fresh app staging directory before signing the outer bundle.
set -euo pipefail
app="${1:?Expected a staged app bundle}"
plist="$app/Contents/Info.plist"
feed="${WDROP_UPDATE_FEED_URL:-}"
key="${WDROP_UPDATE_PUBLIC_KEY:-}"
if [[ -z "$feed" && -z "$key" ]]; then
    exit 0
fi
python3 - "$feed" "$key" <<'PY'
import base64, binascii, sys, urllib.parse
feed, key = sys.argv[1:]
url = urllib.parse.urlsplit(feed)
local = url.scheme == 'http' and url.hostname in ('127.0.0.1', '::1', 'localhost')
if not url.hostname or (url.scheme != 'https' and not local) or any(c.isspace() for c in feed):
    sys.exit('WDROP_UPDATE_FEED_URL must be HTTPS or a loopback test URL')
try:
    public = base64.b64decode(key, validate=True)
except (ValueError, binascii.Error):
    public = b''
if len(public) != 32 or not any(public):
    sys.exit('WDROP_UPDATE_PUBLIC_KEY must be a base64 Ed25519 public key')
PY
framework="${WDROP_SPARKLE_FRAMEWORK:?Set WDROP_SPARKLE_FRAMEWORK to the Sparkle.framework from the pinned Sparkle distribution}"
if [[ ! -f "$framework/Headers/SPUUpdater.h" || ! -x "$framework/Sparkle" ]]; then
    echo 'Expected a complete Sparkle.framework with development headers' >&2
    exit 1
fi
native="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-embed.XXXXXX")"
trap 'rm -rf "$work"' EXIT
plugin="$app/Contents/PlugIns/WdropUpdates.bundle"
mkdir -p "$app/Contents/Frameworks" "$plugin/Contents/MacOS"
# The Swift bridge is loaded only by the writable app, never by either helper.
target_arch="${WDROP_TARGET_ARCH:-$(uname -m)}"
compiler=(xcrun swiftc -swift-version 6 -target "${target_arch}-apple-macosx14.0" -F "$(dirname "$framework")")
"${compiler[@]}" -parse-as-library -O -whole-module-optimization -emit-object -module-name WdropUpdates \
    "$native/UpdateHandoff.swift" "$native/WdropUpdater.swift" -o "$work/updates.o"
"${compiler[@]}" -Xlinker -bundle -Xlinker -rpath -Xlinker '@executable_path/../Frameworks' \
    "$work/updates.o" -framework Sparkle -o "$plugin/Contents/MacOS/WdropUpdates"
info="$plugin/Contents/Info.plist"
plutil -create xml1 "$info"
plutil -insert CFBundleIdentifier -string com.yepyeel.wdrop.rust.updates "$info"
plutil -insert CFBundlePackageType -string BNDL "$info"
plutil -insert CFBundleExecutable -string WdropUpdates "$info"
plutil -insert CFBundleVersion -string 1 "$info"
plutil -insert NSPrincipalClass -string WdropUpdater "$info"
embedded="$app/Contents/Frameworks/Sparkle.framework"
ditto "$framework" "$embedded"
identity="${WDROP_SIGN_IDENTITY:--}"
sign_args=(--force --sign "$identity")
if [[ "$identity" != - ]]; then
    sign_args+=(--options runtime --timestamp)
fi
for component in "$embedded"/Versions/Current/{XPCServices/*.xpc,Updater.app,Autoupdate} "$embedded" "$plugin"; do
    codesign "${sign_args[@]}" "$component"
done
plutil -insert SUFeedURL -string "$feed" "$plist"
plutil -insert SUPublicEDKey -string "$key" "$plist"
plutil -insert SUVerifyUpdateBeforeExtraction -bool true "$plist"
plutil -insert SURequireSignedFeed -bool true "$plist"
plutil -insert SUAllowsAutomaticUpdates -bool false "$plist"
automatic_checks="${WDROP_SPARKLE_AUTOMATIC_CHECKS:-false}"
if [[ "$automatic_checks" != true && "$automatic_checks" != false ]]; then
    echo 'WDROP_SPARKLE_AUTOMATIC_CHECKS must be true or false' >&2
    exit 1
fi
plutil -insert SUEnableAutomaticChecks -bool "$automatic_checks" "$plist"
plutil -insert SUScheduledCheckInterval -integer 7200 "$plist"
plutil -insert SUSendProfileInfo -bool false "$plist"
