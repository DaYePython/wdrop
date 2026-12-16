---
name: wdrop-icon-repair
description: 对照 Swift 原版修复和验收 wdrop 的 Rust/GPUI 界面图标。用于卡片 hover、Sheet 底栏、分类箭头、工具栏和设置页的 SF Symbols 选型、变形、偏小、偏移、线宽或状态切换问题。
---

# 修复 wdrop 界面图标

先读[界面图标设计规范](../../../Design/Icons/UI_ICON_GUIDELINES.md)中对应的控件。应用图标和菜单栏模板走[图标源稿](../../../Design/Icons/README.md)的生成流程。

## 定位差异

1. 从用户截图确认页面、状态和相邻控件。核对当前分支、工作树和启动的二进制，特别是多个工单工作树共用构建目录时。以下命令在目标仓库根目录执行。
2. 沿规范中的链接读 Swift 视图及父级样式，记录符号名、字号、字重、占位、热区、颜色和显示条件。按动作名或控件 ID 找 GPUI 调用点。卡片和「库」在 [sheet_view.rs](../../../rust-app/crates/wdrop-ui/src/sheet_view.rs)，筛选在 [menus.rs](../../../rust-app/crates/wdrop-ui/src/menus.rs)，侧栏和工具栏在 [navigation.rs](../../../rust-app/crates/wdrop-ui/src/management/navigation.rs)。
3. 保存 Swift 和修复前的同状态原图。仓库 `.github/assets/{zh,en}/` 可辅助定位。缺少目标状态时，在隔离的 Swift 调试版复现，用 [debug-command.swift](../../../Scripts/debug-command.swift) 的 `--bundle-id` 指定测试应用，发送 `captureFrontWindow` 或 `captureKeyWindow`。按日志路径及时另存 `wdrop-capture.png`，后续截图会覆盖它。

## 选择修复位置

- 符号或动作错误时，核对 Swift 的条件分支和多选目标。图标替换后检查点击、菜单定位、帮助和无障碍名称。
- 整排变扁或变细时，沿 `control_symbol` 追到 macOS 的符号配置和栅格化尺寸，分别检查控件框和字形。修改共享绘制逻辑时复查同一函数的其他调用点。
- 单个图标偏低时，比较热区中心与 `alignmentRect` 锚点。先排除文字基线、布局偏移与倍率取整，再判断是否需要局部校正。箭头展开后变小时，检查两种状态是否使用同一图形绕同一中心旋转。
- 启用后细节消失时，检查 `.fill`、单色渲染、前景色和缓存键。切换状态再切回，确认笔画和留白恢复。

## 拍摄目标状态

在已登录的 macOS 桌面用临时样本复现。按需串行执行，修复前后使用不同目录。先复现用户的显示倍率和外观，再覆盖受影响的中英文、深浅色及可用的 1× / 2× 显示器。

```sh
mkdir -p .build/rust/icons/after
cargo run --locked -p wdrop-ui --features native-smoke --example native_sheet -- .build/rust/icons/after/sheet.png
cargo run --locked -p wdrop-ui --features native-smoke --example native_management -- .build/rust/icons/after/manager
cargo run --locked -p wdrop-ui --features native-smoke --example native_visual -- .build/rust/icons/after/zh-Hans-Dark Dark -AppleLanguages '(zh-Hans)'
```

- `native_sheet` 适合检查底栏。`native_management` 对比 `Library.png`、`Filtered.png`、`History.png`、`Inspector.png`。在输出目录后加 `en` 可拍英文浅色。分类箭头要实际切换展开与收起，各截一张。
- 当前工作树有 `native_visual` 时，替换输出目录、`Light` / `Dark` 和 `'(en)'` / `'(zh-Hans)'`，核对日志中的 `Visual fixture`。对照 `HoverPin.png`、`SelectedAfterHover.png`、`HoverLibrary.png` 和 `MultiSensitive.png`，确认指针移出、入库和多选后的动作与内容。缺少对应截图时，在测试窗口触发目标状态补拍。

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
