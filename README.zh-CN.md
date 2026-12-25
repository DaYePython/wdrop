<p align="center">
  <img src=".github/assets/icon.png" width="112" height="112" alt="wdrop 图标" />
</p>

<h1 align="center">wdrop</h1>

<p align="center">
  <strong>屏幕底部的临时口袋：文件暂存、持久内容库、剪贴板历史与本地 Agent 接入。</strong>
</p>

<p align="center">
  <a href="README.md">English</a> · 简体中文 · <a href="https://wdrop.yepyeel.com">官网</a>
</p>

<p align="center">
  <a href="https://github.com/yepyeel/wdrop/releases/latest">
    <img src="https://img.shields.io/github/v/release/yepyeel/wdrop?label=%E4%B8%8B%E8%BD%BD&color=blue" alt="最新版本" />
  </a>
  <a href="https://github.com/yepyeel/wdrop/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/yepyeel/wdrop/ci.yml?branch=main&label=CI" alt="CI 状态" />
  </a>
  <img src="https://img.shields.io/badge/macOS-14%2B-black?logo=apple" alt="macOS 14+" />
  <img src="https://img.shields.io/badge/Swift-6.2-F05138?logo=swift&logoColor=white" alt="Swift 6.2" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-green" alt="MIT License" />
  </a>
</p>

---

**wdrop** 是一款 macOS 原生应用（SwiftUI + AppKit），把**文件暂存（Shelf）**、**持久内容库（Library）**、**剪贴板历史**、**可选 AI 静默分类**和 **MCP 本地 Agent 接入**收纳在一个不抢焦点的底部栏里。

你的内容默认只留在这台 Mac 上，不用注册账号，不收集任何使用数据。

## 下载安装

前往 [**GitHub Releases**](https://github.com/yepyeel/wdrop/releases/latest) 下载最新的已公证 `.dmg` 安装包。

> **系统要求**：macOS 14 或更高版本（Apple 芯片 / Intel 通用版）。

## 界面预览

<p align="center">
  <img src=".github/assets/zh/sheet-clipboard.webp" alt="底部栏 — 剪贴板历史" width="100%" />
</p>

<p align="center">
  <img src=".github/assets/zh/sheet-shelf.webp" alt="底部栏 — 文件暂存" width="100%" />
</p>

<p align="center">
  <img src=".github/assets/zh/window-library.webp" alt="管理窗口 — 内容库与集合" width="100%" />
</p>

## 核心功能

- **底部栏（`⇧⌘V`）**
  - 弹出时不抢占当前窗口焦点。
  - 直接打字即可搜索内容、截图中的文字（本地 OCR）和来源 App；按回车直接粘贴回原窗口，按空格预览，按 `Esc` 收起。
  - 在 GIF、动态 PNG 或动态 WebP 卡片上悬停 1 秒即可播放，移开鼠标恢复缩略图。按空格打开大图可直接播放。
- **文件暂存（Shelf）**
  - 拖着文件晃动鼠标（或通过访达右键「服务」）即可唤出投放态，把文件、图片、链接和文字暂存起来。
  - 一次拖入多个文件自动叠成可展开的文件堆；支持**引用**、**副本**和**剪切**模式，移入废纸篓与最近删除双重保护，避免丢文件。
- **持久内容库与集合（Library）**
  - 把值得留下的内容钉进库里，用带颜色的集合分组整理。
  - 支持直接编辑文字、富文本、链接和颜色；独立查看窗口支持图片缩放平移、选择图中文字、富文本原格式渲染和代码着色。
  - 删除的条目先进入「最近删除」。
- **剪贴板记录与隐私保护**
  - 自动记录文字、富文本、链接、图片（含本地文字识别）、代码和色值，并标注来源 App 和时间。
  - 自动识别 API Key、令牌、银行卡号、私钥等敏感内容，默认打码显示并按时自动清理。
  - 默认忽略常见密码管理器及标记为隐藏/临时的剪贴板内容。
- **可选智能分类**
  - 默认关闭。填写自己的 API Key 开启后，可通过 TypeSafe Jev 或兼容 OpenAI Decisions API 的服务在后台自动归类，并支持手动触发通用模型整理类目。
- **本地 Agent 接入（MCP）**
  - 内置 `wdrop-mcp` 命令行桥接程序，仅通过本机 Unix Socket 通信。
  - 支持一键配置 Claude Code、Codex CLI 及生成 Claude Desktop（`.mcpb`）安装包，提供逐个 Agent 读写授权、会话撤销和排除名单。

## 隐私与联网说明

wdrop **不收集任何使用数据**，仅在以下 4 种明确场景下发起网络请求：

1. **智能分类** — 默认关闭。开启后，条目信息发往你自行配置的分类服务。
2. **AI 整理类目** — 仅在你手动发起并确认后，将最多 60 条条目摘要发往你配置的通用模型。
3. **链接标题与网站图标** — 默认关闭。开启后，仅访问之后新复制的网页地址。
4. **检查更新** — 可在「设置 → 通用」中关闭，下载与安装前会先确认（Sparkle EdDSA 签名校验）。

## 从源码构建

### 环境要求

- Xcode 26 或更高版本（含 Swift 6.2 工具链）
- 构建出的 App 可在 macOS 14 或更高版本上运行

### 快速开始（无需 Apple 开发者账号）

开源版默认通过 [`Config/Base.xcconfig`](Config/Base.xcconfig) 使用本地临时签名（`CODE_SIGN_IDENTITY = -`），拉下代码即可直接构建和运行：

```bash
git clone https://github.com/yepyeel/wdrop.git
cd wdrop

# 运行核心库单元测试（最快）
swift test --package-path Packages/wdropkit

# 构建 macOS App（Debug 版）
xcodebuild -project wdrop.xcodeproj -scheme wdrop \
  -destination "platform=macOS,arch=$(uname -m)" \
  -derivedDataPath .build/xcode build

# 运行开发版（独立的 Bundle ID 和数据目录：wdrop-dev，不碰正式版数据）
open .build/xcode/Build/Products/Debug/wdrop-dev.app
```

也可以直接用 Xcode 打开 `wdrop.xcodeproj`，按 `⌘R` 运行或 `⌘U` 运行测试。

### 配置个人签名与更新源（可选）

macOS 的辅助功能和剪贴板权限按签名识别。如果你有 Apple Development 证书，希望重新编译后无需重复授权：

```bash
cp Config/Local.xcconfig.example Config/Local.xcconfig
```

编辑 `Config/Local.xcconfig`（已被 git 忽略），填入你的 `DEVELOPMENT_TEAM` 和 `CODE_SIGN_IDENTITY = Apple Development`。

### 打包签名的 DMG（可选）

```bash
APPLE_TEAM_ID=<你的_TEAM_ID> SKIP_NOTARIZATION=1 Scripts/release.sh 1.3.11 24
```

如需同时进行 Apple 公证，请先通过 `xcrun notarytool store-credentials` 保存凭据，并设置 `NOTARY_PROFILE=<凭据名>`（去掉 `SKIP_NOTARIZATION=1`）。

## 目录结构

```text
wdrop/                # macOS App 主工程（SwiftUI + AppKit 界面、设置、底部栏、管理窗口）
wdrop-mcp/            # MCP 命令行桥接程序（通过本机 Socket 与 wdrop 通信）
Packages/wdropkit/    # 核心 Swift Package（Core、Storage、Capture、Extraction、Search、Classification、Agent、AgentProtocol）
Config/               # 公共与本地覆盖的 xcconfig 构建配置
Design/               # 应用图标、菜单栏矢量模板和 DMG 安装背景素材
Scripts/              # 构建、DMG 打包、图标生成与回归测试脚本
```

## 致谢

wdrop 仅依赖以下三个精简的开源 Swift 库：

- [GRDB.swift](https://github.com/groue/GRDB.swift) — SQLite 数据库工具库
- [KeyboardShortcuts](https://github.com/sindresorhus/KeyboardShortcuts) — 可自定义全局快捷键
- [Sparkle](https://sparkle-project.org/) — macOS 软件更新框架

社区支持：[LINUX DO](https://linux.do/)

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
