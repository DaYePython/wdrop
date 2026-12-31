#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:?usage: Scripts/release-ocr.sh <version>}"
if [[ ! "$version" =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]]; then
    echo 'Expected an OCR release version such as 1.0.0.' >&2
    exit 1
fi
cd "$repo_root"
if [[ "$(uname -s)" != Darwin ]]; then
    echo 'The macOS OCR runtime build requires macOS.' >&2
    exit 1
fi

sign_release="${WDROP_SIGN_RELEASE:-false}"
if [[ "$sign_release" != true && "$sign_release" != false ]]; then
    echo 'WDROP_SIGN_RELEASE must be true or false.' >&2
    exit 1
fi

if [[ "$sign_release" == true ]]; then
    team="${APPLE_TEAM_ID:?Set APPLE_TEAM_ID to the Developer ID team}"
    identity="$(security find-identity -v -p codesigning | awk -F'"' -v team="$team" '/Developer ID Application/ && index($2, "(" team ")") {print $2; exit}')"
    if [[ -z "$identity" ]]; then
        echo 'No Developer ID Application identity matches APPLE_TEAM_ID.' >&2
        exit 1
    fi
fi

plugin_python="${WDROP_PPOCR_PYTHON:-python3.11}"
output="$repo_root/.build/release/ocr-$version"
work="$repo_root/.build/ocr-release/$version"
plugin_environment="$work/ppocrv6-arm64"
mkdir -p "$output" "$work"

arch -arm64 "$plugin_python" -m venv "$plugin_environment"
arch -arm64 "$plugin_environment/bin/python" -m pip install \
    --disable-pip-version-check -r Scripts/requirements-ppocrv6.txt
plugin_command=(
    Scripts/build-ppocrv6-plugin.py
    --version "$version"
    --output-dir "$output"
)
if [[ "$sign_release" == true ]]; then
    plugin_command+=(--sign-identity "$identity")
fi
arch -arm64 "$plugin_environment/bin/python" "${plugin_command[@]}"

echo "Built PP-OCRv6 $version for macOS arm64 in $output"
