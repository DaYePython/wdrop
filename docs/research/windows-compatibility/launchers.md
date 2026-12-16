# Windows 11 x64 的启动入口与升级恢复

Swift 版把应用包内 `Contents/MacOS/wdrop-mcp` 的绝对路径写入命令和 JSON。辅助程序启动后，主程序仍须单独检查读写权限。[AgentSetupCommands.swift](../../../wdrop/Settings/AgentSetupCommands.swift#L4) · [本机 MCP](services.md#本机-mcp-与客户端授权)

## 开始菜单与登录启动

**已打包（完整 MSIX）** 可在清单中为主程序设 `AppListEntry="default"`，显示在开始菜单的“所有应用”里。若辅助程序单列为应用，可设为 `none` 隐藏。[清单](https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-uap-visualelements) · [命令行程序](https://learn.microsoft.com/en-us/windows/apps/dev-tools/winapp-cli/guides/packaging-cli)

包清单还可声明登录启动任务 `StartupTask`。即使预设启用，用户也须先运行一次应用，或在“设置 → 应用 → 启动”中开启。用户可在同一页面关闭。若为 `DisabledByUser`，提示“只有你能在系统启动设置中重新开启 wdrop”。若为 `DisabledByPolicy`，提示检查组织策略或联系管理员。[启动条件](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptask?view=winrt-26100) · [禁用状态](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptaskstate?view=winrt-26100)

**普通安装（无包身份）** 可在开始菜单的程序目录创建指向主程序的 `.lnk` 快捷方式，用应用内开关增删当前用户 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 wdrop 项。系统可能延迟启动。若另行注册外部位置包，应用也可获得包身份，沿用原安装器。[菜单目录](https://learn.microsoft.com/en-us/windows/win32/msi/programmenufolder) · [快捷方式](https://learn.microsoft.com/en-us/windows/win32/msi/shortcut-table) · [Run](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) · [外部位置包](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/grant-identity-to-nonpackaged-apps)

## MCP 命令与升级恢复

MSIX 默认安装目录含版本号。把包内程序的绝对路径写入配置，升级后可能失效。[安装位置](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes) · [包全名与包族名](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/package-identity-overview)

清单可为辅助程序声明执行别名，如 `wdrop-mcp.exe`。公共别名可能被用户关闭或与其他应用重名。若已为当前用户注册该包，且升级沿用包族名和别名，可将 `%LOCALAPPDATA%\Microsoft\WindowsApps\<包族名>\wdrop-mcp.exe` 展开为绝对路径后写入 `command`。该专属别名独立于公共别名开关。[清单扩展](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-extensions#start-your-application-by-using-an-alias) · [微软对两种别名的说明](https://devblogs.microsoft.com/insidemsix/activation-via-command-line/)

普通安装可把辅助程序放在固定目录，升级时原位替换。调用端若用 `CreateProcessW` 的 `lpApplicationName` 指定程序，系统会跳过 `PATH` 搜索。[进程查找规则](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw)

**找不到 `wdrop-mcp.exe` 时**，可提示检查调用端的 `PATH`。若用公共别名，还需核对系统“应用执行别名”中启用的程序。若路径过期或调用端要求完整路径，提示复制新版的稳定路径、更新 `command` 并重启调用端。若安装文件缺失，提示修复安装。

## Windows 实机待验

- 两种安装各测一次。关闭登录启动后原位升级，重新登录，核对关闭状态是否保留、开始菜单和原有 MCP 配置能否启动新版。
- 用实际调用端测试公共别名关闭、`PATH` 缺项及路径含中文和空格的情形。验证调用端直接启动子进程，经 `stdin`、`stdout` 逐行收发 JSON-RPC，日志只写 `stderr`，输入关闭后及时退出。[管道重定向](https://learn.microsoft.com/en-us/windows/win32/procthread/creating-a-child-process-with-redirected-input-and-output) · [MCP stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio)
