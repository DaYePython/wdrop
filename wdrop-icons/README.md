# 共享功能图标资源

本目录保存三个平台共用的 SF Symbols SVG 文件（`symbols/<name>.svg`），供 GPUI（macOS / Windows / Linux）、macOS AppKit 原生视图以及 SwiftUI 图片预览控制条共同使用。

- **来源**：`https://sf-symbols.kainoanewton.com/symbols/<name>.svg`（Apple CoreSVG 导出的 SF Symbols 图形；具体跨平台分发授权说明见 [ADR 0002](../docs/adr/0002-shared-interface-icons.md)）。
- **命名**：文件名使用图库新版符号名；代码中沿用的旧版 SF Symbol 名称通过 `rust-app/crates/wdrop-platform-api/src/symbols.rs` 中的别名表映射。
- **规范化**：同步脚本把主层 `fill` 统一改为 `currentColor` 并去除外层固定 0.85 透明度，颜色与透明度完全跟随界面控件状态；每个文件保留原始来源 URL 注释。
- **离线内嵌**：Rust 通过 `include_bytes!` 内嵌所有 SVG 与光学墨迹度量数据，运行时不访问网络。

## 同步与重新生成

在仓库根目录执行：

```sh
# 补齐缺失文件并重新生成 Rust 表和 SwiftUI 预览图标
python3 Scripts/sync-symbols.py

# 添加新符号或强制刷新指定符号
python3 Scripts/sync-symbols.py rectangle.pattern.checkered
```

`icon-manifest.json` 记录已收录的符号名与来源 URL，新增后不要手工删改 `symbols.rs` 的表格（由脚本统一生成）。
