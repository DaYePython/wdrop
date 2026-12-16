# Windows 11 x64 桌面集成的系统前提

> 2026-12-15 静态核查。源码位置对应 wdrop 的 Rust/GPUI 迁移工作区（基于 `7e2a557`，含当时的本地改动）。Windows 实机结果待补。

安装完整 MSIX 或注册外部位置包可让桌面应用获得包身份。查询未打包进程的包族名会返回 `APPMODEL_ERROR_NO_PACKAGE`。因此无法用包族名识别所有本机客户端。 [包身份](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/modernize-packaged-apps) · [包族查询](https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-getpackagefamilyname)

## 本地 OCR

Swift 版的截图文字只用于搜索，识别语言包括简体中文、繁体中文和英文。 `Packages/wdropkit/Sources/Extraction/TextRecognizer.swift:5`、`Packages/wdropkit/Sources/Extraction/TextRecognizer.swift:31`

微软仅支持有包身份的桌面应用调用 `Windows.Media.Ocr`。识别可离线进行。`Language.OCR` 按语言单独安装，依赖同语言的基础组件。 [桌面限制](https://learn.microsoft.com/en-us/uwp/api/windows.media.ocr?view=winrt-26100) · [离线识别](https://blogs.windows.com/windowsdeveloper/2016/02/08/optical-character-recognition-ocr-for-windows-10/) · [语言依赖](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/features-on-demand-language-fod?view=windows-11)

用户可在系统设置中添加 OCR 语言包。请求的语言无法匹配本机可用语言时，`TryCreateFromLanguage` 返回 `null`。Windows AI 的 `TextRecognizer` 还要求设备有 NPU 且模型就绪。 [可用语言](https://learn.microsoft.com/en-us/uwp/api/windows.media.ocr.ocrengine.availablerecognizerlanguages?view=winrt-26100) · [创建引擎](https://learn.microsoft.com/en-us/uwp/api/windows.media.ocr.ocrengine.trycreatefromlanguage?view=winrt-26100) · [硬件和模型](https://learn.microsoft.com/en-us/windows/ai/apis/text-recognition)

## 用户凭据

Swift 版按服务把 API 密钥存入钥匙串。 `Packages/wdropkit/Sources/Classification/APIKeyStore.swift:5`

未打包的 Win32 桌面程序也能使用凭据管理器。系统加密保存通用凭据，读取范围取决于当前令牌的登录会话。使用 `CRED_PERSIST_LOCAL_MACHINE` 持久化时，同一用户在本机重新登录仍可读取。条目缺失与会话无凭据集分别返回 `ERROR_NOT_FOUND` 和 `ERROR_NO_SUCH_LOGON_SESSION`。 [凭据保护](https://learn.microsoft.com/en-us/windows/win32/secbp/handling-passwords) · [持久范围](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw) · [读取错误](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credreadw)

DPAPI 的用户范围通常只允许同一用户在原机解密，漫游配置文件是例外。若设置 `CRYPTPROTECT_LOCAL_MACHINE`，本机其他用户也能解密。 [DPAPI 范围](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

## 本机 MCP 与客户端授权

使用 stdio 时，客户端启动 MCP 服务子进程，经标准输入输出交换消息。MCP 的 OAuth 流程面向 HTTP，规范建议 stdio 另行处理授权。2026-07-28 版的 `clientInfo` 由发送方自报且可省略，协议不校验其真实性，不宜据此授权。宿主调用工具前须取得用户明确同意。 [标准流](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) · [授权范围](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) · [身份字段](https://modelcontextprotocol.io/specification/2026-07-28/basic) · [用户同意](https://modelcontextprotocol.io/specification/2026-07-28)

Swift 版的 `wdrop-mcp` 通过本机套接字转发工具调用。主应用校验桥接程序签名，识别启动方，逐次检查授权，写权限不足时返回 `writeNotAllowed`。 `wdrop-mcp/main.swift:12`、`Packages/wdropkit/Sources/Agent/AgentPeerAuthenticator.swift:205`、`Packages/wdropkit/Sources/Agent/AgentAccessService.swift:146`

若客户端依赖包清单声明的执行别名启动桥接程序，用户可在设置中禁用该入口。若桥接程序经 Windows 命名管道连接主应用，可拒绝远程连接，并按登录会话限制访问。管道返回直接连接方的进程号，此处指桥接程序。仅凭该进程号无法确认上游客户端或其读写授权。 [执行别名](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-extensions) · [远程限制](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew) · [访问控制](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights) · [管道对端](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeclientprocessid)

## Rust/Swift 授权基线

Swift 默认关闭 Agent Access，并要求用户阅读数据说明后启用。首次出现的持久客户端须经用户允许或拒绝。全局读取范围默认包含暂存和库，不包含剪贴板；写入默认关闭。用户可在全局设置限制区域、剪贴板时间范围、忽略应用及排除集合。每个持久客户端可进一步缩小读取区域或关闭写入，实际权限取全局与客户端策略的交集。调用开始前和写入提交时都会重新检查授权。[默认值](../../../Packages/wdropkit/Sources/Core/Preferences.swift#L54) · [策略交集](../../../Packages/wdropkit/Sources/Agent/AgentAccessService.swift#L7) · [提交检查](../../../Packages/wdropkit/Sources/Agent/AgentWriteTools.swift#L132)

Swift 先用内核 peer 凭据和签名要求验证 wdrop-mcp 辅助程序，再检查启动程序。签名身份使用 team 和 identifier 建立持久客户端键；共享解释器若能验证实际脚本，则使用脚本身份。无法分辨共享解释器中的具体脚本时，许可绑定到当前辅助进程，并在进程退出或用户撤销时失效。其他可识别但无签名身份的启动程序使用可执行路径作为客户端键。MCP 自报名称仅供显示，不作为授权依据。[认证流程](../../../Packages/wdropkit/Sources/Agent/AgentPeerAuthenticator.swift#L205) · [客户端记录](../../../Packages/wdropkit/Sources/Core/AgentAccessRecords.swift#L16) · [撤销和全局开关](../../../wdrop/App/AgentAccessController.swift#L61)

Swift 设置页提供 Claude Code 与 Codex 的 CLI 配置检查和一键设置，并提供通用 MCP 配置复制和 Claude Desktop 安装器保存。配置路径变化时提示更新，冲突配置不覆盖。Windows 上客户端实际启动链及其身份能力尚未实测。[客户端配置](../../../wdrop/Settings/AgentConnectionSettingsSection.swift#L19) · [配置状态](../../../wdrop/Settings/AgentCLIConfiguration.swift#L14)

## Swift 客户端接入现状

设置页分别提供 Claude Code 与 Codex CLI 的配置检查和一键安装，并显示已配置、路径已变、冲突、CLI 缺失等状态。Claude Desktop 提供 MCPB 安装器保存，其他 MCP 客户端可复制通用 stdio 配置。配置成功只表示客户端命令写入并核验，不代表客户端身份已认证或已获 Agent Access 授权。路径变化提示更新；现有自定义冲突配置不覆盖。依据见 [连接设置页](../../../wdrop/Settings/AgentConnectionSettingsSection.swift#L19) 和 [配置检查](../../../wdrop/Settings/AgentCLIConfiguration.swift#L14)。

Agent Access 默认关闭，首次开启先展示数据说明。首次调用的客户端需要用户允许或拒绝。全局读取范围默认包含暂存和库，不包含剪贴板；写入默认关闭。用户可在全局设置限制区域、剪贴板时间范围、忽略应用及排除集合。每个持久客户端可进一步缩小读取区域或关闭写入，实际权限取全局与客户端策略的交集。调用开始前和写入提交时都会重新检查授权。依据见 [默认权限](../../../wdrop/App/AgentAccessController.swift#L61)、[客户端访问策略](../../../Packages/wdropkit/Sources/Agent/AgentAccessService.swift#L7)、[提交检查](../../../Packages/wdropkit/Sources/Agent/AgentWriteTools.swift#L132)。

Swift 先用内核 peer 凭据和签名要求验证 wdrop-mcp 辅助程序，再检查启动程序。签名身份使用 team 和 identifier 建立持久客户端键；共享解释器若能验证实际脚本，则使用脚本身份。无法分辨共享解释器中的具体脚本时，许可绑定到当前辅助进程，并在进程退出或用户撤销时失效。其他可识别但无签名身份的启动程序使用可执行路径作为客户端键。MCP 自报名称仅供显示，不作为授权依据。依据见 [认证流程](../../../Packages/wdropkit/Sources/Agent/AgentPeerAuthenticator.swift#L205)、[客户端记录](../../../Packages/wdropkit/Sources/Core/AgentAccessRecords.swift#L16)、[撤销和全局开关](../../../wdrop/App/AgentAccessController.swift#L61)。

Swift 设置页提供 Claude Code 与 Codex 的 CLI 配置检查和一键设置，并提供通用 MCP 配置复制和 Claude Desktop 安装器保存。配置路径变化时提示更新，冲突配置不覆盖。Windows 上客户端实际启动链及其身份能力尚未实测。依据见 [客户端配置](../../../wdrop/Settings/AgentConnectionSettingsSection.swift#L19) 和 [配置状态](../../../wdrop/Settings/AgentCLIConfiguration.swift#L14)。

## 已确认的 Windows Agent 移植规则

用户于 2026-12-16 确认以下规则，以原版 Swift 版行为为首要基线；Windows 可用的身份与进程链组合待实机验证。

**接入与默认权限**　保留 Claude Code、Codex CLI 一键配置与状态检查、Claude Desktop 安装器和通用 stdio 配置复制四类入口；分别显示客户端配置、服务连接和访问授权状态，配置写入不等于连接或授权。Agent Access 默认关闭，首次启用前展示数据说明并要求确认。全局默认允许读取 Shelf 和 Library，Clipboard History 读取与写入默认关闭；敏感条目始终不可见。用户可限制区域、剪贴板时间范围、应用和集合。关闭全局访问时停止服务和连接。

**逐客户端权限与身份**　稳定识别的客户端首次调用时请求允许或拒绝；已批准客户端可单独收紧读取区域和写入，实际权限取全局与客户端范围的交集；客户端配置与授权分开管理。身份沿用 Swift 层级：可信签名者与应用标识按身份记住授权；可验证脚本按脚本身份；只能识别可执行路径时显示“未验证”和实际路径，经用户明确允许后按该路径记住；共享解释器无法区分脚本时只授权当前桥接进程，进程退出或用户撤销后失效；无法取得可信启动进程链时拒绝访问；MCP 自报名称只用于显示。

**批准、权限变化与撤销**　批准请求沿用 Swift 的 30 秒超时：超时不保存允许或拒绝，本次调用返回待批准状态；同一客户端 60 秒内不重复弹卡片；用户显式拒绝按客户端身份记住，设置中可改为允许。权限收紧立即生效并阻止不再符合范围的在途操作；批准卡片显示期间范围扩大时更新卡片并要求用户再次确认；撤销客户端授权或关闭全局 Agent Access 时取消在途调用并停止相应连接。

**配置、路径与冲突**　客户端 CLI 缺失时显示状态并保留通用配置复制；wdrop 更新导致辅助程序路径变化时提供更新配置入口；遇到自定义或归属不明的冲突不覆盖，显示冲突和可核对路径并允许用户手动复制；执行别名被关闭时给出当前包入口和修复指导。

**活动日志**　设置页显示最近活动，只记录客户端身份/显示名、时间、工具、结果和相关条目标识，不记录工具参数或返回内容；敏感或已删除条目的标题不显示。沿用 Swift 默认保留 30 天、成功记录最多 4,500 条、失败记录最多 500 条，并允许用户清空。

依据见 [Swift 访问策略](../../../Packages/wdropkit/Sources/Agent/AgentAccessService.swift)、[Swift 身份识别](../../../Packages/wdropkit/Sources/Agent/AgentPeerAuthenticator.swift)、[Swift 客户端与活动记录](../../../Packages/wdropkit/Sources/Core/AgentAccessRecords.swift)、[Swift 批准卡片](../../../wdrop/Shared/AgentApprovalController.swift)、[Swift 客户端配置](../../../wdrop/Settings/AgentCLIConfiguration.swift)、[行为对照](behavior.md#预览识别联网与系统集成)、[验收矩阵](acceptance.md) 和 [本地 Agent 满足什么条件才能读写？](https://github.com/DaYePython/wdrop/issues/25)。

## 登录启动

有包身份的桌面应用可在清单中预设启用 `StartupTask`，调用启用接口时系统也不会弹出授权框。用户须至少运行一次应用或在设置中启用该项。用户禁用后只能由本人重新启用。管理员或组策略禁用时，系统报告 `DisabledByPolicy`。未打包程序可用当前用户的 `Run` 注册表项，系统可能延迟执行。 [启动任务](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptask?view=winrt-26100) · [禁用状态](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptaskstate?view=winrt-26100) · [登录启动项](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys)

## 签名和更新

微软商店对 MSIX 重新签名并分发更新。通过商店分发 MSI/EXE 时，发布方须用受信任的证书签署安装器及所有 PE 文件，并自行管理更新。外部位置包仍沿用原更新机制。 [分发渠道](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/choose-distribution-path)

常规 MSIX 侧载要求签名证书的主题与清单中的发布者完全匹配。设备不信任证书链时安装可报 `0x800B0109`。原位更新要求包名、发布者相同，默认版本须升高。 [部署错误](https://learn.microsoft.com/en-us/windows/msix/msix-troubleshooting-guide) · [升级条件](https://learn.microsoft.com/en-us/windows/msix/app-package-updates)

通过 `.appinstaller` 文件配置自动更新时，至少一个更新源须可访问。若启用提示且配置为必须先更新才能启动，发现新版时用户只能更新或关闭应用。 [更新源](https://learn.microsoft.com/en-us/windows/msix/app-installer/auto-update-and-repair--overview) · [启动限制](https://learn.microsoft.com/en-us/windows/msix/app-installer/update-settings)

## 已确认的移植规则

用户于 2026-12-16 确认以下内容能力降级规则。条目、原始文件、已保存标题和可搜索文本在预览解码器不可用时继续保留。预览可回退到纯文本、类型信息、占位图或系统文件图标，并允许通过文件默认应用打开；编辑仅对原版支持的类型开放。

PDF 使用可用的本地提取能力读取嵌入文字。图片和扫描件 OCR 只使用本机能力，识别结果只用于搜索。缺少匹配 OCR 语言或引擎时保留原件和现有识别数据，标注识别不可用，不转交云端 OCR。用户补齐组件后可重试。

网页标题和图标获取、自动分类继续由用户分别开启。缺少用户设置、有效凭据或网络时不发送新请求，保留 URL、已有元数据、手工分类和既有分类结果，并显示配置或服务状态。条件恢复后沿用 Swift/Rust 现有队列重试和恢复行为。API Key 只存当前用户的安全凭据存储，保存失败时分类请求保持关闭。

以上为用户确认的 Windows 移植要求，源码基线和行为对照见 [行为表](behavior.md#预览识别联网与系统集成)。Windows OCR、文本解码、默认应用打开、凭据故障与服务恢复仍需实机验收。

## 待实机验证

- 用同一张简中、繁中和英文混排截图，对比缺少和补齐中文 OCR 组件后的离线搜索命中情况。
- 用测试密钥检查重新登录、切换用户和升级后的读取结果及错误提示。
- 在同一账号下分别用签名客户端、未签名路径、可验证脚本和共享解释器启动桥接程序，核对持久授权、未验证提示、会话授权、进程退出失效和无法取得进程链时拒绝访问。
- 分别测试 30 秒批准超时、60 秒抑制、显式拒绝后再次调用、权限收紧时的在途调用、批准卡片期间范围扩大、撤销客户端授权和关闭全局 Agent Access。
- 测试 CLI 缺失、辅助程序路径变化、自定义或归属不明的配置冲突、执行别名关闭时的状态、原因和修复入口，确认不覆盖用户自定义配置。
- 验证活动日志只记录身份/显示名、时间、工具、结果和条目标识，不记录参数或返回内容；敏感或已删除条目不显示标题；30 天、成功 4,500 条、失败 500 条和清空入口生效。
- 禁用登录项后升级并重新登录，观察禁用状态是否保留，再断网检查更新提示和启动结果。
