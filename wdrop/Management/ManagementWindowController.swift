import AppKit
import Capture
import Core
import OSLog
import Search
import Storage
import SwiftUI

/// 管理窗口（PRD-01 §9、MW-01）：标准 macOS 窗口，左边是侧边栏，右边是网格或列表；设置也在这个窗口中（D-61）。
/// 用 AppKit 管理，才能从菜单栏菜单和 Sheet 直接打开；工具栏和标题由 SwiftUI 提供。
final class ManagementWindowController: NSWindowController, NSWindowDelegate, ItemActions.Host {
    let model: ManagementModel
    /// SH-11：窗口可见性改变时更新公共闲置计时器。
    var onVisibilityChange: () -> Void = {}
    var isShown: Bool { model.isWindowOpen }
    private let actions: ItemActions
    private let toast = ToastController()
    private let progressToast: ProgressToastController
    /// 提示的底边到窗口底边的距离。
    private static let toastInset: CGFloat = 24

    init(
        library: Library, collections: CollectionList, confirmation: ConfirmationController, previews: PreviewLoader,
        classification: ClassificationController, updates: UpdateState, statusItem: StatusItemController,
        recorder: ClipboardRecorder, agentAccess: AgentAccessController,
        onOpenPermissionGuide: @escaping (GuidedPermission) -> Void,
        onQuickLook: @escaping (Item) -> Void = { _ in }
    ) {
        let progressToast = ProgressToastController()
        self.progressToast = progressToast
        actions = ItemActions(library: library, confirmation: confirmation, progressToast: progressToast)
        model = ManagementModel(library: library, collections: collections, actions: actions, previews: previews)
        model.onQuickLook = onQuickLook

        let hostingController = NSHostingController(
            rootView: ManagementView(
                model: model, classification: classification, updates: updates, statusItem: statusItem,
                recorder: recorder, agentAccess: agentAccess,
                onOpenPermissionGuide: onOpenPermissionGuide))
        // 工具栏和窗口标题由 SwiftUI 的 .toolbar 和 .navigationTitle 提供
        hostingController.sceneBridgingOptions = [.toolbars, .title]
        let window = NSWindow(contentViewController: hostingController)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        // MW-01、D-61：使用紧凑的原生标题栏，减少窗口按钮与区域切换之间的空白。
        window.toolbarStyle = .unifiedCompact
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 760, height: 480)
        window.setContentSize(NSSize(width: 1_040, height: 680))
        super.init(window: window)
        window.delegate = self
        actions.host = self
        // 记住窗口的位置和大小；第一次打开时居中
        if !window.setFrameUsingName(Self.frameName) {
            window.center()
        }
        window.setFrameAutosaveName(Self.frameName)
        progressToast.placement = { [weak self] in
            guard let window = self?.window else { return (nil, ToastController.restingBottomInset(on: nil), nil) }
            return Self.placement(in: window)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private static let frameName = "ManagementWindow"

    /// 打开窗口，「管理与设置」回到上次看的位置，⌘, 打开上次看的设置页（D-63）。
    func show(_ destination: ManagementModel.Destination) {
        model.previews.resumeLoading()
        model.collections.resumeMemberships()
        model.isWindowOpen = true
        model.open(destination)
        // PRD-00 §11：打开管理窗口时临时显示 Dock 图标，关闭后隐藏；Sheet 打开时也要成为前台（MW-01）
        DockIcon.present(self)
        onVisibilityChange()
    }

    func windowWillClose(_ notification: Notification) {
        // 关闭后不再观察数据库
        model.isWindowOpen = false
        toast.dismiss()
        DockIcon.windowWillClose(window)
        onVisibilityChange()
    }

    /// SH-11：只卸载浏览内容与闲置撤销闭包；设置页面的未保存输入和窗口布局继续保留。
    func releaseIdleContent() {
        actions.undoAction = nil
        model.releaseIdleContent()
        window?.contentView?.layoutSubtreeIfNeeded()
    }

    /// 提示显示在窗口底部的正中间，浮在内容上面。
    private static func placement(in window: NSWindow) -> (screen: NSScreen?, bottomInset: CGFloat, centerX: CGFloat?) {
        guard let screen = window.screen else { return (nil, ToastController.restingBottomInset(on: nil), nil) }
        return (screen, window.frame.minY - screen.frame.minY + toastInset, window.frame.midX)
    }

    // MARK: - ItemActions.Host

    var screen: NSScreen? { window?.screen }

    func showToast(_ message: LocalizedStringKey, systemImage: String, action: ToastController.Action?) {
        guard let window else { return }
        let (screen, bottomInset, centerX) = Self.placement(in: window)
        toast.show(
            message, systemImage: systemImage, on: screen, bottomInset: bottomInset + progressToast.occupiedHeight,
            centerX: centerX, action: action)
    }

    func withConfirmation<T>(_ body: () async -> T) async -> T {
        await body()
    }

    func withTextEntry<T>(_ body: () async -> T) async -> T {
        await body()
    }

    func runModal<T>(_ body: () -> T) -> T {
        body()
    }

    func didHandOff() {}
}

/// D-61：在 SwiftUI 更新工具栏的同一轮更新里应用标题栏底色。
/// 设置页使用透明标题栏，鼠标移到顶部时不会浮出空白底栏。
struct ManagementTitlebarAppearance: NSViewRepresentable {
    let isTransparent: Bool

    func makeNSView(context: Context) -> TitlebarView {
        let view = TitlebarView(frame: .zero)
        view.isTransparent = isTransparent
        return view
    }

    func updateNSView(_ view: TitlebarView, context: Context) {
        view.isTransparent = isTransparent
    }

    final class TitlebarView: NSView {
        var isTransparent = false {
            didSet { updateTitlebar() }
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            updateTitlebar()
        }

        private func updateTitlebar() {
            guard let window, window.titlebarAppearsTransparent != isTransparent else { return }
            window.titlebarAppearsTransparent = isTransparent
        }
    }
}

#if DEBUG
    /// 调试命令用：切换侧边栏中的位置和视图（见 DebugCommands）。
    extension ManagementWindowController {
        static let debugCommands =
            [
                "show", "library", "collection", "category", "recentlyDeleted", "clipboard", "storage", "grid", "list",
                "selectAll", "sortByName", "scrollDown", "hoverTitlebar", "sharpestScreen",
            ] + SettingsPage.allCases.map { "settings." + $0.rawValue }

        func debugPerform(_ command: String) {
            switch command {
            case "library": model.section = .library
            case "collection": model.section = model.collections.summaries.first.map { .collection($0.id) }
            case "category": model.section = model.categories.first.map { .category($0.value) }
            case "recentlyDeleted": model.section = .recentlyDeleted
            case "clipboard": model.section = .clipboard
            case "storage": model.section = .settings(.storage)
            case "grid": model.layout = .grid
            case "list": model.layout = .list
            case "selectAll": model.selectAll()
            case "sortByName": model.sortOrder = [KeyPathComparator(\.sortTitle, order: .forward)]
            case "scrollDown":
                // D-61：把内容区往下滚一段，检查内容滚到窗口顶部时的样子
                func scrollViews(in view: NSView) -> [NSScrollView] {
                    (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap(scrollViews(in:))
                }
                let detail = window?.contentView.map(scrollViews(in:))?.max { $0.frame.width < $1.frame.width }
                if let detail {
                    let clip = detail.contentView
                    clip.scroll(to: NSPoint(x: clip.bounds.minX, y: clip.bounds.minY + 160))
                    detail.reflectScrolledClipView(clip)
                }
            case "sharpestScreen":
                // 截落地页用的图时（Scripts/land-page-shots.sh）把窗口移到最清晰的屏幕中间：窗口默认开在当前的屏幕上，
                // 那是 1x 的外接显示器时截出来不清晰
                guard let window,
                    let screen = NSScreen.screens.max(by: { $0.backingScaleFactor < $1.backingScaleFactor })
                else { return }
                let area = screen.visibleFrame
                window.setFrame(
                    NSRect(x: area.midX - 560, y: area.midY - 360, width: 1_120, height: 720), display: true)
            case "hoverTitlebar":
                // D-61：假装鼠标移到内容区的顶部，不移动真实的鼠标。系统在那里放的底栏（NSScrollPocket）靠鼠标移入
                // 显示；设置页不应该有它，日志里的数量是 0。
                guard let window, let frameView = window.contentView?.superview else { return }
                var pockets = 0
                func enter(_ view: NSView) {
                    if String(describing: type(of: view)).contains("ScrollPocket") {
                        let frame = view.convert(view.bounds, to: nil)
                        for area in view.trackingAreas {
                            guard let owner = area.owner as? NSObject,
                                owner.responds(to: #selector(NSResponder.mouseEntered(with:))),
                                let event = NSEvent.enterExitEvent(
                                    with: .mouseEntered, location: NSPoint(x: frame.midX, y: frame.midY),
                                    modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                    windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                                    trackingNumber: 0, userData: nil)
                            else { continue }
                            pockets += 1
                            owner.perform(#selector(NSResponder.mouseEntered(with:)), with: event)
                        }
                    }
                    view.subviews.forEach(enter)
                }
                enter(frameView)
                Logger(subsystem: AppInfo.bundleIdentifier, category: "Debug")
                    .notice("hoverTitlebar: pockets=\(pockets) transparent=\(window.titlebarAppearsTransparent)")
            default:
                // D-61：设置的各页，如 settings.privacy
                if let page = SettingsPage(rawValue: String(command.trimmingPrefix("settings."))) {
                    model.section = .settings(page)
                }
            }
        }
    }
#endif
