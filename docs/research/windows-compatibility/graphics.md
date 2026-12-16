# Windows 11 x64 的 GPUI 图形启动条件

> 2026-12-15 静态核查。GPUI 0.2.2 缓存包的 SHA-256 与锁文件一致，源码行号对应发布包。[Cargo.toml 26](../../../Cargo.toml#L26) · [Cargo.lock 2268–2271](../../../Cargo.lock#L2268-L2271)

## 设备选择与首窗

**源码事实**　GPUI 创建 `IDXGIFactory6`，按 `EnumAdapters` 顺序探测。探测失败继续枚举，选中首个通过者后再创建设备和上下文。正式创建失败直接返回错误。每次 `D3D11CreateDevice` 都要求 BGRA 支持，一次传入功能级别 11.1、11.0、10.1，按序尝试。还须查得计算着色器及原始、结构化缓冲区支持位为真，该能力在 10.1 上可选。[创建 51–80](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs#51) · [筛选 109–197](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs#109) · [级别顺序](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nf-d3d11-d3d11createdevice) · [能力位](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ns-d3d11-d3d11_feature_data_d3d10_x_hardware_options)

**软件路径**　DXGI 可枚举提供 WARP 的 Microsoft Basic Render Driver。显示驱动停用时还可能出现同名、带输出且无软件标志的主适配器。GPUI 传入具体适配器和 `D3D_DRIVER_TYPE_UNKNOWN`，未过滤软件标志，也没有显式 WARP 重试。软件设备须经同一筛选。首窗默认使用合成交换链。微软注明该接口不支持软件驱动，举例为 `REFERENCE`，未单列 WARP。设置 `GPUI_DISABLE_DIRECT_COMPOSITION=1` 可改走 HWND 交换链，仍使用原选定设备。[DXGI 枚举](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/d3d10-graphics-programming-guide-dxgi#new-info-about-enumerating-adapters-for-windows-8) · [枚举顺序](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-createdxgifactory1) · [设备参数 123–174](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs#123) · [变量名 29](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#29) · [开关 138–139](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs#138) · [分支 655–672](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#655) · [交换链 1021–1075](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#1021) · [微软限制](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgifactory2-createswapchainforcomposition)

**规划推断**　桌面研究第 21 行的级别顺序正确。“无合格适配器”应涵盖软件候选。平台启动要求设备与文字系统初始化成功。10.1 是探测下限，首窗可用还须成功创建渲染器并呈现首帧。现有证据不足以把物理显卡列为安装硬前提或承诺 WARP 回退。[桌面研究](desktop.md#构建与渲染) · [渲染器 126–156](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#126) · [呈现 203–207](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#203)

## 失败时的可见结果（源码事实）

- OLE、DirectX 或 DirectWrite 初始化返回错误时，GPUI 尚未创建消息窗口。GPUI 调用原生 `MessageBoxW` 请求显示“Failed to launch”，返回后 `unwrap` 触发 panic，此时没有应用主窗。[初始化 90–130](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs#90) · [错误分支 154–161](https://docs.rs/crate/gpui/0.2.2/source/src/platform.rs#154) · [原生框 194–203](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/util.rs#194)
- 首窗渲染器在 `WM_NCCREATE` 期间创建。失败时窗口尚未显示，`open_window` 返回错误，提示取决于调用方。窗口建成后的绘制错误只记日志。[渲染器 108–109](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#108) · [创建 1171–1187](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#1171) · [显示 456–478](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#456) · [返回 943–975](https://docs.rs/crate/gpui/0.2.2/source/src/app.rs#943) · [绘制 844–846](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/window.rs#844)
- 运行中，垂直同步线程通过 `GetDeviceRemovedReason` 检出设备丢失后等待 350 毫秒，设备、文字系统和窗口渲染器各自每轮最多尝试重建 5 次，间隔 100 毫秒。耗尽尝试的回调只记错误。设备重建全失败后仍会打印成功日志，把旧设备传给文字系统和各窗口。[检测 240–260](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs#240) · [重试 23–41](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs#23) · [重建与通知 1022–1094](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs#1022) · [文字系统 1218–1230](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/direct_write.rs#1218) · [渲染器 209–224](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#209)

## 最小实机验证（待测）

1. 发布版在正常硬件和仅软件渲染环境冷启动，记录最终适配器、输出、软件标志、功能级别及首帧。软件环境再切换合成开关复测。[软件标志 579–605](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_renderer.rs#579)
2. 分别模拟 10.1 能力位缺失后仍有候选、全部候选失败和首窗交换链失败，核对换卡、弹框、可见窗口及进程状态。
3. 在装有图形工具的硬件测试机触发驱动重置，检查已有窗口的文字重绘、交互及新窗口首帧。[微软设备丢失测试](https://learn.microsoft.com/en-us/windows/uwp/gaming/handling-device-lost-scenarios)
