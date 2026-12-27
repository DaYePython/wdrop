# 三个平台共用一套界面功能图标

同一筛选按钮在 macOS 上能切换空心和实心图形，Windows 过去把两种状态映射到同一个 Segoe MDL2 Assets 字形，Linux 只绘制空占位。三端改为共用同一批内嵌 SF Symbols SVG 资源和同一套矢量光栅化、光学对齐与着色逻辑；图标名称、空心/实心状态与动作语义仍以 SF Symbols 及 Swift 界面为基准。

## 图形资产来源与授权说明

按负责人明确要求，图形文件来自 [SF Symbols 图库](https://sf-symbols.kainoanewton.com/)（`https://sf-symbols.kainoanewton.com/symbols/<name>.svg`），并由负责人声明提供跨 Windows / macOS / Linux 分发的授权。该站导出的是 Apple CoreSVG 图形；[Apple 协议第 2.10 条](https://www.apple.com/legal/sla/docs/xcode.pdf#page=6)本身把系统图像的使用限定在提供该图像的 Apple 系统上，因此跨平台再分发的授权依据来自负责人声明，而不是该站点的公开许可证。

该图库采用新版 SF Symbols 命名（例如 `document.on.document`、`document.on.clipboard`、`text.document`），代码里继续使用原有名称作为逻辑键，通过 `wdrop-platform-api::symbols` 中的别名表映射到图库名称。图库没有收录的组合图形（如棋盘格透明背景 `checkerboard.rectangle` 对应 `rectangle.pattern.checkered`）映射到图库中最接近的现成符号。

所有 SVG 通过 [`Scripts/sync-symbols.py`](../../Scripts/sync-symbols.py) 离线同步到仓库 `wdrop-icons/symbols/` 并内嵌进可执行文件，运行时不访问外网。文件头保留来源 URL；主层 `fill` 统一改为 `currentColor`（次级层保留相对透明度），颜色完全由控件当前前景色决定。

## 覆盖范围与绘制方式

该决定覆盖应用内的[功能图标](../../GLOSSARY.md#界面)，但不包括应用品牌、菜单栏/托盘标识、系统原生菜单、来源应用图标、网站图标和文件缩略图。统一覆盖的位置包括：

- **GPUI 三端通用符号接口**：`wdrop-ui/src/symbol.rs` 取代 `platform/{macos,windows,linux}.rs` 各自的 `control_symbol` / `symbol_canvas`。Windows 不再使用 Segoe MDL2 Assets 字体字形，macOS 不再调用 `NSImage(systemSymbolName:)`，Linux 不再是空占位。
- **macOS AppKit 原生界面**：权限引导浮层、拖放目标浮层和拖动图像回退图标通过 `wdrop-platform-macos/src/symbol_assets.rs` 加载同一批 SVG 和度量数据，不再调用 `imageWithSystemSymbolName`。
- **图片预览原生控制条**：`wdrop/Sheet/ZoomableImageView.swift` 中的缩放、棋盘格和选文本按钮使用 `wdrop/Shared/SharedSymbolImage.swift` 渲染同一批 SVG（模板着色），与 GPUI 预览工具栏一致。
- **侧栏分类展开箭头**：改用共享 `chevron.right`，展开时顺时针旋转 90°，与 Swift 版 `ManagementSidebar` 一致。
- **局域网同步设置**：补齐开启同步、网络接口、异常提示、配对确认、连接提示和设备行的功能图标。应用品牌、菜单栏图标和实际来源应用图标保持不变。

## 尺寸、字重与状态规则

图库导出的 SVG 是紧贴图形模板的 25 pt 参考尺寸（部分符号含光学边距）。共享度量表为每个符号记录 SVG 坐标系中的墨迹框与原生 14 pt medium 高度比例，`symbol_canvas` 按 `points × 高度比例` 缩放、以墨迹中心对齐占位中心，并保持原始宽高比不变形。

字重（`Regular` / `Medium` / `Semibold` / `Bold`）在三端统一通过为 SVG 路径叠加 `0` / `0.35` / `0.6` / `1.0`（SVG 单位）的圆角外描边实现，语义上与 SF Symbols 字重对应；导出原稿对应 Regular 基准笔画。筛选按钮继续使用 `line.3.horizontal.decrease.circle` 与 `.fill` 切换空心和实心，其他实心切换遵循原有语义名称（`pin` / `pin.fill` 等）。
