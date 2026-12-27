---
name: wdrop-icon-repair
description: 对照 Swift 原版修复和验收 wdrop 三端统一的 SF Symbols 界面图标。用于卡片 hover、Sheet 底栏、分类箭头、工具栏、局域网同步和设置页的共享 SVG 选型、名称映射、变形、偏小、偏移、字重、颜色或状态切换问题。
---

# 修复 wdrop 界面图标

先读[界面图标设计规范](../../../Design/Icons/UI_ICON_GUIDELINES.md)中对应的控件，以及 [ADR 0002](../../../docs/adr/0002-shared-interface-icons.md) 的图形来源说明。应用图标和菜单栏模板走[图标源稿](../../../Design/Icons/README.md)的生成流程，不在功能图标统一范围内。

## 共享资源与绘制入口

- **资源**：`wdrop-icons/symbols/<name>.svg`（来源 `https://sf-symbols.kainoanewton.com/symbols/<name>.svg`），内嵌在 `rust-app/crates/wdrop-platform-api/src/symbols.rs`，运行时离线加载。所有 SVG 主层使用 `fill="currentColor"`，颜色由绘制入口上色。
- **名称映射**：代码中沿用旧版 SF Symbol 名称（如 `doc`、`doc.on.doc`、`doc.on.clipboard`、`arrow.up.arrow.down`），通过 `symbols.rs` 的 `ALIASES` 映射到图库新版名称。先查 `symbols.rs` 里的 `ALIASES`，确认请求的名称是否被映射到了非预期图形（例如图库中同名符号布局与旧版不同）。
- **GPUI 三端**：`wdrop-ui/src/symbol.rs` 是唯一的 `symbol_canvas` 实现，供 `platform/{macos,windows,linux}.rs` 共用。主题入口 `symbol` / `sized_symbol` / `tinted_symbol` 在 `wdrop-ui/src/theme.rs`，紧凑控件用 `control_symbol`。
- **macOS AppKit 原生视图**：权限引导、拖放目标、拖放回退通过 `wdrop-platform-macos/src/symbol_assets.rs` 加载同一批 SVG 与度量。图片预览原生工具栏通过 `wdrop/Shared/SharedSymbolImage.swift` 渲染同一批 SVG（template 着色）。**不要**在功能图标里调用 `imageWithSystemSymbolName` 或手动画路径替代。

## 定位差异

1. 从用户截图确认页面、状态和相邻控件。核对当前分支、工作树和启动的二进制，特别是多个工单工作树共用构建目录时。以下命令在目标仓库根目录执行。
2. 沿规范中的链接读 Swift 视图及父级样式，记录动作语义、字号、字重、占位、热区、颜色和显示条件。按动作名或控件 ID 找 GPUI 调用点。卡片和「库」在 [sheet_view.rs](../../../rust-app/crates/wdrop-ui/src/sheet_view.rs)，筛选在 [navigation.rs](../../../rust-app/crates/wdrop-ui/src/management/navigation.rs) 和 [menus.rs](../../../rust-app/crates/wdrop-ui/src/menus.rs)，局域网同步在 [lan.rs](../../../rust-app/crates/wdrop-ui/src/management_settings/lan.rs)，图片预览控制条在 [ZoomableImageView.swift](../../../wdrop/Sheet/ZoomableImageView.swift) 和 [image.rs](../../../rust-app/crates/wdrop-ui/src/management/preview/image.rs)。
3. 保存 Swift 和修复前的同状态原图。仓库 `.github/assets/{zh,en}/` 可辅助定位。缺少目标状态时，在隔离的 Swift 调试版复现，用 [debug-command.swift](../../../Scripts/debug-command.swift) 的 `--bundle-id` 指定测试应用，发送 `captureFrontWindow` 或 `captureKeyWindow`。按日志路径及时另存 `wdrop-capture.png`，后续截图会覆盖它。

## 选择修复位置

- **符号或动作错误**：核对 Swift 的条件分支和多选目标；若图库名称与预期图形不符，优先在 `scripts/sync-symbols.py` 的 `ALIASES` 中映射到图库里正确的符号名（例如排序箭头映射到 `arrow.up.and.down`），或在代码里更换传入名称。
- **缺图标或需要新图标**：在仓库根目录运行 `python3 Scripts/sync-symbols.py <catalog_name>`（可加多个名称）。脚本会拉取 SVG、规范化 `currentColor`、更新 `icon-manifest.json` 并重建 `symbols.rs` 的 `SYMBOLS`/`METRICS` 表和 `SharedSymbolImage.swift`。新增的旧名别名要同时加进脚本的 `ALIASES` 字典，否则下次同步会被覆盖。若图库 404 或名称已改名，到图库前端目录或搜索近似符号名，不要盲目回退到字体字形。
- **偏小、偏大或偏移**：GPUI 按 `points × METRICS 高度比例` 缩放、以 `METRICS` 中的 SVG 墨迹中心 `[x+w/2, y+h/2]` 对齐占位中心，并保持宽高比。检查 `METRICS` 该行的墨迹框和高度比例是否合理，确认 `symbol.rs` 的变换把光学中心映射到了画布中心（左上角原点像素空间），不要额外叠加偏移。
- **字重偏轻、偏重或局部糊掉**：`stroke_extra` 给 `Medium` / `Semibold` / `Bold` 分别加 `0.35` / `0.6` / `1.0` SVG 单位圆角外描边（GPUI 与 `symbol_assets.rs` 使用同一规则）。小图标（`points` 很小）字重偏粗时优先检查调用处的 `weight` 和 `points`，不要单独给单个平台改描边值。
- **颜色不对**：GPUI `paint_image` 需要 **BGRA 直写 alpha（straight alpha）** 字节序（`R` 和 `B` 不能写反）。`window.text_style().color.to_rgb()` 由外层 `div().text_color(...)` 继承。AppKit 侧遇到动态系统色（如 `secondaryLabelColor`）必须先 `colorUsingColorSpace(NSColorSpace.sRGBColorSpace)` 转换再读 RGB，否则抛 `NSInvalidArgumentException`。
- **旋转箭头**：侧栏分类箭头用 `rotated_symbol_canvas("chevron.right", 9., SymbolWeight::Bold, degrees)` 绕同一中心旋转；展开（`90`）与收起（`0`）必须复用同一字形，不要用两幅画布或手绘 path。
- **启用后细节消失**：检查 `.fill` 符号是否单独在 `SYMBOLS` 中，以及缓存键是否包含名称、RGB、字号、字重、倍率和角度。切换状态再切回，确认镂空和留白恢复。

## 拍摄目标状态

在已登录的 macOS 桌面用临时样本复现。按需串行执行，修复前后使用不同目录。先复现用户的显示倍率和外观，再覆盖受影响的中英文、深浅色及可用的 1× / 2× 显示器。

```sh
mkdir -p .build/rust/icons/after
cargo run --locked -p wdrop-ui --features native-smoke --example native_sheet -- .build/rust/icons/after/sheet.png
cargo run --locked -p wdrop-ui --features native-smoke --example native_management -- .build/rust/icons/after/manager
cargo run --locked -p wdrop-ui --features native-smoke --example native_visual -- .build/rust/icons/after/zh-Hans-Dark Dark -AppleLanguages '(zh-Hans)'
```

- `native_sheet` 适合检查底栏。`native_management` 对比 `Library.png`、`Filtered.png`、`History.png`、`Inspector.png`。在输出目录后加 `en` 可拍英文浅色。分类箭头要实际切换展开与收起，各截一张。
- `native_visual` 输出目录后依次传 `Light` / `Dark` 和 `en` / `zh-Hans`，核对日志中的 `Visual fixture` 以及最后打印的 `PASS visual capture`。若中途出现 `NSException` 崩溃（退出码 134），先看崩溃栈中的方法名定位。对照 `HoverPin.png`、`SelectedAfterHover.png`、`HoverLibrary.png`、`Library.png`、各设置页 `<page>.png`（含局域网同步区块）以及 `DropMode.png`（AppKit 原生拖放视图）。
- 改动 `ZoomableImageView.swift` 或 `SharedSymbolImage.swift` 时，额外运行 Xcode 工程构建确认 SwiftUI 预览控制条编译通过：

```sh
xcodebuild -project wdrop.xcodeproj -scheme wdrop \
  -destination "platform=macOS,arch=$(uname -m)" \
  -derivedDataPath .build/xcode \
  CODE_SIGN_IDENTITY="-" CODE_SIGNING_REQUIRED=NO build
```

- Windows 代码可在 Mac 上用 `cargo-xwin check --locked --target x86_64-pc-windows-msvc -p wdrop-ui` 验证编译，但实机界面仍需在 Windows 上单独核验，不能拿交叉编译结果宣称 Windows 界面已验收。

## 测量和交付

用 [compare_icons.py](scripts/compare_icons.py) 对比同倍率、纯色背景的截图，依赖 Python 3 和 Pillow 9.1+。以下为一组 1× 分类箭头的示例坐标。按实际控件中心选择等大的裁剪框，左边缘中点应落在背景内，避开阴影和文字。

```sh
python3 .agents/skills/wdrop-icon-repair/scripts/compare_icons.py \
  .build/rust/icons/collapsed.png .build/rust/icons/expanded.png \
  --box 195 286 215 306 --threshold 24 --rotate-first \
  --preview .build/rust/icons/arrow.png
```

- `--box` 依次为左、上、右、下像素坐标，右和下为开区间。两图位置不同可传 `--second-box`。普通图标省略 `--rotate-first`。预览保留原方向，左图在前。
- 脚本在左边缘中点取底色，按对比度提取字形。`offset` 是可见边界中心相对裁剪中心的偏移，向右、向下为正。掩码触边时先扩大选区，必要时统一调整 `--threshold`。示例用 24 排除按钮圆角与底色的微小差异。
- `mask_changed_pixels` 统计两张字形掩码中不同的像素数，`max_rgb_delta` 是两块原图的最大通道差。旋转模式先将左图顺时针转 90° 再比较。命令成功表示测量完成，逐像素相同要求最大通道差为零。
- 检查原图和放大图，指出修复前后的实测差异。结合[项目检查命令](../../../README.rust.md#run-the-checks)复验相关动作，记录语言、外观、倍率、输入方式和缺测状态。区分源码、原生示例与打包应用的验证结果。
