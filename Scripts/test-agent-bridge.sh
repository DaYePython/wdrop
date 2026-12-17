#!/bin/bash
# MC-30、MC-33：使用带 Team ID 的签名 helper 和隔离的临时 socket 测试完整链路。
set -euo pipefail
cd "$(dirname "$0")/.."

helper=${1:-.build/xcode/Build/Products/Debug/wdrop-dev.app/Contents/MacOS/wdrop-mcp}
if [[ ! -x "$helper" ]]; then
    echo "请传入签名的 wdrop-mcp 路径，例如 /Applications/wdrop.app/Contents/MacOS/wdrop-mcp。" >&2
    exit 1
fi

WDROP_MCP_EXECUTABLE="$(cd "$(dirname "$helper")" && pwd)/$(basename "$helper")" \
    swift test --package-path Packages/wdropkit --filter 'AgentBridgeTests|MCPSessionTests|AgentFrameTests'
