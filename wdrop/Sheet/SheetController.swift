import AppKit
import Capture
import Core
import OSLog
import Storage
import SwiftUI
import UniformTypeIdentifiers

/// 负责底部 Sheet 的弹出、收起和键盘处理（PRD-01 §4、§6.1）。卡片的操作见 `SheetController+Commands.swift`。
///
/// 面板在 App 启动时创建并一直保留，弹出时只调整位置并显示，保证唤出速度（SH-01）。
final class SheetController: NSObject, NSWindowDelegate {
    /// 自动粘贴用到的系统接口（CB-21）。回归测试中换成只记录调用的版本，不写系统剪贴板、不发送按键。
    struct PasteEnvironment {
        var pasteboard: NSPasteboard = .general
        var decision: () -> AutoPaste.Decision = { AutoPaste.currentDecision() }
        var isAccessibilityTrusted: () -> Bool = { AutoPaste.isAccessibilityTrusted }
        var requestAccessibility: () -> Void = { AutoPaste.requestAccessibility() }
        var sendPasteKeystroke: (pid_t) -> Void = { AutoPaste.sendPasteKeystroke(to: $0) }
        var frontmostProcessIdentifier: () -> pid_t? = { NSWorkspace.shared.frontmostApplication?.processIdentifier }
    }

    /// PRD-01 §8：弹出时弹簧滑入约 0.25 s，收起时向下滑出约 0.2 s。
    private static let showDuration: TimeInterval = 0.25
    private static let hideDuration: TimeInterval = 0.2
    private static let showAnimation = Animation.spring(duration: showDuration, bounce: 0.15)
    private static let hideAnimation = Animation.easeIn(duration: hideDuration)
    /// D-68：把键盘焦点还给前台 App 后等待多久再发送 ⌘V。实测它的窗口 7–22 ms 重新成为 key window，这里留一些余量；
    /// 等得越久，用户接着打的字越可能抢在粘贴的内容前面。
    private static let pasteDelay: Duration = .milliseconds(40)
    /// 确认卡片移除后等待多久再发送 ⌘V：让密码框所在的窗口重新成为 key window。用户刚确认完，不用抢时间。
    private static let confirmedPasteDelay: Duration = .milliseconds(100)
    /// 直接输入后，紧接着的回车留给搜索框，避免把当前选择粘贴出去。
    private static let searchReturnGracePeriod: TimeInterval = 0.2

    let model = SheetModel()
    let cards: SheetCards
    let quickLook: QuickLookController
    let drop = DropModel()
    let panel = FloatingPanel()
    let library: Library
    var database: AppDatabase { library.database }
    let toast: ToastController
    /// ST-52：复制大文件时的进度和「取消」。
    let progressToast: ProgressToastController
    let confirmation: ConfirmationController
    /// 和管理窗口共用的操作（PRD-01 §6）。
    let actions: ItemActions
    /// ST-24：「库 ▾」菜单、右键菜单和投放态中的集合。
    let collections: CollectionList
    let environment: PasteEnvironment
    /// SH-11：告知公共闲置计时器；拖出时暂时让开不触发关闭。
    var onVisibilityChange: () -> Void = {}
    private let onOpenSettings: () -> Void
    /// OB-03：提示中的「去开启」打开拖拽授权。
    private let onOpenAccessibilityGuide: () -> Void
    private var keyMonitor: Any?
    private(set) var presentationGeneration = 0
    /// SH-03：这次弹出是否由拖拽中的晃动触发。
    var isShownForDrop = false
    /// SH-46：这次弹出后有没有完成投放。晃动唤出、投放完成时，过 1 s 自动收起。
    var didDropSinceShown = false
    private var pasteGeneration = 0
    private var pasteTask: Task<Void, Never>?
    private var lastSearchInputTimestamp: TimeInterval?
    /// 按下鼠标的卡片和位置，移动超过阈值后开始拖出（PRD-01 §6.4）。
    var pendingDrag: (Item, CGPoint)?
    /// SH-28：单击（不按修饰键）的卡片，紧接着再按一次时粘贴它。
    var clickedItem: Item?
    /// 正在拖出的卡片及其实际交出的 URL（PRD-01 §6.3、ST-32）。
    var draggedItems: [Library.DragExport] = []
    /// 在 Sheet 上弹出确认卡片期间，Sheet 失去 key 状态时不收起。
    var isAskingConfirmation = false
    /// PRD-01 §6.4、D-55：拖出的卡片离开 Sheet 后，Sheet 暂时滑下去，让出下面的窗口和 Dock；拖拽结束前仍算作打开。
    private var isTuckedForDrag = false

    private struct PasteRequest {
        let generation: Int
        let processIdentifier: pid_t?
        let pasteboardChangeCount: Int
    }
    /// 每次启动只请求一次辅助功能权限，之后通过提示中的「去开启」按钮引导。
    private var hasRequestedAccessibility = false
    let logger = Logger(subsystem: AppInfo.bundleIdentifier, category: "Sheet")

    init(
        library: Library, recorder: ClipboardRecorder, collections: CollectionList, toast: ToastController,
        confirmation: ConfirmationController, updates: UpdateState = UpdateState(),
        environment: PasteEnvironment = PasteEnvironment(),
        onOpenSettings: @escaping () -> Void, onOpenManager: @escaping () -> Void,
        onInstallUpdate: @escaping () -> Void = {}, onOpenAccessibilityGuide: @escaping () -> Void = {}
    ) {
        self.library = library
        self.collections = collections
        self.toast = toast
        self.confirmation = confirmation
        self.environment = environment
        self.onOpenSettings = onOpenSettings
        self.onOpenAccessibilityGuide = onOpenAccessibilityGuide
        let progressToast = ProgressToastController()
        self.progressToast = progressToast
        actions = ItemActions(
            library: library, confirmation: confirmation, progressToast: progressToast,
            pasteboard: environment.pasteboard)
        cards = SheetCards(library: library)
        quickLook = QuickLookController(cards: cards)
        super.init()
        actions.host = self
        let actions = actions
        let hostingView = NSHostingView(
            rootView: SheetView(
                model: model, cards: cards, drop: drop, recorder: recorder, collections: collections,
                updates: updates, onOpenManager: onOpenManager, onInstallUpdate: onInstallUpdate,
                onClearShelf: { actions.clearShelf() },
                onEmptyRecentlyDeleted: { actions.emptyRecentlyDeleted() }))
        // 窗口尺寸由这里决定，不随 SwiftUI 内容变化
        hostingView.sizingOptions = []
        let container = SheetContainerView(content: hostingView)
        panel.contentView = container
        panel.initialFirstResponder = container
        panel.delegate = self
        NotificationCenter.default.addObserver(
            self, selector: #selector(windowDidResignKeyElsewhere),
            name: NSWindow.didResignKeyNotification, object: nil)
        installDropHandling(on: container)
        cards.perform = { [weak self] command in self?.perform(command) }
        quickLook.onOpen = { [weak self] item in self?.perform(.open(item)) }
        progressToast.placement = { [weak self] in
            guard let self else { return (nil, ToastController.restingBottomInset(on: nil), nil) }
            return (panel.screen, toastBottomInset, nil)
        }
    }

    /// 以动画的目标状态为准：收起动画播放期间，面板仍然可见，但已经算作收起。拖出时暂时滑下去的 Sheet 仍算作打开。
    var isShown: Bool { model.isPresented || isTuckedForDrag }

    /// SH-11：窗口保留以便快速唤出，卸载列表及视图内的图片与闲置撤销闭包。
    func releaseIdleContent() {
        guard !isShown else { return }
        quickLook.stopFollowingSelection()
        cards.suspend()
        actions.undoAction = nil
        clickedItem = nil
        pendingDrag = nil
        // 隐藏窗口也提交 SwiftUI 的卸载，避免图片等到下次显示才释放。
        panel.contentView?.layoutSubtreeIfNeeded()
    }

    /// Sheet 的高度，随卡片尺寸变化（PRD-01 §3、SH-26）。
    var height: CGFloat { cards.cardSize.sheetHeight }

    /// SH-01：再按一次收起。
    func toggle() {
        if isShown {
            hide()
        } else {
            show()
        }
    }

    /// SH-02：「暂存」「库」的快捷键。Sheet 已经打开这个标签时收起；打开着其他标签时切换过去。
    func toggle(_ tab: SheetModel.Tab) {
        if !isShown {
            show(opening: tab)
        } else if model.tab == tab {
            hide()
        } else {
            model.select(tab)
        }
    }

    /// SH-09：弹出时打开的标签：剪贴板，或上次收起时的标签（设置项）。
    private var defaultTab: SheetModel.Tab {
        let defaults = UserDefaults.standard
        guard defaults.string(forKey: Preferences.Key.sheetDefaultTab) == "lastUsed" else { return .clipboard }
        return defaults.string(forKey: Preferences.Key.sheetLastTab).flatMap(SheetModel.Tab.init) ?? .clipboard
    }

    func show() {
        show(opening: defaultTab)
    }

    /// `content` 是晃动时正在拖的内容，有内容时直接以投放态升起（SH-03）。
    private func show(opening tab: SheetModel.Tab, dropping content: DropModel.Content? = nil) {
        cancelPendingPaste()
        lastSearchInputTimestamp = nil
        isShownForDrop = false
        guard !isShown else { return }
        didDropSinceShown = false
        let start = ContinuousClock.now
        // SH-07：在鼠标所在的屏幕弹出
        guard let screen = NSScreen.withMouse else { return }
        presentationGeneration += 1

        // SH-26：卡片尺寸在弹出时生效
        cards.cardSize = CardSize.current
        // 贴着屏幕底部，盖在 Dock 上面（D-22），所以用整块屏幕而不是可见区域
        let screenFrame = screen.frame
        let frame = NSRect(
            x: screenFrame.minX,
            y: screenFrame.minY,
            width: screenFrame.width,
            height: height + SheetView.topShadowMargin
        )
        panel.setFrame(frame, display: false)
        // SH-11：同标签保留筛选和搜索；切换标签沿用原有重置规则，不抢搜索焦点。
        if model.tab != tab { cards.filterSelection = .init() }
        model.resetForPresentation(opening: tab)
        cards.previews.resumeLoading()
        collections.resumeMemberships()
        cards.resume()
        cards.selectFirst()
        // 在第一次布局之前决定，晃动唤出时看不到卡片一闪而过；收起动画被打断时，这里清掉上次留下的投放态
        if let content {
            drop.begin(content, sourceAppName: NSWorkspace.shared.frontmostApplication?.localizedName)
        } else {
            drop.end()
        }
        // PRD-02 §10：面板复用时卡片的 .task 不一定重启，重新显示也要检查已显示的引用。
        Task { [previews = cards.previews, items = cards.displayedItems] in
            for item in items { await previews.checkHealthIfNeeded(of: item) }
        }
        actions.undoAction = nil
        // D-24：复用面板时不能恢复上次的文本编辑焦点；之后点击、⌘F 和直接打字仍可聚焦搜索。
        panel.makeFirstResponder(panel.contentView)
        // SH-08：非激活面板成为 key window，但不激活 wdrop
        panel.makeKeyAndOrderFront(nil)
        // 先以收起状态完成一次布局，滑入动画才有起点（第一次弹出时视图还没有布局过）
        panel.contentView?.layoutSubtreeIfNeeded()
        installKeyMonitor()
        if !drop.isActive { quickLook.followSelection() }
        withAnimation(Self.showAnimation) {
            model.isPresented = true
        } completion: {
            #if DEBUG
                self.logState(after: "show finished", duration: ContinuousClock.now - start, screen: nil)
            #endif
        }
        onVisibilityChange()
        moveToasts()

        #if DEBUG
            logState(after: "show", duration: ContinuousClock.now - start, screen: screen)
        #endif
    }

    /// SH-03、D-62：拖拽中晃动鼠标时直接以投放态升起，不等鼠标进入 Sheet。投放态保持到拖拽结束。
    /// Sheet 接收不了正在拖的内容时，只是弹出 Sheet。
    func showForDrop(from pasteboard: NSPasteboard = NSPasteboard(name: .drag)) {
        guard !isShown else { return }
        show(opening: defaultTab, dropping: Self.droppableContent(of: pasteboard))
        isShownForDrop = true
    }

    /// SH-03：晃动唤出后，拖拽在 Sheet 以外的地方结束（或按 Esc 取消）时，0.3 s 后自动收起。
    /// SH-46：投放完成时回到普通状态并定位到新条目，1 s 后自动收起（设置项，默认开）。
    /// 这里不能结束投放态：在 Sheet 上松手时，投放的回调可能比松开鼠标的事件晚到，还要用到它。
    func dragDidEnd() {
        guard isShownForDrop else { return }
        if didDropSinceShown, !UserDefaults.standard.bool(forKey: Preferences.Key.sheetHidesAfterShakeDrop) {
            isShownForDrop = false
            return
        }
        let generation = presentationGeneration
        let delay: Duration = didDropSinceShown ? .seconds(1) : .milliseconds(300)
        Task {
            try? await Task.sleep(for: delay)
            guard self.isShownForDrop, self.presentationGeneration == generation else { return }
            self.hide()
        }
    }

    /// `completion` 在收起动画结束后调用；收起动画播放期间又弹出时，面板不移除，`completion` 仍然调用。
    func hide(completion: (() -> Void)? = nil) {
        guard isShown else { return }
        let start = ContinuousClock.now
        lastSearchInputTimestamp = nil
        isShownForDrop = false
        isTuckedForDrag = false
        presentationGeneration += 1
        let generation = presentationGeneration
        // SH-09：记住这次的标签，仅在变化时写入 UserDefaults，避免每次收起触发全局设置重算与 Keychain 读取。
        if UserDefaults.standard.string(forKey: Preferences.Key.sheetLastTab) != model.tab.rawValue {
            UserDefaults.standard.set(model.tab.rawValue, forKey: Preferences.Key.sheetLastTab)
        }
        model.cancelPendingSearchInput()
        quickLook.stopFollowingSelection()
        cards.collapseStack()
        model.isCommandHeld = false
        removeKeyMonitor()
        withAnimation(Self.hideAnimation) {
            model.isPresented = false
        } completion: {
            defer { completion?() }
            // 收起动画播放期间又弹出时，不能移除面板
            guard !self.isShown, self.presentationGeneration == generation else { return }
            self.panel.orderOut(nil)
            // 投放态跟着 Sheet 一起滑出，滑完再清除，收起时不会露出卡片
            self.drop.end()
            #if DEBUG
                self.logState(after: "hide finished", duration: ContinuousClock.now - start, screen: nil)
            #endif
        }
        onVisibilityChange()
        moveToasts()
    }

    /// PRD-01 §6.4、D-55：拖出的卡片离开 Sheet 时，Sheet 向下滑出并移除面板，让出下面的窗口和 Dock。
    /// 只是暂时让开：标签、搜索、筛选和选中的卡片都不变，拖拽结束后由 `restoreAfterDrag()` 决定是否升回来。
    func tuckForDrag() {
        guard model.isPresented, !isTuckedForDrag else { return }
        isTuckedForDrag = true
        quickLook.stopFollowingSelection()
        let generation = presentationGeneration
        withAnimation(Self.hideAnimation) {
            model.isPresented = false
        } completion: {
            guard self.isTuckedForDrag, !self.model.isPresented, self.presentationGeneration == generation else {
                return
            }
            self.panel.orderOut(nil)
        }
        moveToasts()
    }

    /// 拖拽结束时 Sheet 还在暂时让开（拖出没有完成，或设置为拖出后不收起）：原样升回来，继续接收键盘输入。
    func restoreAfterDrag() {
        guard isTuckedForDrag else { return }
        isTuckedForDrag = false
        panel.makeKeyAndOrderFront(nil)
        quickLook.followSelection()
        withAnimation(Self.showAnimation) {
            model.isPresented = true
        }
        moveToasts()
    }

    /// Sheet 主体在屏幕上的区域。拖出卡片到阴影处就算离开（D-55）。
    var visibleFrame: NSRect {
        NSRect(x: panel.frame.minX, y: panel.frame.minY, width: panel.frame.width, height: height)
            .insetBy(dx: SheetView.sideInset, dy: 0)
    }

    // SH-06：点击 Sheet 以外的区域时收起。其他窗口获得焦点时，面板会失去 key 状态。
    // 拖出时 Sheet 暂时让开，移除面板也会失去 key 状态，这时不收起。
    func windowDidResignKey(_ notification: Notification) {
        guard !isAskingConfirmation, !isTuckedForDrag else { return }
        // D-89：编辑卡片开着时，焦点可能只是交给了卡片（打开卡片、点击卡片）
        if TextEntryController.presented != nil {
            hideIfFocusLeft()
        } else {
            hide()
        }
    }

    /// SH-06、D-89：编辑卡片有焦点时点击外面，失去 key 状态的是卡片，Sheet 收不到自己的通知，在这里补上。
    @objc private func windowDidResignKeyElsewhere(_ notification: Notification) {
        guard let entry = TextEntryController.presented, entry.owns(notification.object as? NSWindow) else { return }
        hideIfFocusLeft()
    }

    /// SH-06、D-89：焦点在 Sheet 和编辑卡片之间切换不算点击外面；落到其他窗口或其他 App 时收起 Sheet，卡片留着。
    /// 失去 key 状态时新的 key window 还没定下来，等这次切换完成再看。
    private func hideIfFocusLeft() {
        guard !isAskingConfirmation, !isTuckedForDrag else { return }
        let generation = presentationGeneration
        Task { [weak self] in
            guard let self, self.isShown, self.presentationGeneration == generation,
                !self.isAskingConfirmation, !self.isTuckedForDrag
            else { return }
            let keyWindow = NSApp.keyWindow
            guard keyWindow !== self.panel, TextEntryController.presented?.owns(keyWindow) != true else { return }
            self.hide()
        }
    }

    /// 显示提示：Sheet 打开时浮在它上方（PRD-01 设计稿），收起后在 Dock 上方（D-57）。有进度提示时放在它上面（ST-52）。
    func showToast(
        _ message: LocalizedStringKey, systemImage: String = "checkmark", action: ToastController.Action? = nil
    ) {
        toast.show(
            message, systemImage: systemImage, on: panel.screen,
            bottomInset: toastBottomInset + progressToast.occupiedHeight, action: action)
    }

    var agentApprovalPlacement: (NSScreen?, CGFloat?) {
        guard model.isPresented else { return (nil, nil) }
        return (panel.screen, toastBottomInset + progressToast.occupiedHeight)
    }

    /// 提示卡片的底边到屏幕底边的距离：Sheet 打开时浮在它上方，收起或拖出时暂时让开后在 Dock 上方（D-57）。
    /// 看的是 Sheet 有没有显示出来，所以用 `model.isPresented` 而不是 `isShown`。
    private var toastBottomInset: CGFloat {
        model.isPresented ? height + 12 : ToastController.restingBottomInset(on: panel.screen)
    }

    /// D-57：Sheet 弹出、收起时，提示跟着移到新的位置，动画和 Sheet 的滑入、滑出同步；
    /// 开启「减弱动态效果」时直接移过去。在改完 `model.isPresented` 之后调用。
    private func moveToasts() {
        let animated = !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        NSAnimationContext.runAnimationGroup { context in
            context.duration = model.isPresented ? Self.showDuration : Self.hideDuration
            context.timingFunction = CAMediaTimingFunction(name: model.isPresented ? .easeOut : .easeIn)
            progressToast.move(animated: animated)
            toast.move(
                on: panel.screen, bottomInset: toastBottomInset + progressToast.occupiedHeight, animated: animated)
        }
    }

    // MARK: - 键盘

    // 搜索框有焦点时，Esc 等按键会先被文本框处理，所以在事件到达文本框之前拦截。
    // 方向键、回车等快捷键（PRD-01 §6.1）也在这里处理。
    private func installKeyMonitor() {
        guard keyMonitor == nil else { return }
        keyMonitor = NSEvent.addLocalMonitorForEvents(
            matching: [.keyDown, .flagsChanged, .scrollWheel, .leftMouseDown, .leftMouseDragged, .leftMouseUp]
        ) { [weak self] event in
            guard let self, event.window === self.panel else { return event }
            switch event.type {
            case .scrollWheel:
                return Self.horizontalScroll(from: event) ?? event
            case .leftMouseDown, .leftMouseDragged, .leftMouseUp:
                return self.handleMouse(event) ? nil : event
            default:
                break
            }
            if event.type == .flagsChanged {
                // D-25：只按住 ⌘ 时，前 9 张卡片显示序号
                self.model.isCommandHeld =
                    event.modifierFlags.intersection([.command, .shift, .option, .control]) == .command
                return event
            }
            return self.handleKeyDown(event) ? nil : event
        }
    }

    private func removeKeyMonitor() {
        if let keyMonitor {
            NSEvent.removeMonitor(keyMonitor)
        }
        keyMonitor = nil
    }

    /// 返回 true 表示按键已处理，不再传给文本框。
    private func handleKeyDown(_ event: NSEvent) -> Bool {
        // 输入法正在组字（如拼音）时，所有按键都交给输入法：Esc 取消组字、回车确认，不能被这里拦截
        let editor = panel.firstResponder as? NSTextView
        if let editor, editor.hasMarkedText() {
            return false
        }
        // 投放态下看不到卡片，不能操作它们，只有 Esc 收起 Sheet（PRD-01 §7）
        if drop.isActive, event.keyCode != 53 {
            return true
        }

        // 方向键的事件自带 .function 和 .numericPad，所以只比较 ⌘⇧⌥⌃ 四个修饰键
        let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
        let key = event.charactersIgnoringModifiers?.lowercased()
        if Self.isTextInput(event) {
            lastSearchInputTimestamp = event.timestamp
        } else if event.keyCode != 36, event.keyCode != 76 {
            lastSearchInputTimestamp = nil
        }
        // D-24：非激活面板也要把编辑快捷键送到当前文本框。⌘C 没有文字选区时仍复制卡片。
        if let editor, key != "c" || editor.selectedRange().length > 0,
            TextEditingKeys.perform(event, in: panel)
        {
            return true
        }
        switch (event.keyCode, modifiers) {
        case (53, _):  // Esc（SH-06、D-24）：先关闭快速查看，再清空并收起搜索，最后收起 Sheet
            if quickLook.isShown && !quickLook.isMiniaturized {
                quickLook.hide()
            } else if model.isSearchExpanded {
                model.collapseSearch()
            } else {
                hide()
            }
            return true

        case (48, []), (48, .shift):  // ⇥ / ⇧⇥：切换区域标签。搜索框有焦点时也切换，而不是在控件之间移动焦点
            model.cycleTab(by: modifiers.contains(.shift) ? -1 : 1)
            return true

        case (123, .command), (124, .command):  // ⌘← / ⌘→（D-26）：切换到左边 / 右边的区域标签，不移动光标
            model.cycleTab(by: event.keyCode == 124 ? 1 : -1)
            return true

        case (123, []), (124, []), (123, .shift), (124, .shift):
            // ← / →：选择上一张 / 下一张卡片；搜索框有焦点时也是（PRD-01 §13 第 3 条）。⇧← / ⇧→ 扩展多选（PRD-01 §6.3）
            guard !cards.items.isEmpty else { return false }
            cards.moveSelection(by: event.keyCode == 124 ? 1 : -1, extending: modifiers == .shift)
            #if DEBUG
                PreviewDisplayProbe.didHandleArrow?(event.windowNumber, cards.selection)
            #endif
            return true

        case (36, []), (76, []), (36, .shift), (76, .shift):  // ↩ / ⇧↩（CB-21、CB-22、CB-25）
            let elapsed = lastSearchInputTimestamp.map { event.timestamp - $0 }
            lastSearchInputTimestamp = nil
            if let elapsed, elapsed >= 0, elapsed < Self.searchReturnGracePeriod {
                return false
            }
            let selection = cards.selectedItems
            if !selection.isEmpty {
                perform(.paste(selection, plainText: modifiers == .shift))
            }
            return true

        case (51, .command):  // ⌘⌫：编辑搜索词，或删除选中的卡片（CB-34）
            if let editor {
                editor.deleteToBeginningOfLine(nil)
            } else {
                let selection = cards.selectedItems
                if !selection.isEmpty {
                    perform(.delete(selection))
                }
            }
            return true

        case (49, []) where !(model.isSearchFocused && !model.query.isEmpty):
            // 空格：打开或关闭快速查看；搜索框里已有搜索词时作为输入（PRD-01 §6.1）
            if quickLook.isMiniaturized {
                quickLook.restoreMiniaturizedWindow()
            } else if quickLook.isShown {
                quickLook.hide()
            } else if let selected = cards.selectedItem {
                perform(.quickLook(selected))
            }
            return true

        default:
            break
        }

        guard modifiers == .command, let key else {
            return handleTyping(event)
        }
        switch key {
        case "f":  // ⌘F：聚焦搜索框并全选。文本框获得焦点时会自动全选
            if model.isSearchFocused {
                NSApp.sendAction(#selector(NSText.selectAll(_:)), to: nil, from: nil)
            } else {
                model.requestSearchFocus()
            }
        case ",":  // ⌘,：打开设置。设置窗口激活 wdrop 后，Sheet 失去 key 状态并收起
            onOpenSettings()
        case "1"..."9":  // ⌘1–⌘9（CB-23）
            if let item = cards.item(at: Int(key)! - 1) {
                perform(.paste([item], plainText: false))
            }
        case "c":
            let selection = cards.selectedItems
            if !selection.isEmpty { perform(.copy(selection)) }
        case "z":  // ⌘Z：焦点在卡片时撤销删除或钉住
            guard let undoAction = actions.undoAction else { return false }
            actions.undoAction = nil
            undoAction()
        case "p":  // ⌘P：钉住到库
            let selection = cards.selectedItems
            if !selection.isEmpty { perform(.pin(selection)) }
        case "o":  // ⌘O：用默认 App 打开
            if let selected = cards.selectedItem { perform(.open(selected)) }
        case "r":  // ⌘R：在 Finder 中显示
            if let selected = cards.selectedItem { perform(.revealInFinder(selected)) }
        case "e":  // ⌘E：修改内容和名称（ST-26），不能修改内容时重命名（ST-25）。多选和「最近删除」中不可用
            if let selected = cards.selectedItem, cards.selectedIDs.count == 1, selected.deletedAt == nil {
                perform(.edit(selected))
            }
        default:
            return false
        }
        return true
    }

    /// PRD-01 §3：鼠标滚轮的纵向滚动转为横向，卡片区只能横向滚动；开启平滑滚动的鼠标同样转换。
    /// 触控板保持原生的横向滑动（D-56），已经带横向分量的滚动（如按住 ⇧ 滚动）也不转换，返回 nil。
    static func horizontalScroll(from event: NSEvent) -> NSEvent? {
        guard !isTrackpadGesture(event), event.scrollingDeltaX == 0, event.scrollingDeltaY != 0,
            let scroll = event.cgEvent?.copy()
        else { return nil }
        // 滚轮向下（下一张）对应向右滚动。写入行数时，系统会按它重算同一轴的点数和定点数，
        // 所以先读出全部，再先写行数、后写点数和定点数；精确滚动的位移在点数里。
        let lines = scroll.getIntegerValueField(.scrollWheelEventDeltaAxis1)
        let points = scroll.getDoubleValueField(.scrollWheelEventPointDeltaAxis1)
        let fixedPoints = scroll.getDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1)
        scroll.setIntegerValueField(.scrollWheelEventDeltaAxis1, value: 0)
        scroll.setIntegerValueField(.scrollWheelEventDeltaAxis2, value: lines)
        scroll.setDoubleValueField(.scrollWheelEventPointDeltaAxis1, value: 0)
        scroll.setDoubleValueField(.scrollWheelEventPointDeltaAxis2, value: points)
        scroll.setDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1, value: 0)
        scroll.setDoubleValueField(.scrollWheelEventFixedPtDeltaAxis2, value: fixedPoints)
        return NSEvent(cgEvent: scroll)
    }

    /// D-56：是否是触控板（或妙控鼠标）的手势滚动：精确滚动、带手势阶段，并且直接来自硬件。
    /// 平滑滚动工具（LinearMouse、Mos 等）会把滚轮改成精确滚动，有的还模拟手势阶段和惯性，
    /// 但这些事件由工具的进程重新发出，带着它的进程号；硬件产生的事件进程号是 0。
    static func isTrackpadGesture(_ event: NSEvent) -> Bool {
        guard event.hasPreciseScrollingDeltas, !event.phase.isEmpty || !event.momentumPhase.isEmpty else {
            return false
        }
        return event.cgEvent?.getIntegerValueField(.eventSourceUnixProcessID) == 0
    }

    /// 直接输入即搜索（PRD-01 §6.1）：搜索框没有焦点时，先聚焦，再把这个按键补发给它。
    private func handleTyping(_ event: NSEvent) -> Bool {
        guard !model.isSearchFocused, Self.isTextInput(event) else { return false }
        model.requestSearchFocus(replaying: event)
        return true
    }

    /// 是否是会输入文字的按键：排除带 ⌘ / ⌃ 的快捷键、回车 / Tab / 删除等控制字符，以及方向键等功能键。
    private static func isTextInput(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.isDisjoint(with: [.command, .control]),
            let scalar = event.characters?.unicodeScalars.first
        else { return false }
        // 方向键、F1 等功能键的字符在 Unicode 私用区 U+F700–U+F8FF
        return !CharacterSet.controlCharacters.contains(scalar) && !(0xF700...0xF8FF).contains(scalar.value)
    }

    // MARK: - 粘贴

    /// CB-21：写入剪贴板 → 收起 Sheet → 发送 ⌘V。`write` 负责把内容写入剪贴板，`recordUse` 负责记下这次使用。
    ///
    /// D-68：不等收起动画播完。Sheet 开始滑出时就交出键盘焦点，用户接着打的字才不会被 Sheet 吞掉，
    /// 也不会抢在粘贴的内容前面。
    func paste(writing write: (NSPasteboard) -> Void, recordingUse recordUse: @escaping () throws -> Void) {
        cancelPendingPaste()
        let start = ContinuousClock.now
        let processIdentifier = environment.frontmostProcessIdentifier()
        write(environment.pasteboard)
        let request = PasteRequest(
            generation: pasteGeneration, processIdentifier: processIdentifier,
            pasteboardChangeCount: environment.pasteboard.changeCount)
        let screen = panel.screen
        #if DEBUG
            let secureInputAtReturn = AutoPaste.isSecureInputEnabled
        #endif
        // CB-24、D-68：Sheet 滑完再记录，卡片不会在滑出途中换位，写数据库也不耽误粘贴
        hide {
            do {
                try recordUse()
            } catch {
                self.report(error)
            }
        }
        // 非激活面板是 key window 时 NSApp.isActive 也是 true，所以能让出焦点，面板留在屏幕上继续滑出。
        // wdrop 自己是前台 App 时（管理窗口打开着）不能这样做，否则会切到后台；这时没有粘贴目标，只复制（D-39）
        if processIdentifier != ProcessInfo.processInfo.processIdentifier {
            NSApp.deactivate()
        }
        pasteTask = Task {
            defer {
                if self.pasteGeneration == request.generation {
                    self.pasteTask = nil
                }
            }
            // 前台 App 的窗口重新成为 key window 之后，⌘V 才能落到它的光标处
            do {
                try await Task.sleep(for: Self.pasteDelay)
            } catch {
                return
            }
            guard let decision = await self.finishPaste(on: screen, request: request) else { return }
            #if DEBUG
                self.logPaste(
                    decision, secureInputAtReturn: secureInputAtReturn, duration: ContinuousClock.now - start)
            #endif
        }
    }

    /// CB-21：重新打开 Sheet 或开始新的粘贴时，撤销旧任务和它弹出的确认卡片。
    private func cancelPendingPaste() {
        pasteGeneration += 1
        pasteTask?.cancel()
        pasteTask = nil
        confirmation.cancel()
    }

    /// CB-21：等待焦点恢复或用户确认期间，目标、剪贴板和操作本身都必须保持有效。
    private func canFinishPaste(_ request: PasteRequest) -> Bool {
        !Task.isCancelled && request.generation == pasteGeneration && !isShown
            && NSApp.keyWindow == nil && request.processIdentifier != nil
            && environment.frontmostProcessIdentifier() == request.processIdentifier
            && environment.pasteboard.changeCount == request.pasteboardChangeCount
    }

    /// 按当前状态发送 ⌘V、先请用户确认，或者只复制并提示原因（PRD-04 §5 第 3–5 步，PRD-01 §11）。
    private func finishPaste(on screen: NSScreen?, request: PasteRequest) async -> AutoPaste.Decision? {
        guard canFinishPaste(request), let processIdentifier = request.processIdentifier else { return nil }
        let decision = environment.decision()
        switch decision {
        case .paste:
            environment.sendPasteKeystroke(processIdentifier)
        case .confirmFirst:
            guard await askPasteConfirmation(on: screen) else { return nil }
            // 确认卡片移除后，等密码框所在的窗口重新成为 key window
            do {
                try await Task.sleep(for: Self.confirmedPasteDelay)
            } catch {
                return nil
            }
            guard canFinishPaste(request), environment.isAccessibilityTrusted() else { return nil }
            environment.sendPasteKeystroke(processIdentifier)
        case .copyOnly:
            // PRD-00 §10：首次在 Sheet 中按回车粘贴时请求辅助功能权限
            if !hasRequestedAccessibility {
                hasRequestedAccessibility = true
                environment.requestAccessibility()
            }
            toast.show(
                "Copied. Press ⌘V to paste.", systemImage: "doc.on.clipboard", on: screen,
                action: .init(title: "Turn On", perform: onOpenAccessibilityGuide))
        }
        return decision
    }

    /// D-23：安全输入状态下，先请用户确认再粘贴。取消时内容仍在剪贴板中。
    private func askPasteConfirmation(on screen: NSScreen?) async -> Bool {
        let confirmed = await confirmation.ask(
            .init(
                systemImage: "lock.fill",
                title: "Paste into a password field?",
                message:
                    "This field uses secure input, so wdrop doesn't paste automatically. The content is already on the clipboard.",
                confirmTitle: "Paste"
            ),
            on: screen
        )
        #if DEBUG
            logger.notice("paste confirmation: confirmed=\(confirmed)")
        #endif
        return confirmed
    }

    // MARK: - 调试

    #if DEBUG
        /// 技术验证 V-2 用：记录粘贴的结果，以及按下回车时和发送 ⌘V 前的安全输入状态。
        private func logPaste(_ decision: AutoPaste.Decision, secureInputAtReturn: Bool, duration: Duration) {
            let frontmost = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "-"
            let elapsed = duration.formatted(.units(allowed: [.milliseconds], fractionalPart: .show(length: 1)))
            logger.notice(
                """
                paste: decision=\(String(describing: decision), privacy: .public) \
                trusted=\(AutoPaste.isAccessibilityTrusted) secureInputAtReturn=\(secureInputAtReturn) \
                secureInputNow=\(AutoPaste.isSecureInputEnabled) frontmost=\(frontmost, privacy: .public) \
                elapsed=\(elapsed, privacy: .public)
                """
            )
        }

        /// 技术验证 V-1 用：记录焦点和位置，确认 Sheet 没有激活 wdrop。
        /// 注意：非激活面板成为 key window 时，`NSApp.isActive` 也会变成 true，但系统并没有切换前台 App，
        /// 所以这里记录的是系统认为的前台 App。
        private func logState(after action: String, duration: Duration?, screen: NSScreen?) {
            let frontmost = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "-"
            let elapsed =
                duration.map { $0.formatted(.units(allowed: [.milliseconds], fractionalPart: .show(length: 1))) } ?? "-"
            logger.notice(
                """
                \(action, privacy: .public): frontmost=\(frontmost, privacy: .public) \
                panelKey=\(self.panel.isKeyWindow) \
                visible=\(self.panel.isVisible) onActiveSpace=\(self.panel.isOnActiveSpace) \
                screen=\(screen?.localizedName ?? "-", privacy: .public) screens=\(NSScreen.screens.count) \
                frame=\(NSStringFromRect(self.panel.frame), privacy: .public) elapsed=\(elapsed, privacy: .public)
                """
            )
        }
    #endif
}

#if DEBUG
    /// 调试命令用：在 App 内部模拟点击和按键，验证焦点流程（见 DebugCommands）。
    extension SheetController {
        /// 当前的区域标签，供回归测试检查。
        var debugTab: SheetModel.Tab { model.tab }

        /// 模拟点击 Sheet 右侧的空白处。
        func debugClickBackground() {
            let point = NSPoint(x: panel.frame.width - 100, y: panel.frame.height / 2)
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                if let event = NSEvent.mouseEvent(
                    with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: panel.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
                {
                    NSApp.postEvent(event, atStart: false)
                }
            }
        }

        /// 弹出安全输入的确认卡片，只记录结果：不写剪贴板，也不发送 ⌘V。
        func debugAskPasteConfirmation() {
            Task {
                _ = await askPasteConfirmation(on: NSScreen.withMouse)
            }
        }

        /// D-87、ST-25：写入样本：两个集合、属于一个或两个集合的条目、没有集合的条目、改过名的条目和一条链接。
        func debugSeedCollectionCards() {
            do {
                let work = try database.createCollection(named: "工作")
                let ideas = try database.createCollection(named: "灵感")
                func add(
                    _ text: String, app: String, bundleID: String, kind: ItemKind = .text, name: String? = nil,
                    to collections: [ItemCollection]
                ) throws {
                    let item = try database.insert(
                        Item(
                            zone: .library, kind: kind, title: text, searchText: text, sourceApp: bundleID,
                            sourceAppName: app),
                        representations: [
                            .init(itemIndex: 0, type: UTType.utf8PlainText.identifier, data: Data(text.utf8))
                        ])
                    if let name { try database.rename(item.id, to: name) }
                    for collection in collections { try database.addItems([item.id], to: collection.id) }
                }
                try add("没有集合的条目", app: "备忘录", bundleID: "com.apple.Notes", to: [])
                try add("属于工作集合", app: "Safari", bundleID: "com.apple.Safari", to: [work])
                try add("改过名称的条目", app: "访达", bundleID: "com.apple.finder", name: "我起的名称", to: [work])
                try add("同时属于两个集合", app: "终端", bundleID: "com.apple.Terminal", to: [work, ideas])
                try add(
                    "https://example.com/a", app: "Safari", bundleID: "com.apple.Safari", kind: .link, to: [ideas])
                // 敏感内容：打码时不显示用户起的名称（CB-15）
                try add("样本内容", app: "备忘录", bundleID: "com.apple.Notes", name: "不该看到的名称", to: [work])
                if let first = try database.items(in: .library).first {
                    try database.setSensitive(true, for: [first.id])
                }
                // 富文本：只改名称时保留格式，改内容时提示（ST-26）
                let rich = NSAttributedString(
                    string: "富文本样本", attributes: [.font: NSFont.boldSystemFont(ofSize: 13)])
                var richItem = Item(
                    zone: .library, kind: .richText, title: "富文本样本", searchText: "富文本样本",
                    sourceApp: "com.apple.Safari", sourceAppName: "Safari")
                richItem.contentHash = "debug-rich-text"
                try database.insert(
                    richItem,
                    representations: [
                        .init(
                            itemIndex: 0, type: UTType.rtf.identifier,
                            data: rich.rtf(from: NSRange(location: 0, length: rich.length)) ?? Data()),
                        .init(itemIndex: 0, type: UTType.utf8PlainText.identifier, data: Data("富文本样本".utf8)),
                    ])
            } catch {
                report(error)
            }
        }

        /// CB-36、D-90：写入样本：两条刚复制的文字，用来检查修改内容和钉住后的顺序。
        func debugSeedClipboardCards() {
            do {
                for (text, seconds) in [("较早复制的文字", 120.0), ("较晚复制的文字", 60.0)] {
                    try database.insert(
                        Item(
                            zone: .clipboard, kind: .text, title: text, searchText: text, sourceApp: "com.apple.Notes",
                            sourceAppName: "备忘录", createdAt: .now.addingTimeInterval(-seconds)),
                        representations: [
                            .init(itemIndex: 0, type: UTType.utf8PlainText.identifier, data: Data(text.utf8))
                        ])
                }
            } catch {
                report(error)
            }
        }

        func debugShowFirstCollection() {
            if let first = collections.summaries.first {
                model.showLibrary(.collection(first.id))
            }
        }

        func debugLogSelectedItem() {
            guard let id = cards.selection, let item = try? database.item(id: id) else {
                logger.notice("selected: none")
                return
            }
            logger.notice(
                """
                selected: kind=\(item.kind.rawValue, privacy: .public) title=\(item.title, privacy: .public) \
                renamed=\(item.isRenamed) editable=\(item.isContentEditable) zone=\(item.zone.rawValue, privacy: .public) \
                text=\(item.searchText, privacy: .public) \
                formats=\((try? self.database.representations(of: item).map(\.type)) ?? [], privacy: .public)
                """
            )
        }

        func debugLogFocus() {
            let editor = panel.firstResponder as? NSTextView
            logger.notice(
                """
                focus: searchFocused=\(self.model.isSearchFocused) queryLength=\(self.model.query.count) \
                tab=\(String(describing: self.model.tab), privacy: .public) \
                libraryView=\(String(describing: self.model.libraryView), privacy: .public) \
                cards=\(self.cards.items.count) selectedKind=\(self.cards.selectedItem.map { $0.kind.rawValue } ?? "-", privacy: .public) \
                markedText=\(editor?.hasMarkedText() ?? false) \
                firstResponder=\(self.panel.firstResponder.map { String(describing: type(of: $0)) } ?? "-", privacy: .public)
                """
            )
        }
    }
#endif
