#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/wdrop-agent-setup.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

if [[ "${1:-}" == --fixtures ]]; then
    xcrun swiftc "$repo_root/Scripts/Regression/AgentAccess/ClientFixture.swift" -o "$test_dir/client"
    codesign --force --sign - "$test_dir/client"
    codesign --verify --strict "$test_dir/client"
    claude="$test_dir/client"
    codex="$test_dir/client"
else
    claude="${WDROP_TEST_CLAUDE_BIN:-$(command -v claude || true)}"
    codex="${WDROP_TEST_CODEX_BIN:-$(command -v codex || true)}"
fi
if [[ "$claude" != /* || "$codex" != /* || ! -x "$claude" || ! -x "$codex" ]]; then
    echo "Provide executable paths with WDROP_TEST_CLAUDE_BIN and WDROP_TEST_CODEX_BIN." >&2
    exit 1
fi
xcrun swiftc -swift-version 6 -default-isolation MainActor -parse-as-library \
    -module-cache-path "$test_dir/module-cache" "$repo_root/wdrop/Settings/AgentCLIConfiguration.swift" \
    "$repo_root/Scripts/RegressionTests/AgentCLIConfigurationTests.swift" -o "$test_dir/agent-setup-tests"
"$test_dir/agent-setup-tests" "$test_dir" "$claude" "$codex"
