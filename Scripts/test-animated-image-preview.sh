#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-animated-image-preview-tests.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

# SH-20、SH-12：屏幕外窗口、合成图片和内存数据库，不操作系统剪贴板或切换前台 App。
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
    "$repo_root/Scripts/RegressionTests/AnimatedImagePreviewTests.swift" \
    -o "$test_dir/animated-image-preview-tests"
"$test_dir/animated-image-preview-tests"
