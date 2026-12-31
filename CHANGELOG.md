# 更新日志 / Changelog

## 1.5.11 - 2026-12-31

### 简体中文

#### 新增

- PP-OCRv6 现在独立发布版本，安装或更新插件时会获取最新稳定版本。

### English

#### Added

- PP-OCRv6 now has independent versioned releases. Installing or updating the plugin fetches the latest stable version.

## 1.5.10 - 2026-12-31

### 简体中文

#### 改进

- 完成常规维护更新，进一步提升应用稳定性。

### English

#### Improved

- Applied routine maintenance updates to further improve application stability.

## 1.5.9 - 2026-12-30

### 简体中文

#### 改进

- 将 PP-OCRv6 离线插件发布为一个跨平台安装包，共用一份模型并按系统选择运行组件。
- 合并图片识别期间的搜索结果刷新，减少底部栏卡片列表重绘，同时保持 OCR 搜索结果更新。

### English

#### Improved

- Package the PP-OCRv6 offline plugin for Apple silicon Mac, Windows x64, and Linux x86_64 in one archive with a shared model set.
- Coalesce search-result refreshes during image recognition to reduce Sheet card-list redraws while keeping OCR search results current.

## 1.5.8 - 2026-12-30

### 简体中文

#### 新增

- 可在「设置 → 隐私与权限 → 图片文字识别」安装 PP-OCRv6 medium 离线插件，默认仍使用系统 OCR。Apple silicon Mac、Windows x64 和 Linux x86_64 可选用本地模型进行图片搜索及预览文字选择。

#### 改进

- 优化 OCR 设置卡片布局，补充识别引擎和插件图标，跟随 macOS 设置行的分组和说明层级。
- 大型离线插件下载在网络流中断时自动重试，并显示对应下载或解包错误。

### English

#### Added

- Install the optional PP-OCRv6 medium offline plugin from Settings → Privacy & Permissions → Image Text Recognition. System OCR remains the default. Apple silicon Mac, Windows x64, and Linux x86_64 can use local models for image search and preview text selection.

#### Improved

- Refined the OCR settings card with engine and plugin icons, following the grouping and description hierarchy of macOS settings rows.
- Large offline plugin downloads retry after interrupted network transfers and report download or extraction errors.

这里的内容会显示在 App 的更新窗口和 GitHub Releases。

## 1.5.7 - 2026-12-29

### 简体中文

#### 改进

- 统一管理窗口和底部栏的名称、内容、分类、隐私及备份口令输入弹窗，跨端复用 GPUI 输入组件。
- 按 Apple 和 Swift 的交互方式完善默认焦点、取消和确认操作、必填校验、密码遮罩及长文本滚动。

### English

#### Improved

- Unified name, content, category, privacy, and backup passphrase dialogs across the manager and Sheet with a shared GPUI input component.
- Refined default focus, cancel and confirm actions, required-field validation, secure masking, and long-text scrolling to follow Apple and Swift interaction patterns.

## 1.5.6 - 2026-12-29

### 简体中文

#### 修复

- 修复 Windows 输入框与集合弹窗，管理窗口的新建文本、集合管理、重命名、隐私密码和备份密码输入统一使用 GPUI 弹窗。
- 改进弹窗文本输入的焦点、选区、撤销重做和多行编辑，支持 Enter 换行、Ctrl+Enter 确认以及滚动查看长文本。

### English

#### Fixed

- Fixed Windows text fields and collection dialogs. Text creation, collection management, renaming, privacy passwords, and backup passphrases in the manager now use unified GPUI dialogs.
- Improved focus, selection, undo and redo, and multiline editing in dialog text fields, with Enter for new lines, Ctrl+Enter to confirm, and scrolling for long text.

## 1.5.5 - 2026-12-29

### 简体中文

#### 修复

- macOS 更新检查优先使用 Sparkle 签名更新源。GitHub Releases API 暂时不可用或达到限额时，仍可显示并安装应用内更新。
- Windows 构建嵌入仓库更新源配置，修复设置页提示“此版本未配置更新源”的问题。

### English

#### Fixed

- macOS update checks now use the signed Sparkle feed as the source of truth. In-app updates remain available when the GitHub Releases API is temporarily unavailable or rate-limited.
- Windows builds embed the repository update source so Settings can check for and install new releases.

## 1.5.4 - 2026-12-28

### 简体中文

#### 新增

- 发现新版本时，可在「设置 → 通用 → 关于」查看更新说明。说明会跟随界面语言显示简体中文或英文。
- 只有一个新版本时直接显示更新内容。跨多个版本升级时，默认显示最新版，可切换标签逐版查看。长说明支持滚动阅读。
- 可选择稍后提醒或跳过本次更新。即使正在阅读旧版本的说明，下载、安装和跳过操作也始终针对最新可用版本。
- Windows 和 macOS 默认在启动时及之后每两小时检查更新。可在「关于」中关闭自动检查，随时手动检查。
- macOS 使用 Sparkle 2 校验 Ed25519 签名的更新源，可在应用内下载完整 DMG 或差分更新并重启完成安装。

### English

#### Added

- When an update is available, read the release notes in Settings → General → About. Notes appear in English or Simplified Chinese to match the app language.
- A single update shows its notes directly. If you've missed several versions, the latest opens first. Switch tabs to read each version’s changes and scroll through longer notes.
- Choose Remind Me Later or skip this update. Download, install, and skip always apply to the latest available version, even when you’re reading older notes.
- On Windows and macOS, wdrop checks for updates at startup and every two hours by default. You can turn off automatic checks in About and check manually at any time.
- macOS uses Sparkle 2 to verify the Ed25519-signed update feed, download a full DMG or delta update in the app, and restart to install it.

## 1.5.3 - 2026-12-28

### 简体中文

#### 改进

- 底部栏从屏幕下方滑入，收起途中再次唤出时，会从当前位置平滑返回。
- 卡片悬停、按下、选中和多选时的反馈更清晰。用方向键连续选卡时，卡片区会平滑滚动，让当前卡片保持可见。
- 切换剪贴板、暂存和库时，选中胶囊会跟随标签滑动。选择或清除筛选条件后，新结果整体淡入。
- 优化了搜索框、文件堆、拖放目标、预览、管理窗口侧栏和设置控件的过渡效果。
- 界面动效跟随 macOS 和 Windows 的系统动画偏好。开启减弱动态效果后，主要过渡改用淡变或即时切换。

### English

#### Improved

- The bottom panel slides up from the screen edge. Reopen it while it’s closing and it smoothly reverses direction.
- Cards give clearer feedback when you hover, press, select, or select multiple items. Arrow-key navigation scrolls smoothly to keep the current card in view.
- The selection indicator slides between Clipboard, Shelf, and Library. New results fade in together when you apply or clear a filter.
- Refined transitions for search, file stacks, drop targets, previews, the management sidebar, and settings controls.
- The interface follows system motion preferences on macOS and Windows, using fades or immediate changes when motion is reduced.

## 1.5.2 - 2026-12-27

### 简体中文

#### 新增

- 新增局域网同步（默认关闭）：在「设置 → 剪贴板 → 局域网同步」开启后，可与配对设备共享新增的非敏感剪贴板内容（文本、图片及单个文件），在 wdrop 中主动复制共享条目时同步到在线配对设备的剪贴板。首次连接需双端核对验证码确认授权。跨网络换网与睡眠唤醒场景仍在持续验证中。
- macOS、Windows 和 Linux 统一使用同一套 SF Symbols 界面功能图标，空心和实心状态、图标颜色与字重在各平台保持一致。
- 局域网同步设置页补齐了网络接口、配对确认和设备状态等图标。

#### 改进

- 图片预览窗口的缩放、棋盘格和选文本按钮统一使用与界面一致的矢量图标。
- macOS 权限引导卡片和拖放目标视图使用与 GPUI 界面一致的共享图标，颜色跟随系统外观。

### English

#### Added

- Added LAN sync (off by default): turn it on in Settings → Clipboard → LAN Sync to share new non-sensitive clipboard items (text, images and single files) with paired devices. Actively copying a shared item in wdrop also updates online paired devices’ clipboards. First-time pairing requires both devices to confirm the same verification code. Roaming across networks and sleep/wake transitions are still being verified.
- macOS, Windows and Linux now render interface functional icons from one shared set of SF Symbols vector assets, keeping outline/filled states, tint colors and weights consistent across platforms.
- Added icons for network interfaces, pairing confirmations and device status in LAN sync settings.

#### Improved

- Image preview controls (zoom, transparency grid and text selection) now use vector icons matching the rest of the interface.
- macOS permission guide cards and drop target views use shared vector icons with appearance-aware colors.

## 1.5.1 - 2026-12-25

### 简体中文

#### 新增

- 图片预览支持直接选择和复制图中文字。Windows 使用本机 OCR，识别语言取决于系统已安装的语言包。

#### 修复

- 修复较旧系统 SQLite 上的识别记录迁移失败问题。

### English

#### Added

- Image previews support selecting and copying text directly. Windows uses on-device OCR and depends on the OCR languages installed on the system.

#### Fixed

- Fixed recognition-record migration failures on older system SQLite versions.

## 1.5.0 - 2026-12-25

### 简体中文

#### 新增

- Windows x64 安装包会一起安装 wdrop 和 MCP 助手。可从系统托盘打开 wdrop，使用剪贴板历史、暂存架和资料库。
- Windows 版可在「设置 → 通用」中手动检查更新或关闭自动检查。发现新版本后，可立即安装、稍后提醒或跳过此版本。

#### 改进

- macOS 版支持 Apple 芯片和 Intel 芯片，沿用原有资料库。临时签名版可从「设置 → 通用」打开 GitHub 发布页，手动下载更新。
- Windows 版后台检查发现新版时，底部栏的更多按钮会显示红点。安装更新前，wdrop 会暂停 Agent 访问并等待文件操作完成。
- 拖动放大的图片时停在边缘，点击图片后仍可用缩放快捷键。

### English

#### Added

- The Windows x64 installer includes wdrop and its MCP helper. Open wdrop from the system tray to access clipboard history, Shelf and Library.
- On Windows, check for updates manually or turn off automatic checks in Settings → General. When an update is available, install it, ask for a reminder or skip that version.

#### Improved

- The macOS app runs on Apple silicon and Intel Macs and keeps your existing Library. In the ad-hoc build, open GitHub Releases from Settings → General to download updates.
- On Windows, a red dot on the Sheet’s More button signals a new version. Before installing, wdrop pauses Agent access and waits for file operations to finish.
- Dragging a zoomed image stops at its edges. Zoom shortcuts keep working after you click an image.

## 1.4.3 - 2026-12-14

### 简体中文

#### 新增

- 在动图上悬停 1 秒或按空格查看即可播放
- 首次启动和设置中新增可跳过的完全磁盘访问权限引导

#### 修复

- 图片扩展名有误时也能显示缩略图

### English

#### Added

- Hover for one second or press Space to play animated images
- Optional Full Disk Access guidance is available at first launch and in Settings

#### Fixed

- Thumbnails now appear even when image files have the wrong extension

## 1.4.2 - 2026-12-10

### 简体中文

#### 修复

- 没有使用 wdrop 时，不再一直占用较多 CPU

### English

#### Fixed

- wdrop no longer uses noticeable CPU while idle

## 1.4.1 - 2026-12-10

### 简体中文

#### 改进

- 重新打开图片时缩略图显示更快，闲置时占用内存更少
- 内容很多时，分类列表和批量操作响应更快
- 剪贴板图片的缩略图会缓存在本机，最多占用 64 MB，可随时清理

#### 修复

- macOS 26 上清空搜索后，卡片可以正常拖出和双击粘贴
- macOS 26 上再次新建集合时，可以直接输入名称
- 拖着内容移出底部栏又马上移回时，可以正常投放

### English

#### Changed

- Image thumbnails reopen faster, and wdrop uses less memory when idle
- Category lists and batch actions respond faster with large collections
- Thumbnails of clipboard images are cached on your Mac, up to 64 MB, clearable anytime

#### Fixed

- Cards can be dragged out and double-clicked to paste after clearing a search on macOS 26
- You can type a name right away when creating another collection on macOS 26
- Dropping works when you drag out of the Sheet and right back in

## 1.4.0 - 2026-12-09

### 简体中文

#### 新增

- 支持 macOS 14 Sonoma 及更高版本

#### 改进

- 优化管理窗口工具栏按钮与搜索框比例
- 新建和编辑文本时改用系统原生滚动条

### English

#### Added

- wdrop now runs on macOS 14 Sonoma and later

#### Changed

- Refined management window toolbar button and search field proportions
- Text entry now uses the native overlay scrollbar

## 1.3.12 - 2026-12-08

### 简体中文

#### 改进

- 正式开源发布，软件更新源迁移至开源仓库（`yepyeel/wdrop`）
- 开源构建默认支持本地免证书签名，降低从源码构建门槛

### English

#### Changed

- Open-source release with software updates now hosted on `yepyeel/wdrop`
- Default ad-hoc signing for frictionless builds from source

## 1.3.11 - 2026-12-04

### 简体中文

#### 修复

- 从「设置」切回「内容管理」时，切换滑块不再卡顿

### English

#### Fixed

- The switcher slider no longer stutters when returning to Content from Settings

## 1.3.10 - 2026-11-30

### 简体中文

#### 改进

- 查看富文本时，行内代码显示圆角灰底
- 查看文字时，字数和复制按钮改为底部悬浮胶囊，复制后大小不再跳动

#### 修复

- 从「设置」切回「内容管理」时，标题栏不再闪动

### English

#### Changed

- Inline code in rich text now has a rounded gray background
- Character count and Copy now float in a capsule when viewing text, with no size jump after copying

#### Fixed

- The title bar no longer flickers when switching from Settings to Manage

## 1.3.9 - 2026-11-27

### 简体中文

#### 改进

- 查看窗口的「用默认 App 打开」按钮不再显示两层轮廓
- 查看窗口按原格式显示富文本，包括网页复制的内容
- 底部栏多选条改用中性灰底，已选数量更醒目

#### 修复

- 粘贴为纯文本和搜索时，不再漏掉随附件或图片一起复制的文字

### English

#### Changed

- The Open with Default App button in the View window no longer shows a double outline
- The View window now shows rich text in its original formatting, including copied web content
- Sheet selection bar now uses a neutral gray style with a clearer count

#### Fixed

- Plain text paste and search no longer miss text copied with attachments or images

## 1.3.8 - 2026-11-25

### 简体中文

#### 改进

- 改进底部栏多选条样式，快捷键提示和悬停反馈更清晰

### English

#### Changed

- Refined the Sheet multi-select bar with cleaner shortcuts and hover highlights

## 1.3.7 - 2026-11-24

### 简体中文

#### 改进

- 底部栏多选时的快捷键提示更清晰

### English

#### Changed

- Keyboard shortcuts are easier to read when selecting multiple items in the Sheet

## 1.3.6 - 2026-11-24

### 简体中文

#### 新增

- 管理窗口新增筛选菜单、空格查看、预览面板和底部批量操作栏
- 存储空间页新增清理缓存按钮，点击最大条目可直接预览

#### 改进

- 独立查看新增色值对比度、网页详情、长文复制和图片透明底切换
- 改进彻底删除确认、Agent 授权范围倒计时和首次引导完成页
- 改进底部栏多选条、顺序角标、文件堆样式、投放底栏与标签栏

### English

#### Added

- Added filters, Space preview, a preview pane, and a selection bar in Management
- Clear thumbnail and expired export caches from Storage, and preview largest items

#### Changed

- Enhanced item viewer with color contrast, link details, full-text copy, and transparency toggle
- Improved destructive confirmations, Agent approval scope and countdown, and onboarding finish screen
- Refined Sheet multi-select bar, order badges, stack styling, drop footer, and tabs

## 1.3.5 - 2026-11-20

### 简体中文

#### 修复

- 底部栏两侧的阴影现在能完整显示

### English

#### Fixed

- The shadow now extends fully along both sides of the Sheet

## 1.3.4 - 2026-11-20

### 简体中文

#### 修复

- 在底部栏搜索框中，⌘⌫ 和 ⌘Z 只编辑搜索词

### English

#### Fixed

- ⌘⌫ and ⌘Z now edit only the search text in the Sheet search field

## 1.3.3 - 2026-11-11

### 简体中文

#### 改进

- 从左上角主菜单打开底部栏、进入设置或检查更新

### English

#### Changed

- Open the Sheet, access settings, or check for updates from the macOS app menu

## 1.3.2 - 2026-11-10

### 简体中文

#### 改进

- 重新设计管理窗口侧边栏和设置页，存储空间按区域和类型显示占比

### English

#### Changed

- Redesigned the management window sidebar and Settings pages, with usage breakdown in Storage

## 1.3.1 - 2026-11-09

### 简体中文

#### 改进

- 点击整行标题即可展开或收起 Agent 权限和排除名单

### English

#### Changed

- Expand or collapse Agent permissions and exclusions by clicking anywhere on their heading rows

## 1.3.0 - 2026-11-09

### 简体中文

#### 新增

- Agent 接入可一键配置、逐个授权读写并撤销会话权限

### English

#### Added

- Configure MCP clients in one click, authorize agents individually, and revoke access for active sessions

## 1.2.5 - 2026-11-09

### 简体中文

#### 改进

- 管理窗口列表显示剪贴板图片时占用更少内存
- 预览含多种格式的图片和富文本时占用更少内存
- 底部栏显示大量长文本时占用更少内存

#### 修复

- 编辑卡片开着时，点击底部栏以外区域不再无法收起底部栏
- 管理窗口的文字卡片不再把组合表情算成多个字

### English

#### Changed

- The management window uses less memory when listing clipboard images
- Image and rich text previews use less memory when items contain multiple formats
- The Sheet uses less memory when showing many long text entries

#### Fixed

- The Sheet now closes on outside clicks while an edit card is open
- Text cards in the management window count each combined emoji as one character

## 1.2.4 - 2026-11-08

### 简体中文

#### 改进

- 查看改为独立窗口，支持图片缩放、平移和文字选择

#### 修复

- 运行中的应用不再显示旧图标
- 反复查看图片后，内存占用不再持续增加

### English

#### Changed

- View items in an independent window with image zoom, pan, and text selection

#### Fixed

- The running app no longer shows an outdated icon
- Repeated image previews no longer keep increasing memory use

## 1.2.3 - 2026-11-07

### 简体中文

#### 改进

- 重开底部栏同一标签时保留搜索和筛选
- 底部栏和管理窗口关闭30秒后自动回收内存

### English

#### Changed

- Reopening the same Sheet tab preserves your search and filters
- Memory is reclaimed 30 seconds after closing both windows

## 1.2.2 - 2026-11-07

### 简体中文

#### 改进

- 待保存的剪贴板内容可临时存盘，保存失败可重试
- 底部栏内容较多时，搜索结果切换更顺畅

#### 修复

- 减少长时间使用的内存占用，关闭图片预览后及时释放
- 部分截图中的中文不再因文字识别错误而搜不到

### English

#### Changed

- Pending clipboard items can be stored temporarily on disk and retried if saving fails
- Smoother search result changes in the Sheet with many items

#### Fixed

- Reduced memory use during extended use and released images when closing previews
- Chinese text in some screenshots is now searchable despite recognition errors

## 1.2.1 - 2026-11-06

### 简体中文

#### 改进

- 应用图标弧线和阴影更清晰，点阵更柔和

### English

#### Changed

- App icon curves and shadows are clearer, with a softer dot pattern

## 1.2.0 - 2026-11-06

### 简体中文

#### 新增

- 通用设置可显示或隐藏菜单栏图标，隐藏后再次打开应用可恢复

### English

#### Added

- Hide the menu bar icon in General settings, then reopen wdrop to access the toggle

## 1.1.0 - 2026-11-06

### 简体中文

#### 改进

- 应用和菜单栏换用弧口口袋图标
- 敏感内容隐藏时，卡片名称统一打码
- 自动检查更新间隔缩短为每 2 小时
- 版本后的次数重新计数，首次不显示括号

### English

#### Changed

- App and menu bar icons now use the curved pocket design
- Card titles are now masked whenever sensitive content is hidden
- Automatic update checks now run every 2 hours
- Version counters restart for each version, with no parentheses on the first build

## 1.0.4 - 2026-11-05

### 简体中文

#### 新增

- 集合可以设置颜色，库中属于集合的卡片头部显示该颜色
- 库和剪贴板中的文字、富文本、链接、颜色可以修改内容
- 「库」菜单可以新建集合
- 库中可以新建文本，入口在「库」菜单和管理窗口工具栏

#### 改进

- 库中的卡片不再显示来源 App 图标
- 钉住到库的内容按加入库的时间排序，卡片显示加入时间
- 重命名后卡片头部显示新名称

#### 修复

- 开启获取链接标题之前的链接，粘贴或钉住后不再联网获取

### English

#### Added

- Collections can have a color, shown on the header of their cards in the Library
- Text, rich text, links and colors in the Library and Clipboard can be edited
- New collections can be created from the Library menu
- New text can be added to the Library from its menu or the management window

#### Changed

- Cards in the Library no longer show the source app icon
- Items pinned to the Library are sorted and dated by when they were added
- A renamed item now shows its new name in the card header

#### Fixed

- Links copied before title fetching was enabled are no longer fetched after pasting or pinning

## 0.1.3 - 2026-11-05

### 简体中文

#### 新增

- 新增类目列表和模型页，可自定义类目并手动整理类目
- 确认「整理类目」后，会把最多 60 个条目的摘要发给通用模型

#### 改进

- 智能分类默认不再包含剪贴板，钉住到库的条目按库的范围分类

### English

#### Added

- Added Category List and Models pages, with custom categories
- Suggest Categories sends up to 60 item summaries to your general model

#### Changed

- Smart classification no longer includes the clipboard by default; pinned items follow the Library setting

## 0.1.2 - 2026-11-05

### 简体中文

#### 新增

- 智能分类设置新增「打开控制台」，可在浏览器中管理 API Key 和账单

#### 改进

- 精简设置页：已有条目的分类操作收成一行，检查更新移到版本号旁
- 默认开启自动检查更新，可在「通用」设置中关闭

#### 修复

- 智能分类的「高级」现在点整行都能展开收起
- 剪贴板图片在列表和存储空间页不再显示空名称

### English

#### Added

- Added Open Console to Smart Categories settings for managing API keys and billing

#### Changed

- Tidied Settings: existing-item actions fit on one row and Check for Updates sits beside the version
- Update checks are now on by default and can be turned off in General settings

#### Fixed

- Advanced in Smart Categories settings now expands when you click anywhere on its row
- Clipboard images no longer appear with a blank name in lists and Storage

## 0.1.1 - 2026-11-04

### 简体中文

#### 改进

- 管理窗口改为在「内容管理」和「设置」之间切换，侧边栏只显示当前区域
- 设置按用途分组，智能分类的高级选项默认收起

### English

#### Changed

- The management window now switches between Manage and Settings, with a focused sidebar
- Settings are grouped by purpose, and advanced Smart Categories options start collapsed

## 0.1.0 - 2026-11-04

### 简体中文

#### 新增

- 第一个公开版本

### English

#### Added

- First public release
