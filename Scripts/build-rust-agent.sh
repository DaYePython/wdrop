#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:?usage: Scripts/build-rust-agent.sh /path/to/wdrop-dev.app [--use-built-kit]}"
plist="$app/Contents/Info.plist"
if [[ "$(plutil -extract CFBundleIdentifier raw "$plist")" != com.yepyeel.wdrop.rust.dev ]]; then
    echo 'Expected the Rust development bundle.' >&2
    exit 1
fi

# The Debug migrator may erase a database when a schema comparison fails.
kit="$repo_root/Packages/wdropkit"
if [[ "${2:-}" == --use-built-kit ]]; then
    # The isolated helper test can reuse release products without updating the shared SwiftPM build.
    products="$kit/.build/release"
    if [[ ! -d "$products" ]]; then
        echo 'Build the kit first with swift build --package-path Packages/wdropkit -c release' >&2
        exit 1
    fi
else
    build=(swift build --package-path "$kit" --configuration release)
    if [[ -n "${WDROPKIT_BUILD_SYSTEM:-}" ]]; then
        build+=(--build-system "$WDROPKIT_BUILD_SYSTEM")
    fi
    "${build[@]}" --quiet
    products="$("${build[@]}" --show-bin-path)"
fi
module_map="$kit/.build/checkouts/GRDB.swift/Sources/GRDBSQLite/module.modulemap"
modules="$products"
kit_lib=("$products/libwdropkit.a")
protocol_lib=("$products/libAgentProtocol.a")
if [[ ! -f "${kit_lib[0]}" ]]; then
    # The native SwiftPM backend emits module objects instead of static libraries.
    modules="$products/Modules"
    kit_lib=()
    for module in Agent AgentProtocol Capture Classification Core Extraction GRDB Search Storage; do
        kit_lib+=("$products/$module.build/"*.o)
    done
    protocol_lib=("$products/AgentProtocol.build/"*.o)
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-agent.XXXXXX")"
trap 'rm -rf "$work"' EXIT
compiler=(xcrun swiftc -O -swift-version 6 -target "$(uname -m)-apple-macosx14.0" -I "$modules")
"${compiler[@]}" "$repo_root/wdrop-mcp/"{main,HelperRuntime}.swift "${protocol_lib[@]}" -o "$work/wdrop-mcp"

shared="$repo_root/wdrop/Shared"
"${compiler[@]}" -default-isolation MainActor -parse-as-library -module-name WdropAgent \
    -Xcc "-fmodule-map-file=$module_map" \
    "$repo_root/rust-app/agent-bridge/Adapter.swift" \
    "$repo_root/wdrop/App/AgentAccessController.swift" \
    "$repo_root/wdrop/Settings/"{AgentCLIConfiguration,AgentSetupCommands}.swift \
    "$shared/"{AppInfo,CategoryName,AgentApprovalController,AgentApprovalCard,FloatingPanel,FloatingCard}.swift \
    "$shared/"{LegacyUI,Color+Appearance,NSScreen+Mouse,ToastController,ToastView}.swift \
    "${kit_lib[@]}" -lsqlite3 -o "$work/wdrop-agent"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$work/wdrop-agent" "$work/wdrop-mcp" "$app/Contents/MacOS/"
if plutil -extract WdropDataDirectory raw "$plist" >/dev/null 2>&1; then
    plutil -replace WdropDataDirectory -string wdrop-rust-dev "$plist"
else
    plutil -insert WdropDataDirectory -string wdrop-rust-dev "$plist"
fi
# The reused native approval card and category names load translations from Bundle.main.
xcrun xcstringstool compile "$repo_root/wdrop/Localizable.xcstrings" --output-directory "$app/Contents/Resources"
