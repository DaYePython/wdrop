<p align="center">
  <img src=".github/assets/icon.png" width="112" height="112" alt="wdrop icon" />
</p>

<h1 align="center">wdrop</h1>

<p align="center">
  <strong>A pocket at the bottom of your Mac screen for files and everything you copy.</strong>
</p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> · <a href="https://wdrop.yepyeel.com">Website</a>
</p>

<p align="center">
  <a href="https://github.com/yepyeel/wdrop/releases/latest">
    <img src="https://img.shields.io/github/v/release/yepyeel/wdrop?label=Download&color=blue" alt="Latest Release" />
  </a>
  <a href="https://github.com/yepyeel/wdrop/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/yepyeel/wdrop/ci.yml?branch=main&label=CI" alt="CI Status" />
  </a>
  <img src="https://img.shields.io/badge/macOS-14%2B-black?logo=apple" alt="macOS 14+" />
  <img src="https://img.shields.io/badge/Swift-6.2-F05138?logo=swift&logoColor=white" alt="Swift 6.2" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-green" alt="MIT License" />
  </a>
</p>

---

**wdrop** is a native macOS app (SwiftUI + AppKit) that combines **temporary file stashing (Shelf)**, a **persistent Library**, **clipboard history**, **optional AI classification**, and **local MCP agent access** in a fast, non-activating bottom Sheet.

Your content stays on your Mac by default. No account, no telemetry.

## Download

Download the latest Apple-notarized `.dmg` from [**GitHub Releases**](https://github.com/yepyeel/wdrop/releases/latest).

> **Requirements:** macOS 14 or later (Apple Silicon & Intel Universal binary).

## Preview

<p align="center">
  <img src=".github/assets/en/sheet-clipboard.webp" alt="Bottom Sheet — Clipboard History" width="100%" />
</p>

<p align="center">
  <img src=".github/assets/en/sheet-shelf.webp" alt="Bottom Sheet — File Shelf" width="100%" />
</p>

<p align="center">
  <img src=".github/assets/en/window-library.webp" alt="Management Window — Library & Collections" width="100%" />
</p>

## Features

- **Bottom Sheet (`⇧⌘V`)**
  - Pops up without stealing focus from your active app.
  - Start typing immediately to search content, OCR text from images, and source apps; press `Return` to paste directly back into your window, `Space` to preview, or `Esc` to dismiss.
  - Hover over a GIF, animated PNG, or animated WebP for one second to play it. Move the pointer away to stop, or press `Space` to play it immediately in the preview window.
- **File Shelf (Temporary Stash)**
  - Drag files and shake your mouse (or use Finder Services) to open Drop Mode and stash files, images, links, or text.
  - Multiple dropped files group into expandable stacks; supports **Reference**, **Copy**, and **Cut** modes with Trash/safety guarantees so files are never silently lost.
- **Persistent Library & Collections**
  - Pin anything you want to keep into the Library and group items into color-coded Collections.
  - Edit text, rich text, links, and colors directly; view items in an independent preview window with image zoom/pan, text selection in images, rich-text rendering, and syntax highlighting.
  - Deleted items move to **Recently Deleted** first.
- **Clipboard History & Built-in Privacy**
  - Records text, rich text, links, images (with on-device OCR), code snippets, and color values with source app and timestamp.
  - Automatically detects and masks sensitive strings (API keys, tokens, card numbers, PEM keys) and deletes them on a configurable schedule.
  - Ignores common password managers and concealed pasteboard types by default.
- **Optional Smart Categories**
  - Disabled by default. When enabled with your own API key, classifies items in the background via TypeSafe Jev or an OpenAI-compatible Decisions API, with optional manual category suggestions via a general LLM.
- **Local Agent Integration (MCP)**
  - Ships with a signed `wdrop-mcp` helper communicating over a local Unix domain socket.
  - Supports one-click setup for Claude Code, Codex CLI, and Claude Desktop (`.mcpb`), with per-agent approval prompts, session revocation, and exclusion rules.

## Privacy & Network Access

wdrop collects **zero usage data**. It only initiates network requests in four explicit cases:

1. **Smart Categories** — Off by default. Sends item metadata/text only to the classification API you configure.
2. **Category Suggestions** — Manual only. Sends up to 60 item summaries to your configured general model after explicit confirmation.
3. **Link Titles & Site Icons** — Off by default. Fetches page metadata only for URLs copied after you turn it on.
4. **Update Checks** — Configurable in *Settings → General*. Asks before downloading and installing updates (Sparkle EdDSA-verified).

## Build from Source

### Prerequisites

- Xcode 26 or later with the Swift 6.2 toolchain
- The app you build runs on macOS 14 or later

### Quick Start (No Apple Developer Account Required)

The open-source project defaults to ad-hoc signing (`CODE_SIGN_IDENTITY = -`) via [`Config/Base.xcconfig`](Config/Base.xcconfig), so you can build and run immediately:

```bash
git clone https://github.com/yepyeel/wdrop.git
cd wdrop

# Run core library unit tests (fast)
swift test --package-path Packages/wdropkit

# Build the macOS app (Debug)
xcodebuild -project wdrop.xcodeproj -scheme wdrop \
  -destination "platform=macOS,arch=$(uname -m)" \
  -derivedDataPath .build/xcode build

# Launch the development build (isolated data & Bundle ID: wdrop-dev)
open .build/xcode/Build/Products/Debug/wdrop-dev.app
```

Or open `wdrop.xcodeproj` in Xcode and press `⌘R` to run / `⌘U` to test.

### Local Signing & Sparkle Configuration (Optional)

macOS tracks Accessibility and Pasteboard permissions by code signature. If you have an Apple Development certificate and want permissions to persist across rebuilds:

```bash
cp Config/Local.xcconfig.example Config/Local.xcconfig
```

Edit `Config/Local.xcconfig` (gitignored) and set your `DEVELOPMENT_TEAM` and `CODE_SIGN_IDENTITY = Apple Development`.

### Packaging a Signed DMG (Optional)

```bash
APPLE_TEAM_ID=<YOUR_TEAM_ID> SKIP_NOTARIZATION=1 Scripts/release.sh 1.3.11 24
```

Set `NOTARY_PROFILE=<keychain-profile>` (without `SKIP_NOTARIZATION=1`) to notarize and staple the DMG with Apple `notarytool`.

## Project Structure

```text
wdrop/                # macOS App target (SwiftUI + AppKit UI, Settings, Sheet, Management)
wdrop-mcp/            # Signed MCP stdio helper binary communicating with wdrop over Unix socket
Packages/wdropkit/    # Swift Package containing Core, Storage, Capture, Extraction, Search, Classification, Agent, AgentProtocol
Config/               # Base & local-override xcconfig files
Design/               # App icon, menu bar template SVG, and DMG background assets
Scripts/              # Build, DMG packaging, icon generation, and regression test scripts
```

## Acknowledgments

wdrop uses only three focused open-source Swift libraries:

- [GRDB.swift](https://github.com/groue/GRDB.swift) — SQLite database toolkit
- [KeyboardShortcuts](https://github.com/sindresorhus/KeyboardShortcuts) — Customizable global shortcuts
- [Sparkle](https://sparkle-project.org/) — macOS software update framework

Community: [LINUX DO](https://linux.do/)

## License

Released under the [MIT License](LICENSE).
