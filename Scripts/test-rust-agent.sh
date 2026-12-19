#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cargo test --manifest-path "$repo_root/Cargo.toml" --locked -p wdrop-agent-protocol -p wdrop-agent-ipc -p wdrop-agent -p wdrop-mcp
