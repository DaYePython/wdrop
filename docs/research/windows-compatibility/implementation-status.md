# Windows 11 x64 源码构建状态

> 2026-12-17 本机核查。Windows 11 x64，`x86_64-pc-windows-gnu`，MinGW-w64。原版 Swift 版行为仍是首要基线；本文只记录源码移植和本机验证，不代表 P0 真机验收通过。

## 已完成的平台拆分

- macOS 专属依赖和 AppKit、Security、Quartz 调用已按 `target_os = "macos"` 隔离，Windows 和 Linux 不再直接依赖 `objc2` 运行时。
- 通用平台层使用 `arboard` 读写剪贴板，`keyring` 访问系统凭据，`image` 解码常见图片，`open` 打开外部目标，`trash` 移入系统回收站。
- Windows 偏好保存到 `%APPDATA%\wdrop\rust-dev.json`；默认数据目录为 `%LOCALAPPDATA%\wdrop-rust-dev`，与 macOS 的 `~/Library/Application Support/wdrop-rust-dev` 分开。
- 持久化层使用跨平台锁文件和目录同步；待处理清单按平台编码路径（Unix 原始字节、Windows UTF-16LE），Windows 排他改名使用 `MoveFileExW`，恢复发布文件使用卷内文件 ID。
- Windows 盘符根不存在时按卷离线处理，保留原件和共享附件，等待重新连接后重试。
- HTML 纯文本提取在非 macOS 平台使用纯 Rust 实现，保留 `<pre>` 空白、表格单元格分隔和实体解码。
- GPUI 启用 `windows-manifest`，确保 Common Controls 和 DPI 清单进入构建。

## 本机验证

```powershell
$env:PATH = "E:\Scoop\apps\mingw\current\bin;$env:PATH"
Remove-Item Env:Lib -ErrorAction SilentlyContinue
$env:CARGO_TARGET_DIR = "E:\gits\wdrop\target-gnu"
cargo +stable-x86_64-pc-windows-gnu fmt --all -- --check
cargo +stable-x86_64-pc-windows-gnu check --workspace
cargo +stable-x86_64-pc-windows-gnu test --workspace --tests --no-fail-fast
```

以上命令在本次改动后通过。测试包含 domain、persistence 和 UI 的单元测试，以及剪贴板格式、文件生命周期、恢复和迁移等集成测试。macOS 原生 AppKit、Quick Look 和托盘路径仍需在 macOS CI 或真机回归。

## 仍是 stub 的原生机能

- 系统托盘、托盘菜单和全局热键注册已接入，仍需真机回归。
- Quick Look；非 macOS 的 `toggle_preview` 当前不显示预览。
- 登录启动、更新检查、应用图标安装、权限引导和部分原生弹窗/菜单。
- Finder 式原生拖出、状态项投放和窗口级平台操作。

Windows 已接入 OLE 文件投放、全局鼠标晃动唤出和 SendTo 入口。发布前仍需按 [验收矩阵](acceptance.md) 在 Windows 11 x64 真机执行 P0/P1，并完成 MSIX 打包、签名和安装/升级验证。
