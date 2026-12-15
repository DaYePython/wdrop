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

## 登录启动

有包身份的桌面应用可在清单中预设启用 `StartupTask`，调用启用接口时系统也不会弹出授权框。用户须至少运行一次应用或在设置中启用该项。用户禁用后只能由本人重新启用。管理员或组策略禁用时，系统报告 `DisabledByPolicy`。未打包程序可用当前用户的 `Run` 注册表项，系统可能延迟执行。 [启动任务](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptask?view=winrt-26100) · [禁用状态](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptaskstate?view=winrt-26100) · [登录启动项](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys)

## 签名和更新

微软商店对 MSIX 重新签名并分发更新。通过商店分发 MSI/EXE 时，发布方须用受信任的证书签署安装器及所有 PE 文件，并自行管理更新。外部位置包仍沿用原更新机制。 [分发渠道](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/choose-distribution-path)

常规 MSIX 侧载要求签名证书的主题与清单中的发布者完全匹配。设备不信任证书链时安装可报 `0x800B0109`。原位更新要求包名、发布者相同，默认版本须升高。 [部署错误](https://learn.microsoft.com/en-us/windows/msix/msix-troubleshooting-guide) · [升级条件](https://learn.microsoft.com/en-us/windows/msix/app-package-updates)

通过 `.appinstaller` 文件配置自动更新时，至少一个更新源须可访问。若启用提示且配置为必须先更新才能启动，发现新版时用户只能更新或关闭应用。 [更新源](https://learn.microsoft.com/en-us/windows/msix/app-installer/auto-update-and-repair--overview) · [启动限制](https://learn.microsoft.com/en-us/windows/msix/app-installer/update-settings)

## 待实机验证

- 用同一张简中、繁中和英文混排截图，对比缺少和补齐中文 OCR 组件后的离线搜索命中情况。
- 用测试密钥检查重新登录、切换用户和升级后的读取结果及错误提示。
- 在同一账号下分别用原生客户端和解释器启动桥接程序，核对授权归属及撤销后下一次读写结果。
- 禁用登录项后升级并重新登录，观察禁用状态是否保留，再断网检查更新提示和启动结果。
