# Windows 11 x64 安装维护与剪贴板库

> 2026-12-15 静态核查，补充[安装与更新议题](https://github.com/DaYePython/wdrop/issues/18)。

## 源码与系统行为

Swift 的文件引用只记录位置，复制保留外部原件，剪切可使库内文件成为唯一原件。当前 Rust 版将 `wdrop.sqlite`、`blobs`、缩略图、`outbox`、`clipboard-pending`、备份和 `SetAside` 放在同一根目录。[文件语义](../../../Packages/wdropkit/Sources/Core/Item.swift#L135) · [目录布局](../../../rust-app/crates/wdrop-persistence/src/paths.rs#L20) · [恢复文件](../../../rust-app/crates/wdrop-persistence/src/lifecycle.rs#L183)

**MSIX** 的每用户本地数据文件夹 `LocalFolder` 对应 `%LOCALAPPDATA%\Packages\<包族名>\LocalState`。桌面进程启用虚拟化时，在 `AppData\Local` 下新建文件可能被重定向到包私有区，可在 `LocalCache` 查找。读取优先查私有区，若打开真实目录的已有文件，修改直接落在原处。[包内路径](https://learn.microsoft.com/en-us/windows/msix/msix-troubleshooting-guide#why-file-writes-seem-to-disappear-vfs-file-redirection) · [读写规则](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes#common-file-system-operations)

同包族原位升级保留本地应用数据。系统设置中的“修复”保留应用数据，“重置”删除应用数据。当前用户常规卸载会删除包数据及重定向文件。Windows 11 清单若获准使用受限能力 `unvirtualizedResources` 并明确排除某个 AppData 目录，该目录的写入在卸载后保留。[升级条件](https://learn.microsoft.com/en-us/windows/msix/app-package-updates) · [数据寿命](https://learn.microsoft.com/en-us/windows/apps/develop/data/store-and-retrieve-app-data) · [修复与重置](https://learn.microsoft.com/en-us/windows/msix/desktop/managing-your-msix-reset-and-repair) · [虚拟化例外](https://learn.microsoft.com/en-us/windows/msix/desktop/flexible-virtualization)

**普通 MSI/EXE（无包身份）** 可直接读写用户目录。EXE 的升级和卸载取决于具体安装程序，修复、重置入口视应用而定。MSI 大版本升级可卸载旧版，修复重装和卸载时，`RemoveFile` 可按组件状态与配置删除应用自行生成的文件。[未打包应用](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/packaging/#unpackaged-apps) · [维护入口](https://support.microsoft.com/en-us/windows/apps/repair-apps-and-programs-in-windows) · [移除旧版](https://learn.microsoft.com/en-us/windows/win32/msi/removeexistingproducts-action) · [删除时机](https://learn.microsoft.com/en-us/windows/win32/msi/removefiles-action) · [匹配规则](https://learn.microsoft.com/en-us/windows/win32/msi/removefile-table)

## 对 wdrop 的推断

仅凭安装格式无法承诺整库保留或彻底清除。若整个库都在包数据内，重置或常规卸载会连同 `SetAside` 和剪切原件一起删除。若沿用真实目录的旧数据库，新附件却被重定向，卸载后可能只剩记录。清理仅限库目录且不沿引用删除时，外部原件留在原处。已删除文件也可能恢复。[卸载范围](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes#uninstallation) · [文件恢复](https://support.microsoft.com/en-us/windows/experience/backup-recovery/windows-file-recovery)

## 已核实的资料库恢复行为

Rust/macOS 用书签追踪同一原件。引用检查可将已跟踪的移动或改名写回最后路径，外接卷离线记为 unavailable，书签和最后路径都无法解析时记为 missing。用户可选择新路径重新定位。Windows 适配采用卷 GUID 和文件 ID 核验身份，同路径但身份不同的文件不自动接管。依据见 [Rust 引用检查](../../../rust-app/crates/wdrop-persistence/src/lifecycle/references.rs#L72)、[Swift 引用维护](../../../Packages/wdropkit/Sources/Storage/Library.swift#L519) 和 [Windows 文件身份核查](files.md)。

Rust/macOS 为文件移动维护事务日志。重启后将日志与数据库提交记录比对，恢复未提交的原件或保留已提交到库的内容。恢复所需卷不可用时保留日志，重新连接后重试。已确认 Windows 移植采用同样的恢复边界。数据库迁移前会创建包含已提交 WAL 内容的 SQLite 备份，并在一个事务中应用迁移；备份或迁移失败时停止，不重置数据库。Windows 已确认停止写入，保留数据库、附件和备份，仅对受支持且可安全读取的版本开放只读浏览，修复后由用户重试。依据见 [Rust 文件恢复](../../../rust-app/crates/wdrop-persistence/src/lifecycle/moves.rs#L169)、[Rust 数据库迁移](../../../rust-app/crates/wdrop-persistence/src/migrations.rs#L54) 和 [Rust 存储恢复说明](../../../README.rust.md#storage-compatibility-and-recovery)。

Rust 与 Swift 都提供条目删除、恢复和永久删除，Swift 将库条目放入最近删除，并只在无条目继续引用内容时清理库内副本。删除集合只删除集合及成员关联，集合中的条目仍保留在库中。用户于 2026-12-16 确认 Windows 副本浏览采用 Rust 的只读规则，不迁移、写入、恢复或清理 Mac 副本，Windows 本机库保持独立。用户也确认离线原卷时保留文件恢复日志并等待重试。

用户于 2026-12-16 确认沿用 Swift 的删除确认边界和保留期限。库条目进入最近删除，永久删除需要单独确认；删除集合不删除其中的库条目。暂存闲置 3 天后清理，设为 0 表示永不清理；最近删除默认保留 30 天，至少 1 天；暂存删除可撤销 1 小时。Clipboard 保留沿用 #20 已定规则。依据见 [Swift 清理期限](../../../Packages/wdropkit/Sources/Storage/Library.swift#L578) 和 [存储设置默认值](../../../wdrop/Settings/StorageSettingsView.swift#L10)。Windows 实机仍需核对卷身份、掉盘恢复、迁移中断、备份失败、磁盘已满、只读副本行为、删除确认与清理边界，以及共享内容清理。

## 候选验收条件（待实机验证）

- 分别从空目录和已有旧库开始，核对数据库和附件的实际写入位置。升级、升级失败回退和修复后核对历史条数、附件哈希及待写入记录，验证可读且无重复。
- 仅在清理范围外已有可独立取回的完整文件时才完成剪切。从系统设置分别重置、卸载，核对引用与复制来源的路径和哈希，验证剪切文件可取回。
- 若承诺卸载保留，重装后须能恢复历史和附件。若承诺清除历史，逐项检查真实目录和包私有区的残留，重装后旧记录不得重现。
