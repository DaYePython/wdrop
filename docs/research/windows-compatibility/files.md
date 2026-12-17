# Windows 11 x64 上的文件投放与恢复

> 2026-12-15 静态核查。源码位置对应 wdrop 的 Rust/GPUI 迁移工作区（基于 `7e2a557`，含当时的本地改动）。Windows 实机结果待补。

## 拖入与引用

Mac 版将文件拖到暂存默认只留引用，拖到库默认存副本。按住 ⌘ 拖放会剪切进库。邮件应用临时提供的附件只存副本。 `wdrop/Sheet/DropModel.swift:16-20` `wdrop/Sheet/DropModel.swift:83-96`

资源管理器的 `CF_HDROP` 提供现有文件的完整路径。虚拟文件可能只有 `CFSTR_FILEDESCRIPTOR` 和 `CFSTR_FILECONTENTS`。按索引读取内容（通常为流）可存副本，单凭文件名无法引用或剪切原件。[Shell 拖放格式](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard)

常规移动由拖出方删除原件，优化移动由接收方处理。仅保存引用就回报常规移动成功，可能让拖出方误删原件。[Shell 移动协议](https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios)

Mac 版用书签跟踪同卷改名，区分断盘和丢失。 `Packages/wdropkit/Sources/Storage/Library.swift:533-558`

Windows 可用卷序列号和文件 ID 核对本机文件，在支持的卷上按 ID 重开。NTFS 改名保留 ID，FAT 文件名变长时 ID 可能改变。删除后 ID 可复用，跨卷副本也不能靠原 ID 追踪。[文件身份](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info) · [按 ID 打开](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-openfilebyid) · [ID 有效期](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/ns-fileapi-by_handle_file_information)

## 剪切和回收站

Swift 剪切时，同卷先将原件移到临时目录，跨卷先复制并核对哈希，再将原件送入废纸篓。 `Packages/wdropkit/Sources/Storage/ContentStore.swift:118-158`

Windows 同卷可通过改名移动文件或目录。需有移除原条目和创建目标条目的权限，其他程序未共享删除权也可能阻止改名。[改名条件](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information) · [共享模式](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)

`MoveFileExW` 移动目录限同一驱动器。跨卷移动文件需设 `MOVEFILE_COPY_ALLOWED`，系统复制后调用 `DeleteFile`。原件删除失败仍可返回成功，两边都留有文件。此接口不保证回收。[跨卷移动](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)

Shell 可用 `FOFX_RECYCLEONDELETE` 请求回收。策略可让资源管理器跳过回收站。批量操作返回成功仍需查是否中止。`PostDeleteItem` 逐项报告删除结果和回收站对象，彻底删除时对象指针为空。[操作标志](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags) · [资源管理器策略](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-admx-windowsexplorer#norecyclefiles) · [中止状态](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-getanyoperationsaborted) · [逐项结果](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperationprogresssink-postdeleteitem)

## 断盘与重名恢复

Swift「放回原处」从库内复制，可重建缺失的目录，断盘时报错。重名保留两份，如 `报告 2.pdf`。整批放回并提交数据库后才清理无引用的副本。 `Packages/wdropkit/Sources/Storage/ContentStore.swift:360-382` `Packages/wdropkit/Sources/Storage/Library.swift:433-454`

Windows 盘符可重新分配，旧路径可能指向另一块盘。可用卷 GUID 路径核对原卷，按错误码区分设备未就绪、路径缺失和拒绝访问。最终改名设 `ReplaceIfExists=FALSE`，遇同名即失败，应用可递增序号重试。[卷标识](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-volume) · [错误码](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--0-499-) · [重名处理](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)

## 本地资料和 Mac 记录

Rust 开发版按平台选择数据目录：macOS 为 `~/Library/Application Support/wdrop-rust-dev`，Windows 为 `%LOCALAPPDATA%\wdrop-rust-dev`，Linux 优先 `$XDG_DATA_HOME`。Windows 库与 Mac 库保持独立。 `rust-app/crates/wdrop-persistence/src/paths.rs:9-37` [用户目录](https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid) · [查询路径](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shgetknownfolderpath)

NTFS 新文件默认继承父目录的访问控制列表。同卷改名保留原权限，`MoveFileExW` 跨卷采用目标目录的默认权限，exFAT 不支持访问控制列表。仅凭库的位置无法断定只有本人能读。[权限继承](https://learn.microsoft.com/en-us/windows/win32/fileio/file-security-and-access-rights) · [跨卷权限](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw) · [文件系统差异](https://learn.microsoft.com/en-us/windows/win32/fileio/filesystem-functionality-comparison)

Rust 可解码 Swift 剪贴板待处理清单 v1；待处理目录、锁和权限检查已按平台拆分。文件引用仍可能是 Mac 路径和书签，非 macOS 无法解析书签。 `rust-app/crates/wdrop-persistence/src/pending/swift.rs:122-151` `rust-app/crates/wdrop-persistence/src/pending/store.rs`

Windows 分支已使用 `trash` 移入系统回收站，使用 `MoveFileExW` 做禁止覆盖的改名，并按盘符根检查卷是否离线；Mac 书签仍无法解析。跨卷剪切、文件被占用和回收站策略禁用等场景尚待 Windows 真机验证。 `rust-app/crates/wdrop-persistence/src/content.rs` `rust-app/crates/wdrop-persistence/src/lifecycle.rs`

Swift 的剪切中断标记保存原路径，恢复时尝试写回，断盘时尝试按原名送入废纸篓。`/Volumes/…` 无法标明 Windows 目标卷，保留名及大小写规则也可能引发冲突，旧记录无法直接安全重放。 `Packages/wdropkit/Sources/Storage/ContentStore.swift:191-196` `Packages/wdropkit/Sources/Storage/ContentStore.swift:477-505` [Windows 路径规则](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)

## 已确认的移植规则

2026-12-16 用户确认沿用 Rust/macOS 与 Swift 已有语义。普通文件不按修饰键时，拖到暂存保存引用，拖到库保存副本；Option 表示副本，Command 表示剪切入库，Option+Command 表示引用。剪切到暂存仍进入库，集合投放也进入库。没有拖拽修饰键的入口使用目标默认方式。Windows 上的实际按键映射和入口行为待实测。

承诺文件等没有稳定原件的虚拟附件始终保存副本。批量剪切失败或取消时整批回滚，恢复已移动的原件并撤销堆及集合登记。只有文件内容核验、原件处置和条目登记均成功后才确认剪切完成。不能安全完成或回滚时保留原件并逐项报告位置，不自动改成副本。删除引用或清除暂存记录只移除 wdrop 记录，不改外部原件。剪切入库保留原路径，恢复原件需要用户明确触发。

以上为基于现有 Rust/macOS、Swift 源码及用户决策确定的移植要求，不代表 Windows 已实现或实测。依据见 rust-app/crates/wdrop-platform-macos/src/status/drop_mode.rs、rust-app/crates/wdrop-persistence/src/files.rs、rust-app/crates/wdrop-persistence/src/lifecycle/moves.rs、wdrop/Sheet/DropModel.swift、wdrop/Sheet/SheetController+Drop.swift、Packages/wdropkit/Sources/Storage/ContentStore.swift、[行为对照表](behavior.md) 和 [决策票](https://github.com/DaYePython/wdrop/issues/22)。

## 待实机验证

- 分别拖入多个本地文件和邮件附件，中途取消，核对原件和已收内容。
- 从 NTFS 向 exFAT 剪切，分别模拟占用、拒绝删除和禁用回收，核对两端文件和回收结果。
- 拔盘后用另一卷复用盘符和文件名，检查引用和放回是否误认，再接回原盘重试。
- 放回文件堆时让另一进程抢占同名文件，中途退出重启，核对两份文件和恢复记录。
