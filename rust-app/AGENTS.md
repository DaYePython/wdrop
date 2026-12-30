# wdrop Rust 开发指南

本指南适用于 `rust-app/` 及其子目录。工作区由仓库根目录的 [Cargo.toml](../Cargo.toml) 管理，共用根目录的 `Cargo.lock`。

## 工作区与依赖方向

下表列出 15 个成员的职责和项目内直接依赖。应用通过 Cargo 的目标依赖表选择当前系统的后端。

| 成员 | 职责 | 项目内依赖 |
| --- | --- | --- |
| `wdrop` | [程序入口](app/src/main.rs) 解析启动参数和环境变量，传递 `LaunchOptions` | `wdrop-ui` |
| `wdrop-ui` | GPUI 窗口、设置、录制、审批和后台任务调度 | `wdrop-domain`、`wdrop-persistence`、`wdrop-platform`、`wdrop-agent`、`wdrop-agent-ipc`、`wdrop-agent-protocol`、`wdrop-intelligence`、`wdrop-lan` |
| `wdrop-lan` | 局域网发现、设备配对、加密连接与同步服务状态 | `wdrop-persistence` |
| `wdrop-agent-protocol` | MCP 协议协商、工具定义和消息编解码 | 无 |
| `wdrop-agent-ipc` | Windows 命名管道和 Unix 域套接字 | `wdrop-agent-protocol` |
| `wdrop-agent` | 客户端审批、权限、工具执行、配置和安装包 | `wdrop-agent-protocol`、`wdrop-domain`、`wdrop-persistence` |
| `wdrop-mcp` | MCP 标准输入输出和本地桥接 | `wdrop-agent-ipc`、`wdrop-agent-protocol` |
| `wdrop-intelligence` | 模型、系统凭据、分类队列、建议、用量与链接元数据 | `wdrop-domain`、`wdrop-persistence` |
| `wdrop-domain` | 业务模型、偏好默认值、`Representation` 和 `ClipboardSnapshot` | 无 |
| `wdrop-persistence` | SQLite、局域网同步附加库、文件生命周期、暂存和恢复 | `wdrop-domain` |
| `wdrop-platform-api` | 平台能力、事件、操作结果和错误类型 | `wdrop-domain` |
| `wdrop-platform` | 选择后端并向 UI 导出 `Platform`、`CAPABILITIES` 和共享类型 | `wdrop-platform-api`、当前后端，Windows 和 Linux 还依赖 `wdrop-domain` |
| `wdrop-platform-macos` | AppKit 窗口、菜单栏、快捷键、拖放、权限引导、更新、进程身份与 Vision 识别 | `wdrop-domain`、`wdrop-platform-api`、`wdrop-agent`、`wdrop-agent-ipc` |
| `wdrop-platform-windows` | Win32 窗口、托盘、快捷键、菜单、图标、剪贴板、登录启动、更新重启、进程身份与系统 OCR | `wdrop-domain`、`wdrop-platform-api`、`wdrop-agent`、`wdrop-agent-ipc` |
| `wdrop-platform-linux` | 文本剪贴板、进程身份与本机 Tesseract 识别，可脱离 GPUI 单独编译 | `wdrop-domain`、`wdrop-platform-api`、`wdrop-agent`、`wdrop-agent-ipc` |

## 代码放在哪里

- **业务模型**放在领域层。以剪贴板录制为例，后端读取剪贴板并生成 [领域快照](crates/wdrop-domain/src/clipboard.rs)，[UI 服务](crates/wdrop-ui/src/services.rs) 协调录制和写入，存储层负责持久化。
- **平台层与存储层互不依赖**。平台操作需要业务数据时，由 UI 提供数据或回调。例如，`services::drop_collections` 查询集合并转换成 `DropCollection`，原生拖放代码只接收集合数据。
- **文件系统差异**集中在 [存储适配模块](crates/wdrop-persistence/src/filesystem.rs)，包括文件锁、原子重命名、路径编码、卷标识和文件引用。数据库查询和生命周期规则保留在存储业务模块。
- **系统调用**通过 [统一平台入口](crates/wdrop-platform/src/lib.rs) 提供给 UI。UI 业务代码按能力选择行为，卡片媒体、预览和图标等与 GPUI 渲染相关的差异放在 [UI 平台适配模块](crates/wdrop-ui/src/platform.rs) 及其子目录。
- **交互动效**复用 [motion](crates/wdrop-ui/src/motion.rs) 的时间曲线和按帧刷新。macOS 和 Windows 通过 `Platform::prefers_reduced_motion()` 读取系统偏好，Linux 默认采用减弱动态效果。底栏收起时先释放焦点，退出动画结束再隐藏原生窗口。

## 新增平台能力

1. 在 [公共契约](crates/wdrop-platform-api/src/lib.rs) 定义共享类型和能力字段。三个后端各自通过 `CAPABILITIES` 声明 `Native`、`Fallback` 或 `Unsupported`。
2. 在对应后端实现原生操作，用 Cargo 目标依赖表隔离系统库。Windows 和 Linux 的共享调度放在 `crates/wdrop-platform/src/desktop/`，各自的 GPUI 接入代码分别放在该目录的 `windows.rs` 和 `linux.rs`。
3. UI 在运行时检查权限和实际注册结果。降级时提示用户下一步操作，例如 Windows 和 Linux 复制后提示按 Ctrl+V 粘贴。不支持的入口隐藏或禁用。
4. 在受影响的模块验证正常、降级和不可用三种情况。架构边界或平台支持范围变化时，同步更新本指南。

## 启动与数据保护

- [局域网同步](crates/wdrop-ui/src/lan.rs)仅在数据目录可写且平台支持剪贴板时启动后台服务。同步默认关闭，[服务](crates/wdrop-lan/src/lib.rs)启动时读取开关，开启后才发现设备并监听连接，关闭时释放连接与监听。设置页订阅服务状态并显示故障。
- [同步存储](crates/wdrop-persistence/src/lan.rs)将开关、配对与变更状态保存在独立的 `lan.sqlite` 中。Rust 写连接通过临时触发器跟踪变更，主库沿用 GRDB v20。附加库损坏或只读时跳过跟踪，保留本机录制、查询和清理能力。详见 [ADR 0001](../docs/adr/0001-lan-clipboard-sync.md)。
- 可写模式由主进程托管 Agent，用户确认开启后才绑定本地端点，关闭时释放监听并清除临时会话。外部客户端使用同目录的 `wdrop-mcp`。执行 `Scripts/build-rust-app.sh` 同时构建两个程序，执行 `Scripts/test-rust-bundle.sh` 验证打包结果和 MCP 启动。
- 正文提取、图片识别、链接抓取与分类队列独立运行。图片识别文字仅写入 `recognizedText` 供本地搜索。默认使用系统 OCR；用户可在隐私设置安装 PP-OCRv6 medium 离线包，让搜索索引和图片预览文字选择使用插件。插件识别失败时回退系统 OCR。切换引擎会在后台重识别已有图片，成功写入新结果前保留旧文字。
- MCP 客户端检查在打开 Agent 设置页后于后台执行，配置修改串行处理。保存 Claude Desktop 安装包时由用户选择 `.mcpb` 文件，不自动覆盖下载目录中的文件。
- AI 类目试算遇到连接、限流或服务错误时，可在当前页面继续未完成的请求。已处理结果仅保存在内存中，继续前重新核对授权范围和条目状态。取消、离开页面或更改分类配置会使进度失效。

- 默认启动使用可写资料库。新安装在应用包或可执行文件旁创建 `wdrop-data`（开发版为 `wdrop-rust-dev-data`），安装位置不可写时回退到用户数据目录。升级沿用已有资料库。显式指定数据目录时以只读模式打开，命令行路径优先于 `WDROP_DATA_DIRECTORY`。`--` 后的参数按路径解析。
- 「设置 → 存储空间」支持切换目录和导入导出 `.wdropbackup`。主程序和 MCP 共同读取用户数据目录下的 `.<名称>-location.json`。应用在启动后台服务前完成待执行的迁移或恢复。整库恢复保留本机授权和配对，暂停 Agent 和局域网同步，原库保存在 `SetAside`。只读浏览时可向库外导出。
- [更新服务](crates/wdrop-ui/src/updates.rs)只在可写模式下启动。Windows 和 macOS 默认每两小时检查更新。「设置 → 通用 → 关于」按版本展示中英文更新说明，可关闭自动检查。标签页切换阅读内容，操作始终针对最新可用版本。macOS 发布包使用 Sparkle 2 校验 Ed25519 签名的 appcast，下载完整 DMG 或差分包并在安装前暂停 Agent。Windows 通过 `gpui-updater` 校验安装包的 SHA-256，签名版还校验发布者。安装时取得文件操作独占锁，由安装器一起更新主程序和 MCP 助手，启动失败时恢复访问。Linux 保留不可用接口。
- [正式发布](../README.rust.md#release-the-rust-app)使用 `wdrop` 数据目录。macOS 沿用 `com.yepyeel.wdrop` 偏好域。开发包默认使用 `wdrop-rust-dev`，构建主程序和 MCP 助手时要使用相同的数据目录名。
- `--autostart` 跳过首次使用引导，在可写模式下按偏好录制并运行后台服务。托盘不可见且没有成功注册的全局快捷键时显示底部栏，确保用户能打开应用。
- [Windows 登录启动](crates/wdrop-platform-windows/src/login.rs) 仅管理当前用户 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `wdrop-rust-dev` 值。启动命令使用带引号的可执行文件绝对路径和 `--autostart`。注册表测试使用临时子键。

## 验证改动

在「设置 → 模型」中，决策模型和通用模型均可单独选择 OpenAI Responses。两者的地址、模型名和系统凭据分开保存，不会沿用 Chat Completions 或 Decisions 的密钥。Responses 使用非流式请求并设置 `store: false`。自动分类仅接受当前类目列表中的键和 0 到 1 的置信度，不套用 Jev 的费率。

远程服务器必须用 HTTPS。Responses 和 Chat Completions 允许本机回环 IP 加端口的 HTTP 地址，禁用代理和重定向。本机网关只填根地址时自动使用 `/v1`，也可填写带自定义路径的 API 基地址，不要附加具体请求端点。网关仍可能向远程服务转发数据。

真实联调使用 `cargo run --locked -p wdrop-ui --example model_probe -- <API基地址> <模型名>`，通过标准输入传入一行 API 密钥，不要将其放入参数或仓库。探针仅使用临时库和合成条目，验证模型列表、两种接口、MCP 消息编解码、首次审批、分类队列、双语类目搜索、建议试算与采纳、重新分类、撤权和审计。审批由探针在进程内自动确认；独立进程与标准输入输出链路由 `wdrop-mcp` 集成测试覆盖。此操作会产生真实 API 用量，不随常规测试运行。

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
