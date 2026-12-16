#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-idle-tests.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

# SH-11：内存数据库和临时文件；不运行正式版、不读取系统剪贴板。
source "$repo_root/Scripts/wdropkit-products.sh"

xcrun swiftc -swift-version 6 -default-isolation MainActor -parse-as-library -D DEBUG \
    -enable-upcoming-feature NonisolatedNonsendingByDefault \
    -enable-upcoming-feature InferIsolatedConformances \
    -enable-upcoming-feature MemberImportVisibility \
    -module-cache-path "$test_dir/module-cache" -I "$products" -Xcc -fmodule-map-file="$sqlite_module" \
    -L "$products" -lwdropkit -lsqlite3 \
    "$repo_root"/wdrop/Sheet/*.swift \
    "$repo_root"/wdrop/Shared/*.swift \
    "$repo_root/wdrop/App/ClipboardPauseOption.swift" \
    "$repo_root/wdrop/Management/ManagementModel.swift" \
    "$repo_root/wdrop/Onboarding/PermissionGuideController.swift" \
    "$repo_root/wdrop/Onboarding/OnboardingModel.swift" \
    "$repo_root/wdrop/Onboarding/AppIconDragSource.swift" \
    "$repo_root/wdrop/Settings/SettingsPage.swift" \
    "$repo_root/Scripts/RegressionTests/IdleMemoryLifecycleTests.swift" \
    -o "$test_dir/idle-tests"
"$test_dir/idle-tests"
