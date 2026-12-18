# wdrop Rust 开发指南

本指南适用于 `rust-app/` 及其子目录。工作区由仓库根目录的 [Cargo.toml](../Cargo.toml) 管理，共用根目录的 `Cargo.lock`。

## 工作区与依赖方向

下表列出 9 个成员的职责和项目内直接依赖。应用通过 Cargo 的目标依赖表选择当前系统的后端。

| 成员 | 职责 | 项目内依赖 |
| --- | --- | --- |
| `wdrop` | [程序入口](app/src/main.rs) 解析启动参数和环境变量，传递 `LaunchOptions` | `wdrop-ui` |
| `wdrop-ui` | GPUI 底部栏、管理窗口、设置、录制和后台服务 | `wdrop-domain`、`wdrop-persistence`、`wdrop-platform` |
| `wdrop-domain` | 业务模型、偏好默认值、`Representation` 和 `ClipboardSnapshot` | 无 |
| `wdrop-persistence` | SQLite、文件生命周期、暂存和恢复 | `wdrop-domain` |
| `wdrop-platform-api` | 平台能力、事件、操作结果和错误类型 | `wdrop-domain` |
| `wdrop-platform` | 选择后端并向 UI 导出 `Platform`、`CAPABILITIES` 和共享类型 | `wdrop-platform-api`、当前后端，Windows 和 Linux 还依赖 `wdrop-domain` |
| `wdrop-platform-macos` | AppKit 窗口、菜单栏、快捷键、拖放、权限引导和更新 | `wdrop-domain`、`wdrop-platform-api` |
| `wdrop-platform-windows` | Win32 窗口、托盘、快捷键、菜单、图标、剪贴板和登录启动 | `wdrop-domain`、`wdrop-platform-api` |
| `wdrop-platform-linux` | 文本剪贴板读取和能力声明，可脱离 GPUI 单独编译 | `wdrop-domain`、`wdrop-platform-api` |

## 代码放在哪里

- **业务模型**放在领域层。以剪贴板录制为例，后端读取剪贴板并生成 [领域快照](crates/wdrop-domain/src/clipboard.rs)，[UI 服务](crates/wdrop-ui/src/services.rs) 协调录制和写入，存储层负责持久化。
- **平台层与存储层互不依赖**。平台操作需要业务数据时，由 UI 提供数据或回调。例如，`services::drop_collections` 查询集合并转换成 `DropCollection`，原生拖放代码只接收集合数据。
- **文件系统差异**集中在 [存储适配模块](crates/wdrop-persistence/src/filesystem.rs)，包括文件锁、原子重命名、路径编码、卷标识和文件引用。数据库查询和生命周期规则保留在存储业务模块。
- **系统调用**通过 [统一平台入口](crates/wdrop-platform/src/lib.rs) 提供给 UI。UI 业务代码按能力选择行为，卡片媒体、预览和图标等与 GPUI 渲染相关的差异放在 [UI 平台适配模块](crates/wdrop-ui/src/platform.rs) 及其子目录。

## 新增平台能力

1. 在 [公共契约](crates/wdrop-platform-api/src/lib.rs) 定义共享类型和能力字段。三个后端各自通过 `CAPABILITIES` 声明 `Native`、`Fallback` 或 `Unsupported`。
2. 在对应后端实现原生操作，用 Cargo 目标依赖表隔离系统库。Windows 和 Linux 的共享调度放在 `crates/wdrop-platform/src/desktop/`，各自的 GPUI 接入代码分别放在该目录的 `windows.rs` 和 `linux.rs`。
3. UI 在运行时检查权限和实际注册结果。降级时提示用户下一步操作，例如 Windows 和 Linux 复制后提示按 Ctrl+V 粘贴。不支持的入口隐藏或禁用。
4. 在受影响的模块验证正常、降级和不可用三种情况。架构边界或平台支持范围变化时，同步更新本指南。

## 启动与数据保护

- 默认启动使用可写数据目录并显示底部栏。显式指定数据目录时以只读模式打开，命令行路径优先于 `WDROP_DATA_DIRECTORY`。`--` 后的参数按路径解析。
- `--autostart` 跳过首次使用引导，在可写模式下按偏好录制并运行后台服务。托盘不可见且没有成功注册的全局快捷键时显示底部栏，确保用户能打开应用。
- [Windows 登录启动](crates/wdrop-platform-windows/src/login.rs) 仅管理当前用户 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `wdrop-rust-dev` 值。启动命令使用带引号的可执行文件绝对路径和 `--autostart`。注册表测试使用临时子键。

## 验证改动

在仓库根目录或 `rust-app/` 执行。可先用 `cargo test --locked -p 包名` 验证受影响的包，再按改动范围构建应用和检查工作区。

```sh
cargo build --locked -p wdrop
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets --all-features
cargo test --locked --workspace --all-features
```

工作区检查只覆盖当前编译目标启用的代码。验证 macOS 原生示例时，在 macOS 上启用 `native-smoke`。安装 Linux 目标后，可单独检查 Linux 后端。

```sh
cargo check --locked --target x86_64-unknown-linux-gnu -p wdrop-platform-linux --all-targets
```

Linux 桌面集成尚未完成。独立后端检查不覆盖 GPUI 桌面入口、托盘或全局快捷键。
