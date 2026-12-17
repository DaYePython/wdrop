import AppKit
import Capture
import Core
import KeyboardShortcuts

/// 接入 AppKit 的生命周期：创建主菜单和菜单栏图标，管理各个窗口。
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuItemValidation {
    private var services: AppServices?
    private var statusItemController: StatusItemController?
    private var sheetController: SheetController?
    private var finderServices: FinderServices?
    private let dragShakeMonitor = DragShakeMonitor()
    private var managementWindowController: ManagementWindowController?
    private var idleMemory: IdleMemoryController?
    /// PRD-00 §13.1：软件更新。
    private var updates: UpdateController?
    /// ST-24：Sheet 和管理窗口共用的集合列表。
    private var collections: CollectionList?
    private let confirmation = ConfirmationController()
    /// OB-02：权限引导，首次启动引导、设置和「去开启」提示共用。
    private let permissionGuide = PermissionGuideController()
    /// OB-01：首次启动引导，关闭后释放。
    private var onboarding: OnboardingWindowController?

    func applicationWillFinishLaunching(_ notification: Notification) {
        MainMenu.install(for: self)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        ApplicationIcon.install()
        #if DEBUG
            if IdleMemoryBenchmark.startIfRequested() { return }
        #endif
        let services = AppServices()
        self.services = services

        let collections = CollectionList(database: services.database)
        self.collections = collections
        let updates = UpdateController(library: services.library, agentAccess: services.agentAccess)
        self.updates = updates
        let sheetController = SheetController(
            library: services.library, recorder: services.clipboardRecorder, collections: collections,
            toast: ToastController(), confirmation: confirmation, updates: updates.state,
            onOpenSettings: { [weak self] in self?.showSettings() },
            onOpenManager: { [weak self] in self?.showManager() },
            onInstallUpdate: { [weak self] in self?.showUpdate() },
            onOpenAccessibilityGuide: { [weak self] in self?.permissionGuide.start(.accessibility) })
        self.sheetController = sheetController

        let idleMemory = IdleMemoryController(
            isInUse: { [weak self] in
                self?.sheetController?.isShown == true || self?.managementWindowController?.isShown == true
            },
            release: { [weak self] in
                self?.sheetController?.releaseIdleContent()
                self?.managementWindowController?.releaseIdleContent()
                self?.sheetController?.cards.previews.releaseIdleCaches()
                self?.collections?.suspendIdleMemberships()
                self?.services?.database.releaseIdleMemory()
            })
        self.idleMemory = idleMemory
        let agentAccess = services.agentAccess
        agentAccess.setApprovalPlacement { [weak sheetController] in
            sheetController?.agentApprovalPlacement ?? (nil, nil)
        }
        agentAccess.onViewActivityItem = { [weak self] item in self?.showManagementQuickLook(item) }
        sheetController.onVisibilityChange = { [weak idleMemory, weak agentAccess] in
            idleMemory?.activityChanged()
            agentAccess?.updateApprovalPlacement()
        }
        idleMemory.activityChanged()

        statusItemController = StatusItemController(
            recorder: services.clipboardRecorder, classification: services.classification, sheet: sheetController,
            updates: updates.state, agentAccess: agentAccess,
            onOpenManager: { [weak self] in self?.showManager() },
            onInstallUpdate: { [weak self] in self?.showUpdate() }
        )

        // SH-01：全局快捷键唤出 / 收起 Sheet。用按下而不是松开，响应更快。
        KeyboardShortcuts.onKeyDown(for: .toggleSheet) {
            sheetController.toggle()
        }
        // SH-02：直接打开「暂存」「库」标签
        KeyboardShortcuts.onKeyDown(for: .toggleShelf) {
            sheetController.toggle(.shelf)
        }
        KeyboardShortcuts.onKeyDown(for: .toggleLibrary) {
            sheetController.toggle(.library)
        }

        // SH-03：拖拽中晃动鼠标唤出 Sheet。开关和灵敏度设置在 M2 加入
        dragShakeMonitor.onShake = { sheetController.showForDrop() }
        dragShakeMonitor.onDragEnd = { sheetController.dragDidEnd() }
        dragShakeMonitor.start()

        // CB-01：开始记录剪贴板；PRD-02 §10、§11：后台清理和检查引用
        services.clipboardRecorder.start()
        services.startMaintenance()
        // PRD-03：打开了智能分类并保存了 API Key 时开始分类
        services.classification.apply()
        services.agentAccess.apply()

        // ST-06：服务请求可以在注册后立即到达，文件导入和提示所需的对象必须先就绪。
        let finderServices = FinderServices { [weak sheetController] urls, zone in
            await sheetController?.receiveFinderFiles(urls, to: zone)
        }
        self.finderServices = finderServices
        NSApp.servicesProvider = finderServices
        NSUpdateDynamicServices()

        #if DEBUG
            DebugCommands.install(
                sheetController: sheetController, updates: updates, guide: permissionGuide,
                onboarding: { [weak self] in self?.showOnboarding() },
                manager: { [weak self] in
                    self?.showManager()
                    return self?.managementWindowController
                })
        #endif

        services.reportDatabaseErrorIfNeeded()
        showOnboardingIfNeeded()
    }

    func applicationWillTerminate(_ notification: Notification) {
        services?.agentAccess.stop()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        // SH-10：图标移除后，在 Finder 或聚焦中再次打开 wdrop 可以恢复图标。
        guard !hasVisibleWindows, statusItemController?.isVisible == false else { return true }
        showManagementWindow(.settingsPage(.general))
        return false
    }

    /// OB-01：已有用户不重复引导。自动粘贴已开启时直接从可选的磁盘权限开始。
    private func showOnboardingIfNeeded() {
        guard !UserDefaults.standard.bool(forKey: Preferences.Key.hasFinishedOnboarding) else { return }
        showOnboarding()
    }

    private func showOnboarding() {
        let controller =
            onboarding
            ?? OnboardingWindowController(guide: permissionGuide) { [weak self] in self?.onboarding = nil }
        onboarding = controller
        controller.show()
    }

    /// MW-05、UP-08：原生关于窗口使用与「通用」设置相同的版本号和续发次数。
    @objc func showAbout() {
        NSApp.orderFrontStandardAboutPanel(options: [
            .applicationName: AppInfo.name,
            .applicationIcon: ApplicationIcon.image,
            .applicationVersion: AppInfo.version,
            .version: AppInfo.revision == 0 ? "" : String(AppInfo.revision),
        ])
    }

    /// MW-05、SH-09：沿用右上角菜单「打开底部栏」的默认标签设置。
    @objc func showSheet() {
        sheetController?.show()
    }

    /// 设置（⌘,）在管理窗口的侧边栏中（D-61）：打开管理窗口中上次看的设置页。
    @objc func showSettings() {
        showManagementWindow(.settings)
    }

    /// MW-01、D-63：打开管理窗口，回到上次看的位置，浏览和设置都算。
    @objc func showManager() {
        showManagementWindow(.lastViewed)
    }

    /// UP-03：更新窗口要显示在最前面，和打开管理窗口一样先收起 Sheet。
    @objc func showUpdate() {
        sheetController?.hide()
        updates?.showUpdate()
    }

    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        // MW-05、UP-02：和通用设置中的按钮使用相同的状态。
        menuItem.action != #selector(showUpdate) || updates?.state.canCheckForUpdates == true
    }

    /// 管理窗口第一次打开时创建，关闭后保留，再次打开时回到上次的位置和视图。
    private func showManagementWindow(_ destination: ManagementModel.Destination) {
        guard let services, let collections, let updates, let statusItemController, let sheetController else { return }
        let controller =
            managementWindowController
            ?? ManagementWindowController(
                library: services.library, collections: collections, confirmation: confirmation,
                previews: sheetController.cards.previews,
                classification: services.classification, updates: updates.state, statusItem: statusItemController,
                recorder: services.clipboardRecorder, agentAccess: services.agentAccess,
                onOpenPermissionGuide: { [weak self] in self?.permissionGuide.start($0) },
                onQuickLook: { [weak self] item in self?.showManagementQuickLook(item) })
        managementWindowController = controller
        controller.onVisibilityChange = { [weak idleMemory] in idleMemory?.activityChanged() }
        // 管理窗口打开后 wdrop 是前台 App，Sheet 中粘贴没有目标（D-39），和点击 Sheet 以外的区域一样收起（SH-06）
        sheetController.hide()
        controller.show(destination)
    }

    /// U-06、D-39：管理窗口中的查看使用同一个独立窗口，内容由管理窗口选择。
    private func showManagementQuickLook(_ item: Item) {
        sheetController?.quickLook.show(
            item, on: managementWindowController?.window?.screen, aboveSheetHeight: 0, followsSheetSelection: false)
    }
}
