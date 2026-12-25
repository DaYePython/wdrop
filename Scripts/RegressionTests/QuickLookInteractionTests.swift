import AppKit
import Capture
import Core
import Darwin
import GRDB
import Quartz
import Storage
import SwiftUI
import Vision
import VisionKit

/// PRD-01 §6.1、CB-27：用真实预览窗口验证晚到的结果不会覆盖新选择，不访问系统剪贴板。
@main
enum QuickLookInteractionTests {
    private static var checks = 0
    private static var focusHelpers: [Process] = []

    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.finishLaunching()
        if CommandLine.arguments.contains("--focus-helper") {
            let window = NSWindow(
                contentRect: NSRect(x: 50, y: 50, width: 180, height: 120),
                styleMask: [.titled, .closable], backing: .buffered, defer: false)
            window.title = "Preview focus test"
            window.makeKeyAndOrderFront(nil)
            app.run()
            return
        }
        Task { @MainActor in
            do {
                verifyColorFormats()
                try await verifyFocusHandoff()
                try await verifyFiles()
                try await verifyHiddenFilePreview()
                try await verifyImageCacheLifecycle()
                try await verifyIndependentWindow()
                try await verifyLongTextFromCard()
                try await verifyEmojiCardFooter()
                try await verifyRepeatedWindowMemory()
                try await verifyImageControls()
                try await verifySwitching(images: false)
                try await verifySwitching(images: true)
                try await verifyEditedText(richText: false)
                try await verifyEditedText(richText: true)
                try await verifyRenamedColor()
                try await verifySensitiveRenamedTitle()
                try verifySensitiveCardTitles()
                print("PASS: \(checks) quick look interaction regressions")
                app.terminate(nil)
            } catch {
                fail("快速查看测试失败：\(error)")
            }
        }
        app.run()
    }

    /// SH-08、CB-21：真实应用间切换，但只启动隔离的测试进程，不发送真实粘贴按键。
    private static func verifyFocusHandoff() async throws {
        let originalApplication = NSWorkspace.shared.frontmostApplication
        defer {
            stopFocusHelpers()
            if let originalApplication {
                NSApp.yieldActivation(to: originalApplication)
                originalApplication.activate(from: .current, options: [])
            }
        }
        func launchHelper() async throws -> NSRunningApplication {
            let process = Process()
            process.executableURL = Bundle.main.executableURL!
            process.arguments = ["--focus-helper"]
            try process.run()
            focusHelpers.append(process)
            await eventually("独立焦点测试进程完成启动") {
                NSRunningApplication(processIdentifier: process.processIdentifier)?.isFinishedLaunching == true
            }
            return NSRunningApplication(processIdentifier: process.processIdentifier)!
        }
        let firstApplication = try await launchHelper()
        let secondApplication = try await launchHelper()
        func activate(_ application: NSRunningApplication) async {
            NSApp.yieldActivation(to: application)
            application.activate(from: .current, options: [])
            await eventually("焦点切到指定测试应用") {
                NSWorkspace.shared.frontmostApplication?.processIdentifier == application.processIdentifier
            }
        }
        let root = URL.temporaryDirectory.appending(path: "wdrop-preview-focus-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let database = try AppDatabase.inMemory()
        let item = try database.insert(Item(zone: .clipboard, kind: .text, title: "FOCUS", searchText: "focus"))
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        var pasteTargets: [pid_t] = []
        let controller = SheetController(
            library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))),
            recorder: ClipboardRecorder(database: database, pasteboard: pasteboard, ownBundleID: "test.preview.focus"),
            collections: CollectionList(database: database), toast: ToastController(),
            confirmation: ConfirmationController(),
            environment: .init(
                pasteboard: pasteboard, decision: { .paste }, isAccessibilityTrusted: { true },
                sendPasteKeystroke: { pasteTargets.append($0) }),
            onOpenSettings: {}, onOpenManager: {})
        defer {
            controller.hide()
            controller.quickLook.hide()
            controller.toast.dismiss()
        }
        func showPreview() async {
            controller.toggle(.clipboard)
            await eventually("底部栏接收焦点并加载记录") { controller.panel.isKeyWindow && !controller.cards.items.isEmpty }
            controller.perform(.quickLook(item))
            await eventually("预览接收前台焦点") {
                controller.quickLook.window?.isKeyWindow == true && NSApp.isActive && !controller.isShown
            }
        }
        await activate(firstApplication)
        await showPreview()
        controller.quickLook.window?.performClose(nil)
        await eventually("关闭预览由生产路径交回原应用焦点") {
            NSWorkspace.shared.frontmostApplication?.processIdentifier == firstApplication.processIdentifier
                && !NSApp.isActive && NSApp.keyWindow == nil
        }
        controller.toggle(.clipboard)
        await eventually("关闭预览后重新打开底部栏") { controller.isShown && controller.panel.isKeyWindow }
        controller.perform(.paste([item], plainText: false))
        await eventually("关闭预览后的粘贴送到原应用") { pasteTargets == [firstApplication.processIdentifier] }
        await eventually("粘贴后底部栏完成收起") { !controller.panel.isVisible }

        await showPreview()
        await activate(secondApplication)
        controller.quickLook.hide()
        try await Task.sleep(for: .milliseconds(100))
        expect(secondApplication.isActive, "用户已切到另一应用时关闭预览不抢焦点")

        await activate(firstApplication)
        await showPreview()
        await activate(secondApplication)
        NSApp.activate(ignoringOtherApps: true)
        controller.quickLook.window?.makeKeyAndOrderFront(nil)
        await eventually("用户切回预览窗口") { NSApp.isActive && controller.quickLook.window?.isKeyWindow == true }
        controller.quickLook.hide()
        try await Task.sleep(for: .milliseconds(100))
        expect(NSApp.isActive, "用户切换应用后不会恢复已经失效的旧应用")

        await activate(firstApplication)
        await showPreview()
        let otherWindow = NSWindow(
            contentRect: NSRect(x: 100, y: 100, width: 240, height: 180),
            styleMask: [.titled, .closable], backing: .buffered, defer: false)
        otherWindow.isReleasedWhenClosed = false
        otherWindow.makeKeyAndOrderFront(nil)
        controller.quickLook.window?.makeKeyAndOrderFront(nil)
        controller.quickLook.hide()
        try await Task.sleep(for: .milliseconds(100))
        expect(NSApp.isActive && otherWindow.isVisible, "还有其他应用窗口时关闭预览不跳走")
        otherWindow.close()

        controller.perform(.quickLook(item))
        await eventually("应用已在前台时仍可打开预览") { controller.quickLook.window?.isKeyWindow == true }
        controller.quickLook.hide()
        try await Task.sleep(for: .milliseconds(100))
        expect(NSApp.isActive, "打开前已经是当前应用时不恢复更早的应用")
    }

    private static func stopFocusHelpers() {
        for helper in focusHelpers where helper.isRunning { helper.terminate() }
        focusHelpers.removeAll()
    }

    /// PRD-01 §6.1：真实文件和文件堆的首次显示必须启动加载，不能一直停在空白内容区。
    private static func verifyFiles() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-file-preview-tests-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let first = root.appending(path: "FIRST-PREVIEW.txt")
        let second = root.appending(path: "SECOND-PREVIEW.txt")
        try Data("FIRST FILE CONTENT".utf8).write(to: first)
        try Data("SECOND FILE CONTENT".utf8).write(to: second)
        let library = Library(
            database: database, store: ContentStore(paths: AppPaths(root: root.appending(path: "store"))))
        let single = try library.addFiles([first], to: .library, as: .copy)
        let stack = try library.addFiles([first, second], to: .library, as: .copy)
        let cards = SheetCards(library: library)
        let observation = Task { await cards.observe(.init(tab: .library, libraryView: .all, query: "")) }
        defer { observation.cancel() }
        await eventually("文件卡片应已加载") { cards.items.count == 2 }
        cards.select(stack.id)
        let state = QuickLookController.State()
        state.isPresented = true
        let host = NSHostingView(rootView: PreviewTestView(cards: cards, state: state))
        host.sizingOptions = []
        let window = NSWindow(
            contentRect: CGRect(x: 80, y: 160, width: 808, height: 598),
            styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.orderOut(nil) }
        await eventually("文件堆预览必须显示两个文件名") {
            let text = visibleText(host).joined()
            return text.contains("FIRST-PREVIEW.txt") && text.contains("SECOND-PREVIEW.txt")
        }
        cards.select(single.id)
        await eventually("单文件预览必须创建系统预览视图") { systemPreview(in: host)?.previewItem != nil }
        guard let url = systemPreview(in: host)?.previewItem?.previewItemURL else { fail("缺少预览 URL") }
        expect(url.pathExtension == "txt", "库副本预览保留文件类型，不能把无扩展名的内容哈希当作文件名")
        expect(!url.path.hasPrefix(library.store.paths.blobs.path), "系统预览仅接收独立导出文件")
        expect(try String(contentsOf: url, encoding: .utf8) == "FIRST FILE CONTENT", "系统预览读取正确内容")
        try Data("edited preview".utf8).write(to: url)
        expect(
            try String(contentsOf: library.currentURL(of: single)!, encoding: .utf8) == "FIRST FILE CONTENT",
            "预览副本改动不能影响库文件")
    }

    private static func systemPreview(in view: NSView) -> QLPreviewView? {
        if let preview = view as? QLPreviewView { return preview }
        return view.subviews.lazy.compactMap { systemPreview(in: $0) }.first
    }

    /// SH-20、ST-31：普通浏览不生成导出副本，打开预览后无关的使用记录变化也不重新复制。
    private static func verifyHiddenFilePreview() async throws {
        Preferences.registerDefaults()
        let root = URL.temporaryDirectory.appending(path: "wdrop-hidden-preview-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let source = root.appending(path: "ONE.txt")
        try Data("file body".utf8).write(to: source)
        let folder = root.appending(path: "Folder")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data("folder body".utf8).write(to: folder.appending(path: "member.txt"))
        let library = Library(
            database: try AppDatabase.inMemory(),
            store: ContentStore(paths: AppPaths(root: root.appending(path: "store"))))
        let file = try library.addFiles([source], to: .library, as: .copy)
        let directory = try library.addFiles([folder], to: .library, as: .copy)
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        let controller = SheetController(
            library: library,
            recorder: ClipboardRecorder(
                database: library.database, pasteboard: pasteboard, ownBundleID: "test.preview"),
            collections: CollectionList(database: library.database), toast: ToastController(),
            confirmation: ConfirmationController(), environment: .init(pasteboard: pasteboard),
            onOpenSettings: {}, onOpenManager: {})
        defer {
            controller.hide()
            controller.quickLook.hide()
            controller.toast.dismiss()
        }
        func exports() -> [URL] {
            (try? FileManager.default.contentsOfDirectory(
                at: library.store.paths.outbox, includingPropertiesForKeys: nil)) ?? []
        }
        controller.toggle(.library)
        await eventually("普通浏览已加载文件和目录") { controller.cards.items.count == 2 }
        try await Task.sleep(for: .milliseconds(350))
        expect(!controller.quickLook.isShown && exports().isEmpty, "从未打开预览时不导出默认选中文件")
        controller.cards.select(file.id)
        try await Task.sleep(for: .milliseconds(250))
        expect(exports().isEmpty, "隐藏的预览不随普通选择导出文件")
        controller.perform(.quickLook(file))
        await eventually("打开预览后才导出单个副本") { controller.quickLook.isShown && exports().count == 1 }
        try library.database.markUsed(file.id, movesToFront: false)
        await eventually("预览中的使用记录已经更新") { controller.cards.selectedItem?.useCount == 1 }
        try await Task.sleep(for: .milliseconds(250))
        expect(exports().count == 1, "更新使用时间不重复导出同一预览")
        try library.database.rename(file.id, to: "RENAMED")
        await eventually("预览显示名变化会更新导出名称") {
            exports().contains { FileManager.default.fileExists(atPath: $0.appending(path: "RENAMED.txt").path) }
        }
        expect(exports().count == 2, "改名只触发一次新的预览导出")
        controller.quickLook.hide()
        try await Task.sleep(for: .milliseconds(250))
        controller.cards.select(directory.id)
        try library.database.markUsed(directory.id, movesToFront: false)
        await eventually("关闭预览后选择目录并更新使用记录") { controller.cards.selectedItem?.useCount == 1 }
        try await Task.sleep(for: .milliseconds(350))
        expect(!controller.quickLook.isShown && exports().count == 2, "关闭预览后不导出新选中的目录")
        controller.perform(.quickLook(directory))
        await eventually("重新打开预览后按需导出目录") {
            exports().contains { FileManager.default.fileExists(atPath: $0.appending(path: "Folder/member.txt").path) }
        }
        expect(exports().count == 3, "目录只导出一份")
        expect(try String(contentsOf: source, encoding: .utf8) == "file body", "文件原件保持完整")
        expect(
            try String(contentsOf: folder.appending(path: "member.txt"), encoding: .utf8) == "folder body", "目录原件保持完整")
    }

    /// D-95、SH-12：真实控制器关闭时清理大图，同一轮关闭重开也能正常加载。
    private static func verifyImageCacheLifecycle() async throws {
        let root = URL.temporaryDirectory.appending(path: "wdrop-preview-lifecycle-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let database = try AppDatabase.inMemory()
        let item = try database.insert(
            Item(zone: .clipboard, kind: .image, title: "Generated image"),
            representations: [.init(itemIndex: 0, type: "public.png", data: png(.blue))])
        let library = Library(database: database, store: ContentStore(paths: AppPaths(root: root)))
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        let controller = SheetController(
            library: library,
            recorder: ClipboardRecorder(database: database, pasteboard: pasteboard, ownBundleID: "test.preview"),
            collections: CollectionList(database: database), toast: ToastController(),
            confirmation: ConfirmationController(), environment: .init(pasteboard: pasteboard),
            onOpenSettings: {}, onOpenManager: {})
        defer {
            controller.hide()
            controller.quickLook.hide()
        }
        controller.toggle(.clipboard)
        await eventually("图片卡片及缩略图已加载") {
            controller.cards.items.count == 1 && controller.cards.previews.thumbnailCacheStatistics.count == 1
        }
        controller.perform(.quickLook(item))
        await eventually("真实大预览加载器写入缓存") { controller.quickLook.previews.largePreviewCacheStatistics.count == 1 }
        controller.quickLook.hide()
        await eventually("关闭后释放大预览缓存") {
            controller.quickLook.previews.largePreviewCacheStatistics.bytes == 0
        }
        expect(controller.cards.previews.thumbnailCacheStatistics.count == 1, "关闭大预览不清掉卡片缩略图")
        controller.perform(.quickLook(item))
        // 同一轮主线程执行中快速关开，SwiftUI 可能合并 isPresented 变化。
        controller.quickLook.hide()
        controller.perform(.quickLook(item))
        await eventually("快速关闭重开仍启动新图加载") { controller.quickLook.previews.largePreviewCacheStatistics.count == 1 }
        try await Task.sleep(for: .milliseconds(300))
        expect(
            controller.quickLook.isShown && controller.quickLook.previews.largePreviewCacheStatistics.count == 1,
            "旧的加载不能影响已经重开的预览缓存")
        controller.quickLook.hide()
        await eventually("再次关闭后归零") { controller.quickLook.previews.largePreviewCacheStatistics.bytes == 0 }
    }

    /// SH-12：真实窗口独立于底部栏/闲置回收，文件图片也走可缩放视图，关闭实际释放图片。
    private static func verifyIndependentWindow() async throws {
        let root = URL.temporaryDirectory.appending(path: "wdrop-independent-preview-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let source = root.appending(path: "IMAGE.png")
        try png(.blue).write(to: source)
        let database = try AppDatabase.inMemory()
        let library = Library(
            database: database, store: ContentStore(paths: AppPaths(root: root.appending(path: "store"))))
        let item = try library.addFiles([source], to: .library, as: .copy)
        let secondSource = root.appending(path: "SECOND.png")
        try png(.red).write(to: secondSource)
        let secondItem = try library.addFiles([secondSource], to: .library, as: .copy)
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        let controller = SheetController(
            library: library,
            recorder: ClipboardRecorder(database: database, pasteboard: pasteboard, ownBundleID: "test.preview"),
            collections: CollectionList(database: database), toast: ToastController(),
            confirmation: ConfirmationController(), environment: .init(pasteboard: pasteboard),
            onOpenSettings: {}, onOpenManager: {})
        defer {
            controller.hide()
            controller.quickLook.hide()
        }
        controller.toggle(.library)
        await eventually("两条图片文件已加载") { controller.cards.items.count == 2 }
        controller.perform(.quickLook(item))
        guard let window = controller.quickLook.window else { fail("缺少独立预览窗口") }
        expect(window.parent == nil && window.isMovable && window.canBecomeKey, "预览是可拖动、可获得焦点的独立窗口")
        expect(window.styleMask.contains([.titled, .closable, .miniaturizable, .resizable]), "使用系统标题栏、关闭、最小化和缩放")
        expect(
            window.styleMask.contains(.fullSizeContentView) && window.titlebarAppearsTransparent,
            "窗口内容延伸进透明标题栏")
        expect(
            window.titleVisibility == .hidden && window.titlebarSeparatorStyle == .none,
            "不再叠加独立标题文字和标题栏分隔线")
        expect(window.standardWindowButton(.closeButton)?.isEnabled == true, "系统关闭按钮可用")
        expect(window.standardWindowButton(.miniaturizeButton)?.isEnabled == true, "系统最小化按钮可用")
        expect(window.standardWindowButton(.zoomButton)?.isEnabled == true, "系统放大按钮可用")
        expect(window.collectionBehavior.contains(.fullScreenPrimary), "预览可以成为全屏窗口")
        await eventually("打开时主动激活并聚焦预览") { window.isKeyWindow && NSApp.isActive && !controller.isShown }
        expect(window.frame.width >= QuickLookView.size.width, "工具栏桥接不能把首次窗口缩成最小尺寸")
        await eventually("文件图片使用原生可缩放查看器") {
            window.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image != nil
        }
        let frameView = window.contentView!.superview!
        weak let titlebarHover = frameView.subviews.first { $0 is QuickLookTitlebarHoverView }
        expect(titlebarHover != nil, "顶部拖拽区随预览窗口创建")
        let titlebarPoint = NSPoint(x: 130, y: (window.contentLayoutRect.maxY + frameView.bounds.maxY) / 2)
        expect(frameView.hitTest(titlebarPoint) === titlebarHover, "顶部空白处的拖动不能穿透到图片平移")
        let closeButton = window.standardWindowButton(.closeButton)!
        let closePoint = closeButton.convert(
            NSPoint(x: closeButton.bounds.midX, y: closeButton.bounds.midY), to: frameView)
        let closeTarget = frameView.hitTest(closePoint)
        expect(closeTarget === closeButton || closeTarget?.isDescendant(of: closeButton) == true, "拖拽区不能挡住系统关闭按钮")
        expect(frameView.hitTest(NSPoint(x: 130, y: 150)) !== titlebarHover, "图片区域仍可缩放和平移")
        weak let decodedImage = window.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image
        expect(controller.quickLook.previews.largePreviewCacheStatistics.count == 1, "只缓存当前文件图片")
        let contentSize = window.contentView!.frame.size
        window.setContentSize(NSSize(width: contentSize.width + 100, height: contentSize.height + 80))
        window.contentView?.layoutSubtreeIfNeeded()
        expect(window.contentView!.frame.width > contentSize.width, "预览内容随系统窗口调整尺寸")
        let beforeZoom = window.frame
        window.zoom(nil)
        expect(window.frame.size != beforeZoom.size, "系统放大操作实际调整预览窗口")
        window.zoom(nil)
        weak let canvas = window.contentView.flatMap { imageCanvas(in: $0) }
        let fitMagnification = canvas!.scrollView.magnification
        canvas!.scrollView.zoom(by: 1.5)
        let magnification = canvas!.scrollView.magnification
        expect(magnification != fitMagnification, "最小化前设置非默认缩放")
        window.performMiniaturize(nil)
        await eventually("系统最小化操作实际收起预览") { window.isMiniaturized }
        expect(controller.quickLook.isShown && decodedImage != nil, "最小化保留预览会话和当前图片")
        controller.perform(.quickLook(item))
        await eventually("再次打开恢复最小化窗口并聚焦") { !window.isMiniaturized && window.isKeyWindow }
        expect(
            window.contentView.flatMap { imageCanvas(in: $0) }!.scrollView.magnification == magnification,
            "从最小化恢复不重置缩放")
        sendKey(window, code: 46, characters: "m", modifiers: .command)
        await eventually("⌘M 最小化预览窗口") { window.isMiniaturized }
        controller.toggle(.library)
        await eventually("最小化后可以打开底部栏") { controller.isShown && controller.panel.isKeyWindow }
        controller.cards.select(secondItem.id)
        expect(controller.quickLook.state.item?.id == item.id, "最小化时底部栏选中另一图片不改变预览")
        sendKey(controller.panel, code: 49, characters: " ")
        await eventually("底部栏空格恢复最小化预览，不将其关闭") {
            controller.quickLook.isShown && !window.isMiniaturized && window.isKeyWindow && !controller.isShown
        }
        expect(controller.quickLook.state.item?.id == item.id, "空格恢复原图片，不载入底部栏当前选择")
        expect(
            window.contentView.flatMap { imageCanvas(in: $0) } === canvas
                && canvas?.scrollView.magnification == magnification,
            "空格恢复保留同一个视图和非默认缩放")
        // SH-12：底部栏已随焦点转移收起，仍可单独回收列表而不影响当前预览。
        controller.releaseIdleContent()
        controller.cards.previews.releaseIdleCaches()
        expect(controller.cards.items.isEmpty && controller.cards.isSuspended, "底部栏仍能释放列表")
        expect(controller.quickLook.isShown && decodedImage != nil, "底部栏闲置回收不影响独立预览")
        try database.rename(item.id, to: "RENAMED IMAGE")
        await eventually("底部栏停止观察后独立预览仍接收改名") { window.title == "RENAMED IMAGE" }
        window.performClose(nil)
        await eventually("关闭窗口后视图图片及缓存实际释放") {
            !controller.quickLook.isShown && window.contentView == nil && decodedImage == nil
                && controller.quickLook.previews.largePreviewCacheStatistics.bytes == 0
        }
        expect(controller.quickLook.state.item == nil, "关闭后不保留条目正文")
        await eventually("关闭窗口释放悬停视图及鼠标监听") { titlebarHover == nil }
        controller.perform(.quickLook(item))
        await eventually("底部栏缓存停止时仍能重开预览") {
            controller.quickLook.isShown && controller.quickLook.previews.largePreviewCacheStatistics.count == 1
        }
        expect(controller.quickLook.window === window, "重复打开复用窗口，不累积大图窗口")
        await eventually("重开后图片已经显示") {
            window.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image != nil
        }
        window.toggleFullScreen(nil)
        await eventually("预览进入系统全屏并完成动画") {
            window.styleMask.contains(.fullScreen) && !controller.quickLook.isChangingFullScreen
        }
        sendKey(window, code: 53, characters: "\u{1B}")
        sendKey(window, code: 53, characters: "\u{1B}", isRepeat: true)
        await eventually("全屏下 Esc 只退出全屏") {
            !window.styleMask.contains(.fullScreen) && !controller.quickLook.isChangingFullScreen
        }
        expect(controller.quickLook.isShown && window.contentView != nil, "退出全屏和 Esc 重复事件不能关闭预览")
        expect(
            controller.quickLook.state.item?.id == item.id
                && window.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image != nil,
            "退出全屏后继续显示当前图片")
        sendKey(window, code: 53, characters: "\u{1B}")
        await eventually("普通窗口再次按 Esc 关闭预览") { !controller.quickLook.isShown }
        controller.perform(.quickLook(item))
        await eventually("再次加载原图片") {
            window.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image != nil
        }
        window.performMiniaturize(nil)
        await eventually("明确查看其他记录前先最小化") { window.isMiniaturized }
        controller.perform(.quickLook(secondItem))
        await eventually("明确查看另一条记录仍切换内容并恢复窗口") {
            !window.isMiniaturized && controller.quickLook.state.item?.id == secondItem.id
                && window.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image != nil
        }
        window.performClose(nil)
        expect(try Data(contentsOf: source) == png(.blue), "缩放和关闭没有修改图片原件")
    }

    /// SH-12、D-95：缓存计数和弱引用之外，还检查实际窗口反复解码、缩放、关闭后的进程 RSS。
    private static func verifyLongTextFromCard() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-long-preview-\(UUID())")
        let cards = SheetCards(library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))))
        let text = String(repeating: "Line of text\n", count: 150) + "FULL CONTENT"
        let item = try database.insert(Item(zone: .clipboard, kind: .text, title: "Long text", searchText: text))
        let observation = Task { await cards.observe(.init(tab: .clipboard, libraryView: .all, query: "")) }
        let preview = QuickLookController(cards: cards)
        defer {
            preview.hide()
            observation.cancel()
            try? FileManager.default.removeItem(at: root)
        }
        await eventually("长文本卡片已加载") { cards.selectedItem?.id == item.id }
        guard let card = cards.selectedItem else { fail("没有选中长文本卡片") }
        expect(card.searchText.count == ItemRow.textLength, "查看窗口收到截短的卡片")
        preview.show(card, on: nil, aboveSheetHeight: 0)
        expect(preview.state.item?.searchText == text, "打开查看时使用原文")

        try database.rename(item.id, to: "Renamed text", isRenamed: true)
        await eventually("查看窗口与卡片都更新名称") {
            cards.selectedItem?.title == "Renamed text" && preview.state.item?.title == "Renamed text"
        }
        try await Task.sleep(for: .milliseconds(50))
        expect(preview.state.item?.searchText == text, "卡片刷新不能把正在查看的原文替换为截短文本")
    }

    /// D-88：实测底部栏投影后的卡片仍显示组合 emoji 的实际字数。
    private static func verifyEmojiCardFooter() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-emoji-card-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let library = Library(database: database, store: ContentStore(paths: AppPaths(root: root)))
        let cards = SheetCards(library: library)
        let item = try database.insert(
            Item(
                zone: .clipboard, kind: .text, title: "Families",
                searchText: String(repeating: "👨‍👩‍👧‍👦", count: 200)))
        let observation = Task { await cards.observe(.init(tab: .clipboard, libraryView: .all, query: "")) }
        defer { observation.cancel() }
        await eventually("长 emoji 卡片已加载") { cards.selectedItem?.id == item.id }
        guard let card = cards.selectedItem else { fail("没有选中长 emoji 卡片") }
        let size = CardSize.medium.size
        let host = NSHostingView(
            rootView: ItemCard(
                item: card, isSelected: false, number: nil, previews: cards.previews,
                isTextTruncated: cards.isTextTruncated(for: card.id)
            )
            .environment(\.locale, Locale(identifier: "en_US"))
            .environment(\.colorScheme, .light)
            .scaleEffect(2)
            .frame(width: size.width * 2, height: size.height * 2))
        host.sizingOptions = []
        let window = NSWindow(
            contentRect: CGRect(x: -10_000, y: -10_000, width: size.width * 2, height: size.height * 2),
            styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFront(nil)
        defer { window.orderOut(nil) }
        await eventually("卡片底部显示 200 characters") { visibleText(host).contains("200 characters") }
    }

    private static func verifyRepeatedWindowMemory() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-window-memory-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let data: Data = autoreleasepool {
            let context = CGContext(
                data: nil, width: 4_096, height: 4_096, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
            context.setFillColor(NSColor.systemBlue.cgColor)
            context.fill(CGRect(x: 0, y: 0, width: 4_096, height: 4_096))
            return NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
        }
        let item = try database.insert(
            Item(zone: .clipboard, kind: .image, title: "4K memory sample"),
            representations: [.init(itemIndex: 0, type: "public.png", data: data)])
        let preview = QuickLookController(
            cards: SheetCards(library: Library(database: database, store: ContentStore(paths: AppPaths(root: root)))))
        defer { preview.hide() }
        var closedMemory: [Double] = []
        for _ in 0..<8 {
            let recognitions = ImageTextSelection.finishedRecognitionCount
            preview.show(item, on: nil, aboveSheetHeight: 0)
            await eventually("4K 窗口图片完成加载") {
                preview.window?.contentView.flatMap { imageCanvas(in: $0) }?.scrollView.imageView.image != nil
            }
            weak let canvas = preview.window?.contentView.flatMap { imageCanvas(in: $0) }
            weak let image = canvas?.scrollView.imageView.image
            weak let host = preview.window?.contentViewController
            for _ in 0..<4 {
                canvas?.scrollView.zoom(by: 1.5)
                preview.window?.contentView?.displayIfNeeded()
                try await Task.sleep(for: .milliseconds(20))
            }
            // D-111：每次都等文字识别完整跑完，占用中包含识别；否则机器快慢不同，有时量到、有时量不到。
            if ImageAnalyzer.isSupported {
                await eventually("4K 窗口图片完成文字识别", seconds: 30) {
                    ImageTextSelection.finishedRecognitionCount > recognitions
                }
            }
            preview.hide()
            await eventually("关闭后窗口视图、图片和缓存全部释放") {
                canvas == nil && image == nil && host == nil && preview.previews.largePreviewCacheStatistics.bytes == 0
            }
            try await Task.sleep(for: .milliseconds(100))
            closedMemory.append(residentMiB())
        }
        let settled = Array(closedMemory.dropFirst(2))
        // 留出系统窗口及图形框架缓存的波动，但不能每次再增加一份约 27 MiB 的解码图。
        expect(settled.max()! - settled.first! < 32, "反复打开关闭窗口后 RSS 不随每次解码线性增加")
        print("Window close RSS MiB: \(closedMemory.map { String(format: "%.1f", $0) }.joined(separator: ", "))")
    }

    private static func residentMiB() -> Double {
        var info = mach_task_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &count)
            }
        }
        expect(result == KERN_SUCCESS, "可读取当前测试进程的 RSS")
        return Double(info.resident_size) / 1_048_576
    }

    private static func imageCanvas(in view: NSView) -> ImagePreviewCanvas? {
        if let canvas = view as? ImagePreviewCanvas { return canvas }
        return view.subviews.lazy.compactMap { imageCanvas(in: $0) }.first
    }

    private static func sendKey(
        _ window: NSWindow, code: UInt16, characters: String, modifiers: NSEvent.ModifierFlags = [],
        isRepeat: Bool = false
    ) {
        let event = NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: modifiers,
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
            characters: characters, charactersIgnoringModifiers: characters, isARepeat: isRepeat, keyCode: code)!
        // 经过应用事件队列，让窗口快捷键与真实输入一样经过本地事件监听。
        NSApp.postEvent(event, atStart: false)
    }

    /// SH-12：真实 AppKit 控件验证鼠标滚轮、缩放限额、窗口适配及图片替换后的重置。
    private static func verifyImageControls() async throws {
        let canvas = ImagePreviewCanvas(image: NSImage(size: NSSize(width: 1_600, height: 1_000)))
        let window = NSWindow(
            contentRect: NSRect(x: 100, y: 150, width: 700, height: 500),
            styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = canvas
        window.orderFrontRegardless()
        defer { window.close() }
        canvas.layoutSubtreeIfNeeded()
        let scroll = canvas.scrollView
        scroll.zoomToFit()
        let initial = scroll.magnification
        expect(initial > 0 && initial < 1 && scroll.fitsWindow, "大图首次适合窗口")
        expect(scroll.allowsMagnification, "启用 AppKit 原生捏合手势")
        scroll.zoom(by: 2)
        expect(abs(scroll.magnification - initial * 2) < 0.001, "放大保持比例")
        scroll.zoom(by: 0.5)
        expect(abs(scroll.magnification - initial) < 0.001, "缩小可以回到原比例")
        guard
            let wheel = CGEvent(
                scrollWheelEvent2Source: nil, units: .line, wheelCount: 1,
                wheel1: 3, wheel2: 0, wheel3: 0
            ).flatMap(NSEvent.init(cgEvent:))
        else {
            fail("无法构造鼠标滚轮事件")
        }
        scroll.scrollWheel(with: wheel)
        expect(scroll.magnification > initial, "普通鼠标滚轮放大图片")
        scroll.zoom(by: 100_000)
        expect(scroll.magnification == scroll.maxMagnification, "放大有上限")
        scroll.zoom(by: 0.0000001)
        expect(scroll.magnification == scroll.minMagnification, "缩小有下限")
        scroll.zoomToFit()
        window.setContentSize(NSSize(width: 900, height: 650))
        canvas.layoutSubtreeIfNeeded()
        expect(scroll.magnification > initial && scroll.fitsWindow, "适合窗口随窗口变大调整")
        scroll.zoom(by: 2)
        let manual = scroll.magnification
        window.setContentSize(NSSize(width: 800, height: 600))
        canvas.layoutSubtreeIfNeeded()
        expect(scroll.magnification == manual, "手动缩放不因调整窗口而重置")
        scroll.zoom(by: 4)
        let beforePan = scroll.contentView.bounds.origin
        let down = NSEvent.mouseEvent(
            with: .leftMouseDown, location: NSPoint(x: 300, y: 300), modifierFlags: [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        let drag = NSEvent.mouseEvent(
            with: .leftMouseDragged, location: NSPoint(x: 350, y: 320), modifierFlags: [], timestamp: 0.1,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        scroll.imageView.mouseDown(with: down)
        scroll.imageView.mouseDragged(with: drag)
        scroll.imageView.mouseUp(with: drag)
        expect(scroll.contentView.bounds.origin != beforePan, "鼠标拖动平移放大的图片")
        let beforeTrackpad = scroll.contentView.bounds.origin
        let preciseCG = CGEvent(
            scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
            wheel1: 80, wheel2: 0, wheel3: 0)!
        let precise = NSEvent(cgEvent: preciseCG)!
        expect(precise.hasPreciseScrollingDeltas, "构造高精度触控板滚动事件")
        let beforeMagnification = scroll.magnification
        scroll.scrollWheel(with: precise)
        expect(scroll.magnification == beforeMagnification, "触控板滚动不被误当作缩放")
        await eventually("触控板双指滚动平移图片") { scroll.contentView.bounds.origin != beforeTrackpad }
        canvas.setImage(NSImage(size: NSSize(width: 2_000, height: 1_500)))
        expect(scroll.fitsWindow && scroll.magnification < 1, "换图重置为适合窗口")
    }

    private static func verifySwitching(images: Bool) async throws {
        let database = try AppDatabase.inMemory()
        let oldText = "OLD RICH TEXT"
        let newText = "NEW PLAIN TEXT"
        let rich = NSAttributedString(string: oldText)
        let oldData =
            images ? png(.red) : rich.rtf(from: NSRange(location: 0, length: rich.length), documentAttributes: [:])!
        let old = try database.insert(
            Item(zone: .clipboard, kind: images ? .image : .richText, title: "Old", searchText: oldText),
            representations: [.init(itemIndex: 0, type: images ? "public.png" : "public.rtf", data: oldData)])
        let new = try database.insert(
            Item(zone: .clipboard, kind: images ? .image : .text, title: "New", searchText: newText),
            representations: images ? [.init(itemIndex: 0, type: "public.png", data: png(.blue))] : [])
        let root = URL.temporaryDirectory.appending(path: "wdrop-preview-tests-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let cards = SheetCards(library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))))
        let observation = Task { await cards.observe(.init(tab: .clipboard, libraryView: .all, query: "")) }
        defer { observation.cancel() }
        await eventually("卡片应已加载") { cards.items.count == 2 }
        // 新图先进入真实的缓存，确保旧图可以晚于新图返回。
        if images {
            cards.previews.beginLargePreview()
            _ = await cards.previews.image(for: new, maximumPixelSize: 4_096)
        }

        let started = DispatchSemaphore(value: 0)
        // 图片先查格式，再取该格式的数据。放行后两条语句都必须可以继续。
        let release = DispatchGroup()
        release.enter()
        try await database.writer.write { db in
            db.trace { event in
                guard case .statement(let statement) = event, statement.sql.contains("FROM \"representation\"") else {
                    return
                }
                started.signal()
                _ = release.wait(timeout: .now() + 5)
            }
        }

        cards.select(old.id)
        let state = QuickLookController.State()
        state.isPresented = true
        let host = NSHostingView(rootView: PreviewTestView(cards: cards, state: state))
        host.sizingOptions = []
        let window = NSWindow(
            contentRect: CGRect(x: 80, y: 160, width: 808, height: 598),
            styleMask: [.borderless], backing: .buffered, defer: false)
        // 按 sRGB 渲染：否则颜色按所在显示器的色彩描述文件换算，换一块显示器纯蓝的红色分量就可能超过阈值
        window.colorSpace = .sRGB
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.orderOut(nil) }
        host.layoutSubtreeIfNeeded()
        expect(await wait(started), "旧预览的真实数据库读取必须已经开始")
        cards.select(new.id)
        // 内存库只有一个队列：被拦住的旧读取每条语句最多等 5 s，新条目的读取排在后面，文字约 10 s 后才出现。
        // 按实际时间等，不按次数：每次都要识别文字，识别快慢不同，150 次不一定等得到。
        await eventually("切换后应显示新预览（\(images ? "图片" : "文字")）", seconds: 15) {
            images ? isBlue(host) : visibleText(host).contains(newText)
        }
        release.leave()
        // 内存库共用一个 DatabaseQueue，等整次旧读取（含所有语句）离开队列再检查画面。
        try await database.writer.read { _ in }
        // 给解码和 SwiftUI 更新留出时间；持续检查，以捕获短暂的旧内容覆盖。
        for _ in 0..<20 {
            try await Task.sleep(for: .milliseconds(25))
            host.layoutSubtreeIfNeeded()
            expect(cards.selectedItem?.id == new.id, "选择必须保持为新卡片")
            let text = images ? [] : visibleText(host)
            expect(
                images ? isBlue(host) : text.contains(newText) && !text.contains(oldText),
                images ? "晚到的旧图不能盖住蓝色的新图" : "晚到的旧富文本不能盖住新文字")
        }
    }

    /// ST-26、CB-27：不关闭预览、不切换条目，修改和撤销也要刷新实际绘制的正文。
    private static func verifyEditedText(richText: Bool) async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-edited-preview-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let oldText = "ORIGINAL PREVIEW BODY"
        let newText = "UPDATED PREVIEW BODY"
        let entry = ClipboardEntry(text: oldText)!
        var original = entry.item
        original.kind = richText ? .richText : .text
        let rich = NSAttributedString(string: oldText, attributes: [.font: NSFont.boldSystemFont(ofSize: 15)])
        let formats: [Representation.Content] =
            richText
            ? [
                .init(
                    itemIndex: 0, type: "public.rtf",
                    data: rich.rtf(from: NSRange(location: 0, length: rich.length), documentAttributes: [:])!)
            ]
            : entry.representations
        let item = try database.insert(original, representations: formats)
        let cards = SheetCards(library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))))
        let observation = Task { await cards.observe(.init(tab: .clipboard, libraryView: .all, query: "")) }
        defer { observation.cancel() }
        await eventually("编辑前预览条目已加载") { cards.items.count == 1 }
        cards.select(item.id)
        let state = QuickLookController.State()
        state.isPresented = true
        let host = NSHostingView(rootView: PreviewTestView(cards: cards, state: state))
        host.sizingOptions = []
        let window = NSWindow(
            contentRect: CGRect(x: 80, y: 160, width: 808, height: 598),
            styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.orderOut(nil) }
        await eventually("预览已显示原正文") { visibleText(host).contains(oldText) }

        let edited = ClipboardEntry(text: newText)!
        try database.replaceContent(of: item.id, with: edited.item, representations: edited.representations)
        await eventually("相同 ID 的已打开预览应显示编辑后的正文") {
            let text = visibleText(host)
            return text.contains(newText) && !text.contains(oldText)
        }
        expect(state.isPresented && cards.selectedItem?.id == item.id, "刷新时保持打开状态和原选择")
        try database.replaceContent(of: item.id, with: original, representations: formats)
        await eventually("撤销后预览恢复原正文") {
            let text = visibleText(host)
            return text.contains(oldText) && !text.contains(newText)
        }
        expect(cards.selectedItem?.kind == original.kind, "撤销恢复原来的内容类型")
    }

    /// U-05、SH-12：复制的 CSS 色值和黑白文字评级均来自原始颜色。
    private static func verifyColorFormats() {
        guard let short = ColorInfo(hex: " #3aF\n"), let green = ColorInfo(hex: "#0F0"),
            let black = ColorInfo(hex: "#000"),
            let gray = ColorInfo(hex: "#777777")
        else { fail("有效的 HEX 色值必须能解析") }
        expect(short == ColorInfo(hex: "#33AAFF") && short.hexString == "#33AAFF", "三位 HEX 展开并统一大写")
        expect(short.rgbString == "rgb(51, 170, 255)" && short.hslString == "hsl(205, 100%, 60%)", "RGB 与 HSL 转换")
        expect(
            green.hslString == "hsl(120, 100%, 50%)" && abs(green.blackContrastRatio - 15.304) < 0.001,
            "纯绿色的色相与加权亮度")
        expect(ColorInfo(hex: "#C68")?.hslString == "hsl(340, 50%, 60%)", "负色相转换到 0–359 度")
        expect(gray.hslString == "hsl(0, 0%, 47%)", "中性灰饱和度为零")
        for invalid in ["123", "#12", "#ggg", "#11223344"] {
            expect(ColorInfo(hex: invalid) == nil, "拒绝非法 HEX：\(invalid)")
        }
        expect(
            black.prefersWhiteText && black.whiteContrastRatio == 21 && black.blackContrastRatio == 1
                && black.wcagGrade == "AAA", "黑色配白字达到 21:1、AAA")
        expect(
            !gray.prefersWhiteText && abs(gray.bestContrastRatio - 4.6895) < 0.0001
                && abs(gray.whiteContrastRatio - 4.4781) < 0.0001 && gray.wcagGrade == "AA",
            "中灰配黑字达到 AA，白字不足 4.5:1")
    }

    /// ST-25：改成普通名称或另一个 HEX 显示名，都不能改变卡片和快速查看中的原始红色。
    private static func verifyRenamedColor() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-color-tests-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let item = try database.insert(
            Item(zone: .library, kind: .color, title: "#FF0000", searchText: "#FF0000"),
            representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data("#FF0000".utf8))])
        let cards = SheetCards(library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))))
        let observation = Task { await cards.observe(.init(tab: .library, libraryView: .all, query: "")) }
        defer { observation.cancel() }
        await eventually("颜色条目应已加载") { cards.items.count == 1 }
        cards.select(item.id)
        let state = QuickLookController.State()
        state.isPresented = true
        let quickLook = NSHostingView(
            rootView: PreviewTestView(cards: cards, state: state))
        quickLook.sizingOptions = []
        let window = NSWindow(
            contentRect: CGRect(x: 80, y: 160, width: 808, height: 598),
            styleMask: [.borderless], backing: .buffered, defer: false)
        window.colorSpace = .sRGB
        window.contentView = quickLook
        window.orderFrontRegardless()
        defer { window.orderOut(nil) }

        for name in ["Brand", "#0000FF"] {
            try database.rename(item.id, to: name)
            await eventually("颜色条目的显示名应更新") { cards.selectedItem?.title == name }
            guard let renamed = try database.item(id: item.id) else { fail("重命名后条目丢失") }
            let card = NSHostingView(rootView: ItemPreview(item: renamed, previews: cards.previews))
            card.sizingOptions = []
            let cardWindow = NSWindow(
                contentRect: CGRect(x: 40, y: 80, width: 196, height: 160),
                styleMask: [.borderless], backing: .buffered, defer: false)
            cardWindow.colorSpace = .sRGB
            cardWindow.contentView = card
            cardWindow.orderFrontRegardless()
            await eventually("重命名后的卡片必须仍显示红色") { isRed(card) }
            await eventually("重命名后的快速查看必须仍显示红色") { isRed(quickLook) }
            expect(
                visibleText(quickLook).joined().replacingOccurrences(of: " ", with: "").contains("rgb(255,0,0)"),
                "快速查看的 RGB 值必须保持为原始红色")
            cardWindow.orderOut(nil)
        }
    }

    /// CB-15、ST-25：敏感内容打码时，卡片不能显示用户起的名称；选中后才显示。
    private static func verifySensitiveRenamedTitle() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-sensitive-name-tests-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        var item = Item(zone: .clipboard, kind: .text, title: "masked text", searchText: "masked text")
        item.isSensitive = true
        item = try database.insert(item)
        try database.rename(item.id, to: "SECRET123456")
        guard let renamed = try database.item(id: item.id) else { fail("重命名后条目丢失") }
        let previews = PreviewLoader(
            library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))))

        for isSelected in [false, true] {
            let card = NSHostingView(
                rootView: ItemCard(item: renamed, isSelected: isSelected, number: nil, previews: previews)
                    .padding(8))
            card.sizingOptions = []
            let window = NSWindow(
                contentRect: CGRect(x: 40, y: 80, width: 212, height: 240),
                styleMask: [.borderless], backing: .buffered, defer: false)
            window.contentView = card
            window.orderFrontRegardless()
            if isSelected {
                await eventually("选中后应显示改过的名称") { visibleText(card).joined().contains("SECRET123456") }
            } else {
                // 等卡片画出打码的预览，再确认没有名称
                await eventually("敏感内容应打码") { visibleText(card).joined().contains("Sensitive") }
                expect(!visibleText(card).joined().contains("SECRET123456"), "打码时卡片不能显示改过的名称")
            }
            window.orderOut(nil)
        }
    }

    /// CB-15、SH-21：离屏渲染实际标题，覆盖来源 App、重命名、其他设备和无来源的默认名称。
    private static func verifySensitiveCardTitles() throws {
        let root = URL.temporaryDirectory.appending(path: "wdrop-sensitive-title-tests-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let previews = PreviewLoader(
            library: Library(database: try AppDatabase.inMemory(), store: ContentStore(paths: AppPaths(root: root))))
        for zone in Zone.allCases {
            for source in ["app", "renamed", "renamed without source", "other device", "unknown"] {
                var item = Item(zone: zone, kind: .text, title: "Secret Name", searchText: "Private Body")
                item.isSensitive = true
                item.isRenamed = source.hasPrefix("renamed")
                if source == "app" || source == "renamed" {
                    item.sourceAppName = "Paste"
                } else if source == "other device" {
                    item.sourceApp = Item.otherDeviceSource
                }
                for scheme in [ColorScheme.light, .dark] {
                    let masked = titleText(of: item, selected: false, scheme: scheme, previews: previews)
                    expect(
                        masked.rangeOfCharacter(from: .alphanumerics) == nil,
                        "\(zone), \(source), \(scheme)：隐藏时标题只能显示圆点")

                    let revealed = titleText(of: item, selected: true, scheme: scheme, previews: previews)
                    let expected =
                        item.isRenamed
                        ? "Secret Name"
                        : source == "app"
                            ? "Paste"
                            : source == "other device"
                                ? "Other Device"
                                : zone == .library ? "Sensitive content" : "Unknown App"
                    expect(revealed.contains(expected), "\(zone), \(source), \(scheme)：选中后恢复原显示规则")

                    item.isSensitive = false
                    let ordinary = titleText(of: item, selected: false, scheme: scheme, previews: previews)
                    let ordinaryExpected = source == "unknown" && zone == .library ? item.title : expected
                    expect(ordinary.contains(ordinaryExpected), "\(zone), \(source), \(scheme)：普通条目标题不变")
                    item.isSensitive = true
                }
            }
        }
    }

    private static func titleText(of item: Item, selected: Bool, scheme: ColorScheme, previews: PreviewLoader) -> String
    {
        let renderer = ImageRenderer(
            content: ItemCard(item: item, isSelected: selected, number: nil, previews: previews)
                .environment(\.cardSize, .large)
                .environment(\.colorScheme, scheme))
        renderer.scale = 3
        // 只看名称一行，避开时间、右侧角标和预览中的「敏感内容」。
        guard let image = renderer.cgImage?.cropping(to: CGRect(x: 33, y: 12, width: 510, height: 51)) else {
            fail("无法渲染卡片标题")
        }
        return visibleText(image).joined(separator: " ")
    }

    /// 读取实际渲染的正文，不依赖系统是否启用辅助功能树。
    private static func visibleText(_ view: NSView) -> [String] {
        guard let image = rendered(view)?.cgImage else { return [] }
        return visibleText(image)
    }

    private static func visibleText(_ image: CGImage) -> [String] {
        let request = VNRecognizeTextRequest()
        request.recognitionLanguages = ["en-US"]
        request.usesLanguageCorrection = false
        try? VNImageRequestHandler(cgImage: image).perform([request])
        return request.results?.compactMap { $0.topCandidates(1).first?.string } ?? []
    }

    private static func png(_ color: NSColor) -> Data {
        let context = CGContext(
            data: nil, width: 32, height: 32, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(color.cgColor)
        context.fill(CGRect(x: 0, y: 0, width: 32, height: 32))
        return NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    }

    private static func isBlue(_ view: NSView) -> Bool {
        guard
            let bitmap = rendered(imageCanvas(in: view)?.scrollView.imageView ?? view),
            let color = bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 2)?.usingColorSpace(.deviceRGB)
        else { return false }
        return color.blueComponent > 0.8 && color.redComponent < 0.2
    }

    private static func isRed(_ view: NSView) -> Bool {
        guard let bitmap = rendered(view),
            let color = bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 2)?.usingColorSpace(.deviceRGB)
        else { return false }
        return color.redComponent > 0.8 && color.greenComponent < 0.2 && color.blueComponent < 0.2
    }

    private static func rendered(_ view: NSView) -> NSBitmapImageRep? {
        view.layoutSubtreeIfNeeded()
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return nil }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        return bitmap
    }

    private static func wait(_ semaphore: DispatchSemaphore) async -> Bool {
        await withCheckedContinuation { continuation in
            DispatchQueue.global().async {
                continuation.resume(returning: semaphore.wait(timeout: .now() + 3) == .success)
            }
        }
    }

    /// 默认最多检查 150 次；`seconds` 按实际时间等待，用于检查本身较慢（如识别文字）而等待时间固定的情况。
    private static func eventually(_ message: String, seconds: Double? = nil, _ condition: () -> Bool) async {
        let deadline = seconds.map { Date.now.addingTimeInterval($0) }
        var attempts = 0
        while deadline.map({ Date.now < $0 }) ?? (attempts < 150) {
            if condition() {
                checks += 1
                return
            }
            attempts += 1
            try? await Task.sleep(for: .milliseconds(20))
        }
        fail(message)
    }

    private static func expect(_ condition: Bool, _ message: String) {
        guard condition else { fail(message) }
        checks += 1
    }

    private static func fail(_ message: String) -> Never {
        stopFocusHelpers()
        print("FAIL: \(message)")
        exit(1)
    }
}

/// 旧有渲染回归直接驱动选中项，窗口生命周期另用真实控制器验证。
private struct PreviewTestView: View {
    let cards: SheetCards
    let state: QuickLookController.State

    var body: some View {
        QuickLookView(state: state, previews: cards.previews, onOpen: { _ in })
            .onChange(of: cards.selectedItem, initial: true) { _, item in state.item = item }
    }
}
