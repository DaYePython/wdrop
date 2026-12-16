# Windows 11 x64 能识别哪些剪贴板内容和粘贴目标？

> 2026-12-15 静态核查。源码位置对应 wdrop 的 Rust/GPUI 迁移工作区（基于 `7e2a557`，含当时的本地改动）。Windows 实机结果待补。

## 一次复制能还原什么

`WM_CLIPBOARDUPDATE` 只通知内容已变，不带正文或来源。连续复制时再读可能只见最后一份。窗口站的剪贴板序列号随修改或清空递增，延迟呈现时到生成数据才递增，无访问权时返回零。序列号无法恢复漏项。[监听](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-addclipboardformatlistener) [消息](https://learn.microsoft.com/en-us/windows/win32/dataxchg/wm-clipboardupdate) [序列号](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardsequencenumber)

同一段文字可同时提供 `CF_UNICODETEXT`、RTF 和 HTML。格式枚举还会列出系统可转换出的表示，例如从位图生成的 `CF_DIBV5`。目标可只取一种，格式列表无法还原选择数量和顺序。[标准格式](https://learn.microsoft.com/en-us/windows/win32/dataxchg/standard-clipboard-formats) [HTML](https://learn.microsoft.com/en-us/windows/win32/dataxchg/html-clipboard-format) [多格式](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats) [枚举](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumclipboardformats)

wdrop 的 Swift 版多选时，有文字就按选择顺序用换行合并，跳过图片和文件。仅选图片或文件时分项保留，跳过缺失文件。`wdrop/Shared/ItemActions.swift:281`

Windows 可用一段文本承载合并结果，`CF_HDROP` 可列多个已有文件路径。虚拟文件通过描述符和内容传递，可能没有本地路径。多图或图片与文件混选时，通用格式无法保证目标按原序接收每一项。[Shell 文件格式](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard)

## 来源排除与敏感内容

清空剪贴板时系统分配所有权。`GetClipboardOwner` 可能返回空，有值时可查该窗口所属进程。中间程序转写后只能追到转写窗口。当前前台窗口和自报来源也无法证明原始出处。Rust/macOS 将剪贴板变化与应用切换观察关联，必要时回退当前前台应用；仍无法获得可靠标识时照常记录，来源字段留空。Windows 沿用可用的来源关联与前台回退，最终未知时仍保留记录并标注来源未知。[Rust 来源归属](../../../rust-app/crates/wdrop-platform-macos/src/clipboard/observation.rs) [Rust 来源记录](../../../rust-app/crates/wdrop-platform-macos/src/clipboard.rs) [数据可信度](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboarddata) [所有者](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardowner) [窗口进程](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid) [前台窗口](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getforegroundwindow)

Swift 读取正文前，按前台应用和来源标记排除指定应用，跳过自身、隐藏及临时内容，默认跳过自动生成内容。`Packages/wdropkit/Sources/Capture/ClipboardRecorder.swift:212` `Packages/wdropkit/Sources/Capture/ClipboardSnapshot.swift:65`

对收录的文本、富文本和链接再做敏感检测，命中后默认遮盖、排除自动分类并按设置清理。`Packages/wdropkit/Sources/Capture/ClipboardEntry.swift:91` `wdrop/Sheet/ItemCard.swift:134` `Packages/wdropkit/Sources/Core/ClassificationRecords.swift:24` `Packages/wdropkit/Sources/Core/ClipboardHistory.swift:128`

Windows 的 `ExcludeClipboardContentFromMonitorProcessing` 携带任意数据即可同时排除系统历史和跨设备同步。`CanIncludeInClipboardHistory` 与 `CanUploadToCloudClipboard` 的 DWORD 值为 0 时分别只禁历史、只禁同步，1 表示请求启用对应项。其他应用仍可读取当前内容。缺少标记无法证明内容安全。兼容决策已定，明确禁止 Windows 历史或监控处理时，wdrop 在读取正文前跳过；仅禁止云同步时，允许本地 History，但不向 wdrop 外部分类、链接等网络服务发送内容。[兼容决策](https://github.com/DaYePython/wdrop/issues/20) [历史与云标记](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats) [共享访问](https://learn.microsoft.com/en-us/windows/win32/dataxchg/about-the-clipboard)

## 跨窗口粘贴能确认到哪一步

Swift 收起面板后复查前台进程、面板状态和剪贴板计数。无辅助功能权限时提示手动粘贴，获授权且处于安全输入状态时先请用户确认，再复查。`wdrop/Sheet/SheetController.swift:667` `Packages/wdropkit/Sources/Capture/AutoPaste.swift:22`

### Windows 候选行为（待验证）

- **写入失败**　其他窗口占用时无法打开剪贴板。清空后逐格式写入，中途失败可能只剩部分数据或空白。可先写必要的隐私标记，成功后再写敏感正文。任一必要步骤失败即停止，提示复制失败。[打开](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-openclipboard) [清空](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-emptyclipboard) [写入](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setclipboarddata)
- **取消旧请求**　在写入前、焦点恢复后及确认后复查目标与剪贴板。若发生新复制、无法核实内容、窗口已换、同窗焦点移至别处、面板重开或用户取消，终止旧请求，保留最新剪贴板。[焦点](https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input) [序列号](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardsequencenumber) `rust-app/crates/wdrop-platform-macos/src/paste.rs:72`
- **仅提示手动粘贴**　仅在完整写入且仍是本次内容时，遇到更高权限目标、密码框、目标或保护状态不明、输入事件均未送入等情况，可提示用户选定目标后手动粘贴。切窗时焦点句柄可能失效，控件未提供 `IsPassword` 时，UI 自动化可返回默认值 `false`。[焦点查询](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguithreadinfo) [密码属性](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-automation-element-propids) [缺省值](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationelement-getcurrentpropertyvalueex) [权限](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)
- **已尝试，结果未知**　UIPI 限制普通应用只能向同等或更低完整性级别发送输入，返回值和错误码无法指明是否遭此拦截。`SendInput` 只报告进入输入流的事件数。部分或全部进入后，焦点仍可能变化，无法确认目标已插入内容。可提示先检查目标，避免自动重试。Shell 的 `CFSTR_PASTESUCCEEDED` 仅用于粘贴后删除源数据的协作操作。[输入结果](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) [焦点分派](https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input) [Shell 回执](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard)

## 待实机验证

- 用虚构样本对照资源管理器、记事本和富文本编辑器实际接收的多文件、多图、混选顺序及数量。
- 用被排除的应用直接复制或经中间程序转写，分别设置历史和同步标记，核对系统历史与 wdrop 是否收录。
- 制造占用、清空后写入失败和等待确认时的新复制，检查提示、残留格式及新内容是否被覆盖。
- 用真实键鼠切换同窗输入框、浏览器密码框及提升权限的编辑器，核对实际落点、漏贴和重复次数。
