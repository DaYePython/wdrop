# wdrop 界面图标设计规范

Sheet、管理窗口和设置页的操作图标以同一版 SwiftUI / AppKit 界面为准。先确认控件在当前状态下表达的动作，再确定符号、字重和布局。应用图标与菜单栏模板的源稿、导出尺寸和生成命令见[图标源稿](README.md)。

## 字形与控件

- **符号**　沿用 Swift 的 `Image(systemName:)`、`Label(_:systemImage:)` 或菜单提供的 SF Symbol。`⌄`、`‹`、`…` 等文本字形受字体基线影响，箭头和更多按钮分别使用对应的 `chevron` 和 `ellipsis`。保留 Swift 明确设计的图文按钮。
- **尺寸**　分别记录字号与字重、图标占位、按钮热区。字号决定笔画和字形比例，布局框负责对齐与命中。保留原生宽高比，避免把所有图标缩放到相同的正方形。相邻按钮的外框可以等高，字形的可见宽高可以不同。
- **对齐**　把符号的光学中心放在占位框中心。对照同排按钮和邻近文字检查垂直位置。图钉等不对称符号允许可见边界中心偏离光学中心，偏移量以原版实测为准。
- **状态**　默认、悬停、选中、停用和强调色跟随所属控件。仅改变方向时，围绕同一中心旋转同一字形。语义变化时才按 Swift 切换符号或填充样式。切换后检查笔画、镂空和点击区域。
- **交互**　图标按钮沿用原动作、可用条件、菜单锚点、帮助提示和无障碍名称。保留简体中文和英文文案，以及展开、收起等状态值。悬停浮层应允许指针从卡片移到按钮。

## Swift 基准与 GPUI 对照

表内尺寸均为逻辑点（pt）。Swift 指定的字号和控件大小是设计基准。GPUI 参数用于复现系统控件的外观，尤其是 Swift 交由系统排版的 `.controlSize(.small)` 工具栏。

| 位置 | Swift 符号与布局 | GPUI 对照与验收 |
| --- | --- | --- |
| [卡片悬停](../../wdrop/Sheet/CardRow.swift) | `pin`、`arrow.uturn.backward`、`ellipsis` 用 11.5 pt semibold，圆形热区 24×24，共用胶囊，间距和内边距均为 2 | 胶囊距右边 6，顶边在卡片头部下方 6。单独对比图钉和更多按钮的位置，核对下方的动作规则 |
| [文件堆返回](../../wdrop/Sheet/CardRow.swift) | `chevron.left`，28×40 矩形热区 | 13 pt regular，检查垂直居中和返回动作 |
| [Sheet 库菜单](../../wdrop/Sheet/SheetTabBar.swift) | `chevron.down`，9 pt bold，22×22 圆形热区 | 用次级前景色，水平、垂直居中 |
| [Sheet 筛选菜单](../../wdrop/Sheet/FilterMenus.swift) | `chevron.down`，8 pt bold，胶囊高 26，左右内边距 9，距标题 3 | 随标题从次级色切换到强调色。检查长标题截断后箭头是否完整 |
| [侧栏分类](../../wdrop/Management/ManagementSidebar.swift) | `chevron.right`，9 pt bold，20×20 热区，展开时顺时针旋转 90° | `category_chevron` 在 12×12 画布上复用一条 1.5 pt 的描边路径。展开前后宽高互换，中心和线宽一致 |
| [设置项图标](../../wdrop/Settings/SettingsForm.swift) | `SettingsIcon` 使用 13 pt medium，强调色单色符号，26×26 背板，圆角 7，底色为 12% 强调色 | [`tile`](../../rust-app/crates/wdrop-ui/src/management_settings/icons.rs) 为图标预留 16×16。名称由设置行提供，装饰图标避免重复朗读 |

### 卡片悬停动作

根据本次操作的目标条目判断，单选、多选分别核对。`ellipsis` 始终位于胶囊末端，前面的动作按以下优先级显示。

1. 最近删除显示 `arrow.uturn.backward`（恢复）。
2. 单个失效引用文件且非文件堆时，显示红色的「重新定位」胶囊，使用 `folder.badge.questionmark` 和本地化标题，11 pt semibold，高 24，左右内边距 8。
3. 目标中有尚未入库的条目时显示 `pin`（钉到库）。全部已入库时只显示更多。只读入口遵循已有写入权限。

[GPUI 的 `card_actions`](../../rust-app/crates/wdrop-ui/src/sheet_view.rs) 用 `sized_symbol` 在 13 pt 占位内按 11.5 pt semibold 绘制图标。图钉按 Swift 的钉帽位置单独上移 1.5 pt。更换渲染方式后重新测量，避免与 `alignmentRect` 的光学校正叠加。

### 管理窗口工具栏

[Swift 工具栏](../../wdrop/Management/ItemBrowser.swift)使用紧凑样式。新建与预览的图标最小占位宽 16，外框高 24 且呈正圆。[GPUI 工具栏](../../rust-app/crates/wdrop-ui/src/management/navigation.rs)用 11 pt medium 主图标、16 pt 宽占位，菜单的下拉标记用 7 pt bold，宽 8，与主图标间距 2。

| 控件 | SF Symbol | GPUI 布局和状态 |
| --- | --- | --- |
| 新建文本、预览面板 | `square.and.pencil`、`sidebar.trailing` | 各 24×24，预览面板打开时显示选中态 |
| 筛选 | `line.3.horizontal.decrease.circle`，启用时追加 `.fill` | 34×24，启用时使用强调色，圆内三条线保持清晰 |
| 排序 | `arrow.up.arrow.down` | 36×24，网格布局显示，两支箭头完整 |
| 网格、列表 | `square.grid.2x2`、`list.bullet` | 每段 23×20，外层留白 2，整组高 24。网格四格等大，切换时用分段背景标示选中态 |
| 搜索 | `magnifyingglass` | 搜索框高 24，图标用次级前景色，与输入文字垂直对齐 |

## GPUI 绘制约定

1. 紧凑控件优先复用 [`theme::control_symbol`](../../rust-app/crates/wdrop-ui/src/theme.rs)。由父控件提供文字颜色，[macOS 平台层](../../rust-app/crates/wdrop-platform-macos/src/management.rs)按目标字号、字重和单色配置生成 SF Symbol。通用 `symbol` 和显式指定字号的 `sized_symbol` 共用同一条绘制路径。管理窗口底部操作栏使用 12.5 pt medium，清除选择用 10 pt bold。
2. 按 `NSImage.size` 的原始宽高分别乘窗口倍率，交给 [`card_media::sized_image`](../../rust-app/crates/wdrop-ui/src/card_media.rs) 栅格化。用 `alignmentRect` 中点作锚点。AppKit 的原点在左下角，换到左上角坐标时取 `(midX, imageHeight - midY)`。用占位中心减锚点得到绘制原点，再按物理像素取整。
3. 紧凑符号缓存键包含名称、RGB、字号、字重和显示倍率。切换外观、选中态或显示器后检查颜色和清晰度。需要单个图标的光学校正时，把校正限定在对应控件，并记录同倍率参考图的测量依据。

## 验收依据

同一控件对照 Swift 原版、修复前和修复后的原尺寸截图。先看整排的间距、圆角、对齐和交互，再按相同热区中心裁出单个字形，比较可见宽高、中心偏移、线宽及留白。1× 和 2× 分别测量，截图像素除以实际显示倍率得到 pt。

对纯旋转的箭头，在相同底色上把收起图顺时针旋转 90°，比较展开图的轮廓及像素。对变色或填充的图标，分别核对各状态下的可辨性。几何边界一致时，仍需检查内部笔画和颜色。截图步骤和测量工具见[图标修复流程](../../.agents/skills/wdrop-icon-repair/SKILL.md)。
