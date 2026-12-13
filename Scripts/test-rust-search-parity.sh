#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-search-parity.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

source "$repo_root/Scripts/wdropkit-products.sh"
xcrun swiftc -swift-version 6 -parse-as-library \
    -I "$products" -Xcc -fmodule-map-file="$sqlite_module" -L "$products" -lwdropkit -lsqlite3 \
    "$repo_root/Scripts/RegressionTests/RustSearchParity.swift" -o "$test_dir/seed"

"$test_dir/seed" "$test_dir/wdrop.sqlite" > "$test_dir/cases.jsonl"
chmod 444 "$test_dir/wdrop.sqlite"
cargo run --quiet --manifest-path "$repo_root/Cargo.toml" -p wdrop-persistence \
    --example search_parity -- "$test_dir/wdrop.sqlite" < "$test_dir/cases.jsonl"
