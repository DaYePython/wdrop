#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-storage-parity.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

source "$repo_root/Scripts/wdropkit-products.sh"
xcrun swiftc -swift-version 6 -parse-as-library \
    -I "$products" -Xcc -fmodule-map-file="$sqlite_module" -L "$products" -lwdropkit -lsqlite3 \
    "$repo_root/Scripts/RegressionTests/RustStorageParity.swift" -o "$test_dir/verify"

fixture=(cargo run --quiet --manifest-path "$repo_root/Cargo.toml" -p wdrop-persistence --example storage_parity --)
"${fixture[@]}" seed "$test_dir"
"$test_dir/verify" "$test_dir"
"${fixture[@]}" verify "$test_dir"
