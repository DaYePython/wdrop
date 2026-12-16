# Windows 11 x64 用户能否推迟或跳过更新？

> 2026-12-15 静态核查，补充[签名和更新](services.md#签名和更新)。

Swift 版可手动检查。选“稍后”保留提醒，选“跳过”收起提醒，更新重启前等待文件操作结束。 [检查](../../../wdrop/App/UpdateController.swift#L62) · [提醒](../../../wdrop/App/UpdateController.swift#L83) · [重启](../../../wdrop/App/UpdateController.swift#L109)

## 微软商店 MSIX

发布方提交新版，微软重签、托管并分发。用户能在商店核对发布者，从“下载”或“库”手动检查和安装。策略允许时，可暂停商店应用自动更新 1–5 周，期间仍可手动更新，到期自动恢复。 [分发](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/choose-distribution-path) · [发布者](https://learn.microsoft.com/en-us/windows/apps/publish/get-started) · [商店操作](https://support.microsoft.com/en-us/windows/get-updates-for-apps-and-games-in-microsoft-store-a1fe19c0-532d-ec47-7035-d1c5a1dd464f)

应用内用 `StoreContext` 查询须联网且商店服务可用。每 30 分钟最多查一次，24 小时内最多十次，超限返回上次结果。 [查询限制](https://learn.microsoft.com/en-us/uwp/api/windows.services.store.storecontext.getappandoptionalstorepackageupdatesasync?view=winrt-26100)

## 自行分发的签名 MSIX

安装时可核对发布者、版本，网络来源还可核对域名。公开分发宜用受信代码签名证书。自签证书需管理员在设备上设置信任，否则安装失败。 [安装界面](https://learn.microsoft.com/en-us/windows/msix/app-installer/app-installer-ui-dialog) · [证书信任](https://learn.microsoft.com/en-us/windows/msix/msix-troubleshooting-guide#certificate-not-trusted-0x800b0109)

**手动更新**　仅发独立 `.msix` 包且未配置自动更新时，用户可在发布页比对版本，自行决定何时双击安装，也可略过一版。原位升级默认要求包名和发布者相同、版本升高。应用内检查需自行实现。 [独立包](https://learn.microsoft.com/en-us/windows/msix/app-installer/app-installer-file-overview) · [双击安装](https://learn.microsoft.com/en-us/windows/msix/app-installer/app-installer-root) · [升级条件](https://learn.microsoft.com/en-us/windows/msix/app-package-updates) · [检查新版](https://learn.microsoft.com/en-us/windows/msix/non-store-developer-updates)

**App Installer**　发布方维护固定地址的 `.appinstaller` 清单和签名包。经清单安装后，wdrop 可提供手动检查。策略允许时，用户可在系统设置中启用或禁用自动更新。主源失联时系统依次尝试已配置的备用源。 [托管](https://learn.microsoft.com/en-us/windows/msix/app-installer/app-installer-file-overview) · [手动检查](https://learn.microsoft.com/en-us/windows/msix/app-installer/app-installer-documentation) · [备用源](https://learn.microsoft.com/en-us/windows/msix/app-installer/auto-update-and-repair--overview)

仅配 `OnLaunch` 时，从开始菜单启动按间隔检查，直接启动 EXE 会绕过检查。另配后台任务可每 8 小时静默检查。 [检查时机](https://github.com/MicrosoftDocs/msix-docs/blob/main/msix-src/app-installer/update-settings.md)

**桌面应用例外**　若 `ShowPrompt` 生效，`UpdateBlocksActivation=true` 时只能更新或关闭，设为 `false` 则可先启动、稍后静默安装。Desktop Bridge 桌面应用即使启用提示也会静默更新，用户仍可能看见检查进度。 [提示适用范围](https://github.com/MicrosoftDocs/winrt-related/blob/docs/winrt-related-src/schemas/appinstallerschema/element-onlaunch.md)

## 普通 Win32 安装程序

官网直发的 EXE/MSI 经受信证书签名可显示已验证的发布者，新文件仍可能触发 SmartScreen 警告。即使上架商店，发布方仍负责更新，且上架须用受信证书签署安装器及全部 PE 文件。手动检查、延后和跳过取决于发布方实现。 [签名提示](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) · [更新责任](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/choose-distribution-path)

## 常驻与离线

MSIX 遇后台进程占用可报 `0x80073D02`，退出相关进程后可重试。24H2 起清单可声明 `uap17:UpdateWhileInUse` 为 `defer`，将更新推迟至应用或系统重启。MSI 提供完整界面和文件占用对话框且 Restart Manager 正常工作时，用户可选关闭并重启应用或重启系统。 [占用](https://learn.microsoft.com/en-us/windows/msix/msix-troubleshooting-guide#package-installation-blocked-because-the-app-is-in-use) · [延期](https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-uap17-updatewhileinuse) · [MSI 选项](https://learn.microsoft.com/en-us/windows/win32/msi/msirmfilesinuse-dialog)

**推断**　若“跳过”须阻止该版自动安装，商店暂停和 App Installer 提示均无法保证。可选手动 MSIX，或由 Win32 更新器记住跳过的版本。更新源均不可达时，旧版能否启动仍待验证。宜保留提醒，显示“暂时无法检查”并提供重试。 [检查结果](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.packageupdateavailability?view=winrt-26100) · [Swift 失败处理](../../../wdrop/App/UpdateController.swift#L100)

**待实机验证**　查到新版前后分别断网，对比开始菜单与直接启动。让托盘和桥接进程先常驻再退出，记录提示、旧版能否启动、重连后生效版本及文件操作是否中断。
