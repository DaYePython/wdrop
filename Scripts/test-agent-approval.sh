#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
derived_data="${1:-$repo_root/.build/xcode}"
products="$derived_data/Build/Products/Debug"
module_map="$derived_data/SourcePackages/checkouts/GRDB.swift/Sources/GRDBSQLite/module.modulemap"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-agent-approval.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

if [[ "${1:-}" == --swiftpm ]]; then
    products="$repo_root/Packages/wdropkit/.build/debug"
    module_map="$repo_root/Packages/wdropkit/.build/checkouts/GRDB.swift/Sources/GRDBSQLite/module.modulemap"
fi
if [[ ! -f "$products/Core.o" ]]; then
    echo "Build wdrop Debug with xcodebuild before running the approval test." >&2
    exit 1
fi

shared="$repo_root/wdrop/Shared"
xcrun swiftc -swift-version 6 -default-isolation MainActor -parse-as-library -profile-generate \
    -module-cache-path "$test_dir/module-cache" -I "$products" -Xcc "-fmodule-map-file=$module_map" \
    "$repo_root/wdrop/App/AgentAccessController.swift" "$shared/CategoryName.swift" \
    "$shared/AgentApprovalController.swift" "$shared/AgentApprovalCard.swift" \
    "$shared/FloatingPanel.swift" "$shared/FloatingCard.swift" "$shared/LegacyUI.swift" \
    "$shared/Color+Appearance.swift" "$shared/NSScreen+Mouse.swift" \
    "$shared/ToastController.swift" "$shared/ToastView.swift" \
    "$repo_root/Scripts/RegressionTests/AgentApprovalTests.swift" \
    "$products/"{Agent,AgentProtocol,Capture,Classification,Core,Extraction,GRDB,Search,Storage}.o \
    -lsqlite3 -o "$test_dir/approval-tests"
codesign --force --sign - "$test_dir/approval-tests"
LLVM_PROFILE_FILE="$test_dir/approval.profraw" "$test_dir/approval-tests" "$test_dir"
