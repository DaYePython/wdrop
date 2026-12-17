# GPUI 0.2.2 在 Windows 11 x64 上的桌面交互

> 2026-12-15 静态核查，2026-12-17 补充本机源码构建结果。源码位置对应 wdrop 的 Rust/GPUI 迁移工作区。Windows 实机交互结果仍待补。

工作区指定 Rust 1.89、GPUI 0.2.2，启用 `font-kit` 和 `windows-manifest`。缓存包与锁文件校验值一致。Windows 后端按编译目标启用。 `Cargo.toml:16` `Cargo.toml:26` `Cargo.lock:2268-2271` [平台入口](https://docs.rs/crate/gpui/0.2.2/source/src/platform.rs#154)

## 当前构建状态

wdrop 已能在 Windows 11 x64 上使用 `x86_64-pc-windows-gnu` 和 MinGW-w64 编译，工作区测试通过。AppKit、Security 和 Quartz 依赖已限制在 macOS 目标；非 macOS 平台使用通用剪贴板、凭据、图片和回收站后端。详见 [源码构建状态](implementation-status.md)。

非 macOS 平台层仍保留原生集成 stub：系统托盘、托盘菜单、Quick Look、登录启动、更新检查、应用图标和部分原生菜单/弹窗。它们会让应用通过编译和现有测试，但还不能替代 Swift 桌面体验。

构建使用 GPUI 的 Windows 清单。Debug 版运行时编译 HLSL；Release 版需要 `fxc.exe`，可放在 `GPUI_FXC_PATH`、`PATH` 或 Windows SDK 的固定路径。持久化层的锁、目录同步、排他改名和回收站调用已按平台拆分。

## 构建与渲染

按 `x86_64-pc-windows-msvc` 核查，需 C++ 桌面生成工具和 Windows SDK。Mac 交叉编译会跳过 GPUI 限定在 Windows 主机执行的着色器生成步骤。[Rust 目标](https://doc.rust-lang.org/rustc/platform-support/windows-msvc.html) · [工具链](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup) · [SDK](https://learn.microsoft.com/en-us/windows/apps/windows-sdk/) · [主机判断](https://docs.rs/crate/gpui/0.2.2/source/build.rs#24) · [Cargo 条件编译](https://doc.rust-lang.org/cargo/reference/build-scripts.html)

默认调试版运行时从源码目录编译 HLSL。默认发布构建用 `fxc.exe` 预编译，依次查找 `GPUI_FXC_PATH`、PATH 和固定 SDK 路径，缺失即失败。[调试着色器](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#1491) · [发布构建](https://docs.rs/crate/gpui/0.2.2/source/build.rs#257) · [查找顺序](https://docs.rs/crate/gpui/0.2.2/source/build.rs#329)

启动需初始化 OLE、DirectX 和 DirectWrite。D3D11 依次请求 11.1、11.0、10.1 功能级别，还要求计算着色器及原始、结构化缓冲区支持。该能力在 10.1 上可选，无合格适配器会启动失败。[初始化](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs#90) · [设备筛选](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs#123) · [微软功能定义](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ns-d3d11-d3d11_feature_data_d3d10_x_hardware_options)

## 底部栏、输入与系统入口

**焦点**　底部栏要求不抢焦点且能直接搜索。AppKit 负责在指针所在屏显示并指定键盘响应视图。 `README.zh-CN.md:57-59` `rust-app/crates/wdrop-platform-macos/src/macos.rs:51-71`

Windows 的 `PopUp` 使用 `WS_EX_TOOLWINDOW`，未设 `WS_EX_NOACTIVATE`。创建时读取 `show`，忽略 `focus`。应用级激活和隐藏为空实现。窗口激活会设置焦点、模拟 Alt 并请求前台，系统仍可拒绝。[窗口创建](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#394) · [样式](https://learn.microsoft.com/en-us/windows/win32/winmsg/extended-window-styles) · [应用](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs#368) · [窗口激活](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#690) · [前台限制](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setforegroundwindow)

**中文输入**　GPUI 为焦点控件登记输入处理器，按光标坐标放置候选窗，分别处理预编辑和上屏文本。底部栏聚焦时也将输入交给搜索框，组词时跳过面板按键处理。 `rust-app/crates/wdrop-ui/src/sheet_view.rs:187-198` `rust-app/crates/wdrop-ui/src/text_input.rs:668-752` `rust-app/crates/wdrop-ui/src/lib.rs:423-426` [焦点检查](https://docs.rs/crate/gpui/0.2.2/source/src/window.rs#3400) · [输入法处理](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/events.rs#616) · [组合消息](https://learn.microsoft.com/en-us/windows/win32/intl/wm-ime-composition)

**快捷键**　搜索框的 `cmd` 对应 Win 键。底部栏遇到 Ctrl 提前返回，Ctrl+F 无法触发现有搜索分支。 `rust-app/crates/wdrop-ui/src/text_input.rs:130-140` `rust-app/crates/wdrop-ui/src/lib.rs:444-449` [解析](https://docs.rs/crate/gpui/0.2.2/source/src/platform/keystroke.rs#152) · [修饰键](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/events.rs#1480)

**全局热键与托盘**　热键随 Mac 状态项安装。Windows 端仍是内存状态 stub，尚未调用 `RegisterHotKey` 或 `Shell_NotifyIconW`；托盘图标、菜单和全局唤出待接入。可用 `RegisterHotKey` 注册，由窗口或线程接收 `WM_HOTKEY`，已占用组合通常注册失败，Win 组合由系统保留。`Shell_NotifyIconW` 可添加图标，窗口接收回调，用户可隐藏图标。 `rust-app/crates/wdrop-platform-macos/src/status.rs:342-369` [热键注册](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey) · [托盘](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shell_notifyiconw) · [回调](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-notifyicondataw) · [任务栏设置](https://support.microsoft.com/zh-cn/windows/experience/personalization/customize-the-taskbar-in-windows)

**多屏**　GPUI 可枚举屏幕，默认选主屏。边界取整屏 `rcMonitor`，工作区另见 `rcWork`，副屏坐标可为负。后端处理缩放变化与拔屏。工作区已启用 `windows-manifest`，仍需核对成品的逐屏 DPI 感知。 `Cargo.toml:26` [选屏](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#414) · [边界](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/display.rs#35) · [工作区](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-monitorinfo) · [跨屏处理](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/events.rs#775) · [清单开关](https://docs.rs/crate/gpui/0.2.2/source/build.rs#257) · [逐屏声明](https://docs.rs/crate/gpui/0.2.2/source/resources/windows/gpui.manifest.xml#5) · [DPI 条件](https://learn.microsoft.com/en-us/windows/win32/hidpi/wm-dpichanged)

**拖放**　GPUI 窗口从 `CF_HDROP` 提取已有文件路径并返回 `DROPEFFECT_COPY`。此路径未覆盖纯文本、虚拟文件、全局摇动和托盘投放。状态项投放依赖 AppKit。跨应用拖出还需数据对象和拖动源。 `rust-app/crates/wdrop-platform-macos/src/status/drop_mode.rs:448-474` [拖入](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#880) · [文件格式](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard) · [拖出](https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-dodragdrop)

## Windows 11 x64 实机待验

静态核查和本机源码构建已完成，以下场景仍需真实键鼠。

- 从记事本用实体键盘唤出，直接打拼音。分别用空格选词、回车保留字母、Esc 取消，检查首字、候选窗位置、误粘贴和收起后插入点。中途切窗再核对接收方。[微软拼音](https://support.microsoft.com/zh-cn/windows/hardware/input-devices/microsoft-simplified-chinese-ime)
- 让其他应用占用热键，核对冲突反馈。改键后长按，检查菜单打开或托盘隐藏时的唤出次数。
- 启动发布版，记录显卡、驱动和首帧。在 100% 和 150% 双屏分别唤出，切换任务栏自动隐藏和全屏，再拔副屏，检查贴边与点按。
- 从资源管理器拖入多个测试文件，再试文本与虚拟附件。分别松手和取消，核对原件与导入次数。
