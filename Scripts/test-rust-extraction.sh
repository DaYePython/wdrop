#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-extraction.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
export WDROP_EXTRACTION_FIXTURE="$fixture"

swift test --package-path "$repo_root/Packages/wdropkit" --disable-automatic-resolution --skip-update \
    --filter TextExtractorTests.extractedLibraryForRust --quiet
test -s "$fixture/Library/wdrop.sqlite"
cargo test --manifest-path "$repo_root/Cargo.toml" --locked --offline -p wdrop-ui --features native-smoke \
    --lib -- --ignored --exact management::preview::tests::swift_extraction_in_library_previews \
    | tee "$fixture/results.txt"
grep -q '1 passed' "$fixture/results.txt"
