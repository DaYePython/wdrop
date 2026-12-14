#if DEBUG
    import AppKit
    import Capture
    import OSLog

    /// 仅调试版：命令行通过分布式通知控制 App，用于技术验证中不需要人操作的检查。
    ///
    /// 用 `swift Scripts/debug-command.swift <命令>` 发送（osascript 的 JavaScript 桥接发不出这种通知）。
    /// 结果写在日志里，用 `/usr/bin/log show --predicate 'subsystem == "com.yepyeel.wdrop.dev"'` 查看。
    enum DebugCommands {
        // D-69：独立测试 App 不接收日常开发版的调试命令。
        private static let prefix =
            AppInfo.bundleIdentifier == "com.yepyeel.wdrop.dev"
            ? "com.yepyeel.wdrop.debug."
            : AppInfo.bundleIdentifier + ".debug."
        private static let logger = Logger(subsystem: AppInfo.bundleIdentifier, category: "Debug")
        private static let clipboardProbe = ClipboardProbe()

        static func install(
            sheetController: SheetController, updates: UpdateController, guide: PermissionGuideController,
            onboarding: @escaping @MainActor @Sendable () -> Void,
            manager: @escaping @MainActor @Sendable () -> ManagementWindowController?
        ) {
            var commands: [String: @MainActor @Sendable () -> Void] = [
                "toggleSheet": { sheetController.toggle() },
                // 把最前面的标准窗口（如管理窗口）画成图片，保存在临时目录，路径写在日志里
                "snapshotWindow": { snapshotWindow() },
                "snapshotSheet": { snapshotSheet(sheetController.panel) },
                "captureFrontWindow": { captureFrontWindow(sheetController.panel) },
                // 只改这个进程的外观，检查界面在浅色和深色下的样子；不改系统设置
                "useDarkAppearance": { NSApp.appearance = NSAppearance(named: .darkAqua) },
                "useLightAppearance": { NSApp.appearance = NSAppearance(named: .aqua) },
                "useSystemAppearance": { NSApp.appearance = nil },
                // UP-03：不连接更新服务器，直接显示或收起红点和「更新版本」
                "showUpdateReminder": { updates.debugSetUpdateAvailable(true) },
                "hideUpdateReminder": { updates.debugSetUpdateAvailable(false) },
                "checkForUpdates": { updates.showUpdate() },
                // 点击当前窗口的默认按钮，如 Sparkle 窗口中的「安装更新」
                "clickDefaultButton": { NSApp.keyWindow?.defaultButtonCell?.performClick(nil) },
                "clickInstallAndRelaunch": { clickInstallAndRelaunch() },
                // 点击 Sheet 的空白处，让搜索框失去焦点
                "clickSheetBackground": { sheetController.debugClickBackground() },
                // 按下 W 键，验证搜索框没有焦点时直接输入能重新聚焦
                "typeW": { postKey(keyCode: 13, characters: "w") },
                "pressReturn": { postKey(keyCode: 36, characters: "\r") },
                "pressEscape": { postKey(keyCode: 53, characters: "\u{1B}") },
                // SH-12：→ 选下一张卡片、空格打开查看窗口，检查查看窗口的样子
                "pressRight": {
                    postKey(keyCode: 124, characters: "\u{F703}", modifiers: [.numericPad, .function])
                },
                "pressSpace": { postKey(keyCode: 49, characters: " ") },
                // 切换区域标签（PRD-01 §6.1），用 logFocus 查看当前标签
                "pressTab": { postKey(keyCode: 48, characters: "\t") },
                "pressShiftTab": { postKey(keyCode: 48, characters: "\u{19}", modifiers: .shift) },
                "pressCommandLeft": {
                    postKey(keyCode: 123, characters: "\u{F702}", modifiers: [.command, .numericPad, .function])
                },
                "pressCommandRight": {
                    postKey(keyCode: 124, characters: "\u{F703}", modifiers: [.command, .numericPad, .function])
                },
                "pressCommandF": { postKey(keyCode: 3, characters: "f", modifiers: .command) },
                // PRD-01 §6.3：⇧→ 扩展多选，检查多选条的样子
                "pressShiftRight": {
                    postKey(keyCode: 124, characters: "\u{F703}", modifiers: [.shift, .numericPad, .function])
                },
                // ST-26、ST-27：修改内容和新建文本。seedCollectionCards 写入样本；这些命令都不写系统剪贴板
                "seedCollectionCards": { sheetController.debugSeedCollectionCards() },
                "seedClipboardCards": { sheetController.debugSeedClipboardCards() },
                "pressCommandP": { postKey(keyCode: 35, characters: "p", modifiers: .command) },
                "showLibrary": { sheetController.model.showLibrary(.all) },
                "showFirstCollection": { sheetController.debugShowFirstCollection() },
                "newCollection": { sheetController.perform(.newCollection) },
                "newText": { sheetController.perform(.newText(nil)) },
                "logSelectedItem": { sheetController.debugLogSelectedItem() },
                "pressCommandE": { postKey(keyCode: 14, characters: "e", modifiers: .command) },
                "pressCommandReturn": { postKey(keyCode: 36, characters: "\r", modifiers: .command) },
                "pressCommandA": { postKey(keyCode: 0, characters: "a", modifiers: .command) },
                "pressCommandZ": { postKey(keyCode: 6, characters: "z", modifiers: .command) },
                // 只读剪贴板：粘贴到卡片中，日志里只记字数
                "pressCommandV": { postKey(keyCode: 9, characters: "v", modifiers: .command) },
                // 往当前的文本框输入一段文字。截落地页用的图时用 `debug.sampleText` 指定搜索词
                "insertSampleText": {
                    (NSApp.keyWindow?.firstResponder as? NSTextView)?.insertText(
                        UserDefaults.standard.string(forKey: "debug.sampleText") ?? "改过的文字")
                },
                "logKeyEditor": { logKeyEditor() },
                "captureKeyWindow": { NSApp.keyWindow.map(capture) },
                // D-63：⌘, 打开上次看的设置页，「管理与设置」回到上次看的位置
                "pressCommandComma": { postKey(keyCode: 43, characters: ",", modifiers: .command) },
                // 弹出安全输入的确认卡片（不写剪贴板、不发送 ⌘V），结果写在日志里
                "askPasteConfirmation": { sheetController.debugAskPasteConfirmation() },
                // 点击确认卡片上的「粘贴」按钮，验证拖动手势不影响按钮
                "clickConfirmationPaste": { clickConfirmationPasteButton() },
                "logFocus": { sheetController.debugLogFocus() },
                // MW-01：记录 wdrop 是否激活、哪个窗口是 key window，以及系统认定的前台 App
                "logActivation": { logActivation() },
                // MW-01：用真实的鼠标和按键事件（需要辅助功能权限）从 Sheet 的「更多」菜单或菜单栏菜单打开管理窗口，
                // 再点击管理窗口，验证它能获得焦点
                "clickManager": { clickManagerWindow() },
                "clickSheetMore": { clickSheetMoreButton(in: sheetController) },
                "rightClickStatusItem": { rightClickStatusItem() },
                "menuUp": { postMenuKey(126) },
                "menuDown": { postMenuKey(125) },
                "menuReturn": { postMenuKey(36) },
                // 关闭管理窗口和设置窗口，Dock 图标随之隐藏
                "closeWindows": {
                    for window in NSApp.windows where window.isVisible && window.styleMask.contains(.titled) {
                        window.performClose(nil)
                    }
                },
                // 技术验证 V-3：监听剪贴板，变化时分步读取并记录，见 ClipboardProbe
                "startClipboardProbe": { clipboardProbe.start() },
                "stopClipboardProbe": { clipboardProbe.stop() },
                // OB-01、OB-02：假装没有权限走一遍引导，不改动系统权限；simulateAccessibilityGranted 假装用户已经授权
                "showOnboarding": {
                    guide.isAccessibilityTrusted = { false }
                    onboarding()
                },
                "startAccessibilityGuide": {
                    guide.isAccessibilityTrusted = { false }
                    guide.start(.accessibility)
                },
                "simulateAccessibilityGranted": { guide.isAccessibilityTrusted = { true } },
                "captureGuide": { capture(guide.panel) },
                "logGuide": { logGuide(guide.panel) },
                // 用真实的鼠标事件（需要辅助功能权限）拖动卡片上的图标，这次拖拽不让任何目标接收，松手时什么都不会发生
                "dragGuideIcon": { dragGuideIcon(in: guide.panel) },
                "clickGuideClose": {
                    let margin = FloatingCard.shadowMargin
                    postHIDClick(at: NSPoint(x: guide.panel.frame.maxX - margin - 20, y: guide.panel.frame.midY))
                },
            ]
            // Issue #3 兼容性冒烟：按身份截取窗口并写出窗口信息，见 windowSnapshot
            for role in WindowRole.allCases {
                commands["window." + role.rawValue] = {
                    windowSnapshot(role, sheet: sheetController, guide: guide)
                }
            }
            // MW-01：打开管理窗口，切换侧边栏中的位置和视图
            for command in ManagementWindowController.debugCommands {
                commands["manager." + command] = { manager()?.debugPerform(command) }
            }
            for (name, action) in commands {
                _ = DistributedNotificationCenter.default().addObserver(
                    forName: Notification.Name(prefix + name), object: nil, queue: .main
                ) { _ in
                    MainActor.assumeIsolated {
                        action()
                    }
                }
            }
            logActivationChanges()
            let center = NotificationCenter.default
            _ = center.addObserver(forName: NSMenu.didBeginTrackingNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { isTrackingMenu = true }
            }
            _ = center.addObserver(forName: NSMenu.didEndTrackingNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { isTrackingMenu = false }
            }
        }

        /// 测试本机更新时，进度窗口可能不再是 key window，按 Sparkle 的按钮标识选中它。
        private static func clickInstallAndRelaunch() {
            let button = NSApp.windows.lazy
                .compactMap { $0.defaultButtonCell?.controlView as? NSButton }
                .first { $0.accessibilityIdentifier() == "SUStatusInstallAndRelaunch" && $0.isEnabled }
            if let button {
                logger.notice("test confirms Sparkle install and relaunch")
                button.performClick(nil)
            }
        }

        /// 在当前的 key window（确认卡片）中点击「粘贴」按钮的位置：右下角，扣掉四周的透明边距和卡片内边距。
        private static func clickConfirmationPasteButton() {
            guard let window = NSApp.keyWindow, let bounds = window.contentView?.bounds else { return }
            let margin = FloatingCard.shadowMargin
            let point = NSPoint(x: bounds.maxX - margin - 20 - 30, y: margin + 20 + 14)
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                if let event = NSEvent.mouseEvent(
                    with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
                {
                    NSApp.postEvent(event, atStart: false)
                }
            }
        }

        /// ST-26：当前卡片中文本框的状态。只记字数，不记内容。
        private static func logKeyEditor() {
            let editor = NSApp.keyWindow?.firstResponder as? NSTextView
            logger.notice(
                """
                editor: window=\(NSApp.keyWindow.map { String(describing: type(of: $0)) } ?? "-", privacy: .public) \
                length=\(editor?.string.count ?? -1) selected=\(editor?.selectedRange().length ?? -1) \
                undo=\(editor?.undoManager?.canUndo ?? false)
                """
            )
        }

        private static func logActivation() {
            let frontmost = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "-"
            let keyWindow = NSApp.keyWindow.map { String(describing: type(of: $0)) } ?? "-"
            let manager = NSApp.windows.first { $0.windowController is ManagementWindowController }
            logger.notice(
                """
                activation: isActive=\(NSApp.isActive) frontmost=\(frontmost, privacy: .public) \
                keyWindow=\(keyWindow, privacy: .public) \
                managerVisible=\(manager?.isVisible ?? false) managerKey=\(manager?.isKeyWindow ?? false) \
                managerMain=\(manager?.isMainWindow ?? false) \
                policy=\(NSApp.activationPolicy() == .regular ? "regular" : "accessory", privacy: .public)
                """
            )
        }

        /// 点击管理窗口：优先点标题栏，被挡住时依次试内容区中露出来的位置；全被挡住时不点，只记日志。
        private static func clickManagerWindow() {
            guard let window = NSApp.windows.first(where: { $0.windowController is ManagementWindowController }),
                window.isVisible
            else {
                logger.notice("clickManager: no manager window")
                return
            }
            let frame = window.frame
            let candidates = [frame.maxY - 20, frame.maxY - 120, frame.midY, frame.minY + 40].flatMap { y in
                stride(from: frame.minX + 260, to: frame.maxX - 40, by: 80).map { NSPoint(x: $0, y: y) }
            }
            guard
                let point = candidates.first(where: {
                    NSWindow.windowNumber(at: $0, belowWindowWithWindowNumber: 0) == window.windowNumber
                })
            else {
                logger.notice("clickManager: covered")
                return
            }
            postHIDClick(at: point)
        }

        /// 点击 Sheet 顶部栏最右边的「更多」按钮（PRD-01 §3）。从面板主体扣除内容边距和按钮半径。
        private static func clickSheetMoreButton(in sheet: SheetController) {
            guard sheet.panel.isVisible, sheet.panel.isKeyWindow else {
                logger.notice("clickSheetMore: sheet not shown")
                return
            }
            let frame = sheet.visibleFrame
            postHIDClick(at: NSPoint(x: frame.maxX - 16 - 15, y: frame.maxY - 14 - 15))
        }

        /// 右键点击菜单栏图标，打开菜单（D-41）。
        private static func rightClickStatusItem() {
            guard let window = NSApp.windows.first(where: { $0.className == "NSStatusBarWindow" && $0.isVisible })
            else {
                logger.notice("rightClickStatusItem: no status item")
                return
            }
            postHIDClick(at: NSPoint(x: window.frame.midX, y: window.frame.midY), button: .right)
        }

        /// 通过 HID 事件流点击，和用户的点击一样经过 WindowServer（需要辅助功能权限）；点击后把鼠标移回原处。
        private static func postHIDClick(at point: NSPoint, button: CGMouseButton = .left) {
            guard AutoPaste.isAccessibilityTrusted, let primary = NSScreen.screens.first else {
                logger.notice("click: not trusted")
                return
            }
            // CGEvent 的坐标原点在主屏幕左上角
            let target = CGPoint(x: point.x, y: primary.frame.maxY - point.y)
            let mouse = NSEvent.mouseLocation
            let original = CGPoint(x: mouse.x, y: primary.frame.maxY - mouse.y)
            let types: [CGEventType] =
                button == .right ? [.rightMouseDown, .rightMouseUp] : [.leftMouseDown, .leftMouseUp]
            for type in types {
                CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: target, mouseButton: button)?
                    .post(tap: .cghidEventTap)
            }
            CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: original, mouseButton: .left)?
                .post(tap: .cghidEventTap)
            logger.notice("click: \(NSStringFromPoint(point), privacy: .public)")
        }

        /// 菜单是否打开着。按键命令只在菜单打开时发送，不会落到 Sheet 上（↩ 会粘贴到前台 App）。
        private static var isTrackingMenu = false

        /// 通过 HID 事件流按一次键，在打开的菜单中选择。
        private static func postMenuKey(_ keyCode: CGKeyCode) {
            guard isTrackingMenu else {
                logger.notice("menuKey: no menu open")
                return
            }
            for keyDown in [true, false] {
                CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: keyDown)?.post(tap: .cghidEventTap)
            }
        }

        /// 窗口在屏幕上的真实样子，包括玻璃材质（`cacheDisplay` 画不出来）。系统允许 App 读取自己的窗口，不需要录屏权限；
        /// 这个接口已经不在 SDK 中，所以动态查找。优先取普通窗口（如 Sparkle 的窗口），没有时取 Sheet。
        private static func captureFrontWindow(_ panel: NSPanel) {
            capture(
                NSApp.modalWindow ?? NSApp.orderedWindows.first { $0.isVisible && $0.styleMask.contains(.titled) }
                    ?? panel)
        }

        private static func logGuide(_ panel: NSPanel) {
            let settings = NSRunningApplication.runningApplications(
                withBundleIdentifier: "com.apple.systempreferences"
            ).first
            logger.notice(
                """
                guide: visible=\(panel.isVisible) frame=\(NSStringFromRect(panel.frame), privacy: .public) \
                key=\(panel.isKeyWindow) wdropActive=\(NSApp.isActive) settingsActive=\(settings?.isActive ?? false) \
                trusted=\(AutoPaste.isAccessibilityTrusted)
                """
            )
        }

        private static func dragGuideIcon(in panel: NSPanel) {
            guard AutoPaste.isAccessibilityTrusted, let primary = NSScreen.screens.first else {
                logger.notice("drag: not trusted")
                return
            }
            // CGEvent 的坐标原点在主屏幕左上角
            func eventPoint(_ point: NSPoint) -> CGPoint { CGPoint(x: point.x, y: primary.frame.maxY - point.y) }
            func post(_ type: CGEventType, _ point: CGPoint) {
                CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: point, mouseButton: .left)?
                    .post(tap: .cghidEventTap)
            }
            let original = eventPoint(NSEvent.mouseLocation)
            let start = eventPoint(
                NSPoint(x: panel.frame.minX + FloatingCard.shadowMargin + 14 + 28, y: panel.frame.midY))
            AppIconDragView.debugRefusesDrop = true
            Task {
                post(.mouseMoved, start)
                try? await Task.sleep(for: .milliseconds(150))
                post(.leftMouseDown, start)
                try? await Task.sleep(for: .milliseconds(100))
                var point = start
                for _ in 0..<20 {
                    point.x += 5
                    post(.leftMouseDragged, point)
                    try? await Task.sleep(for: .milliseconds(16))
                }
                let types = NSPasteboard(name: .drag).types?.map(\.rawValue).joined(separator: ",") ?? "-"
                logger.notice("drag types: \(types, privacy: .public)")
                logGuide(panel)
                post(.leftMouseUp, point)
                // 等拖拽图像飞回去
                try? await Task.sleep(for: .seconds(1))
                post(.mouseMoved, original)
                AppIconDragView.debugRefusesDrop = false
                logGuide(panel)
            }
        }

        private static func capture(_ window: NSWindow) {
            let url = URL.temporaryDirectory.appending(path: "wdrop-capture.png")
            guard capture(window, to: url) else { return }
            logger.notice(
                "capture: \(type(of: window), privacy: .public) \(url.path(percentEncoded: false), privacy: .public)")
        }

        /// 窗口在屏幕上的样子写成 PNG，成功时返回 true。
        @discardableResult
        private static func capture(_ window: NSWindow, to url: URL) -> Bool {
            typealias Capture = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?
            guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImage") else {
                logger.notice("capture: no symbol")
                return false
            }
            let capture = unsafeBitCast(symbol, to: Capture.self)
            // 8 = kCGWindowListOptionIncludingWindow，1 = kCGWindowImageBoundsIgnoreFraming
            guard let image = capture(.null, 8, UInt32(window.windowNumber), 1)?.takeRetainedValue(),
                let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]),
                (try? data.write(to: url)) != nil
            else {
                logger.notice("capture: no image")
                return false
            }
            return true
        }

        /// 兼容性冒烟（Scripts/run-compat-smoke.sh）按身份检查的窗口。
        enum WindowRole: String, CaseIterable {
            case sheet, confirmation, textEntry, view, manager, guide, onboarding
        }

        /// 找到这个身份的窗口，写出 `wdrop-window-<Bundle ID>-<身份>.json`（是否找到、是否可见、是否 key、标题和状态），
        /// 窗口可见时再截图到同名的 `.png`。文件名和内容都带本 App 的 Bundle ID，同一用户同时运行的几份副本互不混淆。
        /// 找不到或不可见时不截图，脚本据此判定失败，
        /// 不会退回截取别的窗口。
        private static func windowSnapshot(
            _ role: WindowRole, sheet: SheetController, guide: PermissionGuideController
        ) {
            let window: NSWindow?
            var detail = ""
            switch role {
            case .sheet:
                window = sheet.panel
                detail = "cards=\(sheet.cards.items.count)"
            case .confirmation:
                window = NSApp.windows.first { $0.delegate === sheet.confirmation }
            case .textEntry:
                window = NSApp.windows.first { TextEntryController.shared.owns($0) }
            case .view:
                window = sheet.quickLook.window
            case .manager:
                window = NSApp.windows.first { $0.windowController is ManagementWindowController }
                if let manager = window?.windowController as? ManagementWindowController {
                    detail = manager.model.section.map { String(describing: $0) } ?? "nil"
                }
            case .guide:
                window = guide.panel
            case .onboarding:
                window = NSApp.windows.first { $0.windowController is OnboardingWindowController }
            }
            let base = URL.temporaryDirectory.appending(
                path: "wdrop-window-\(AppInfo.bundleIdentifier)-\(role.rawValue)")
            let image = base.appendingPathExtension("png")
            try? FileManager.default.removeItem(at: image)
            let visible = window.map { $0.isVisible && $0.occlusionState.contains(.visible) } ?? false
            let captured = visible && window.map { capture($0, to: image) } == true
            let info: [String: Any] = [
                "bundleID": AppInfo.bundleIdentifier, "role": role.rawValue, "found": window != nil, "visible": visible,
                "captured": captured,
                "key": window?.isKeyWindow ?? false, "title": window?.title ?? "", "detail": detail,
            ]
            if let data = try? JSONSerialization.data(withJSONObject: info, options: [.sortedKeys]) {
                try? data.write(to: base.appendingPathExtension("json"), options: .atomic)
            }
            logger.notice(
                "window \(role.rawValue, privacy: .public): found=\(window != nil) visible=\(visible) captured=\(captured)"
            )
        }

        private static func snapshotSheet(_ panel: NSPanel) {
            guard let view = panel.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds)
            else {
                logger.notice("snapshot: no sheet")
                return
            }
            view.cacheDisplay(in: view.bounds, to: bitmap)
            let url = URL.temporaryDirectory.appending(path: "wdrop-sheet.png")
            try? bitmap.representation(using: .png, properties: [:])?.write(to: url)
            logger.notice("snapshot: \(url.path(percentEncoded: false), privacy: .public)")
        }

        private static func snapshotWindow() {
            guard
                let window = NSApp.orderedWindows.first(where: { $0.isVisible && $0.styleMask.contains(.titled) }),
                let view = window.contentView?.superview,
                let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds)
            else {
                logger.notice("snapshot: no window")
                return
            }
            view.cacheDisplay(in: view.bounds, to: bitmap)
            // 玻璃材质的侧边栏画不进图片，另外记下各个列表的行数
            func tables(in view: NSView) -> [NSTableView] {
                (view as? NSTableView).map { [$0] } ?? view.subviews.flatMap(tables(in:))
            }
            for table in tables(in: view) {
                logger.notice("snapshot table: rows=\(table.numberOfRows)")
            }
            let url = URL.temporaryDirectory.appending(path: "wdrop-window.png")
            try? bitmap.representation(using: .png, properties: [:])?.write(to: url)
            logger.notice("snapshot: \(url.path(percentEncoded: false), privacy: .public)")
        }

        /// 向当前的 key window 发送一次按键（按下和松开）。
        private static func postKey(
            keyCode: UInt16, characters: String, modifiers: NSEvent.ModifierFlags = []
        ) {
            let windowNumber = NSApp.keyWindow?.windowNumber ?? 0
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: modifiers,
                    timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: windowNumber, context: nil, characters: characters,
                    charactersIgnoringModifiers: characters, isARepeat: false, keyCode: keyCode)
                {
                    NSApp.postEvent(event, atStart: false)
                }
            }
        }

        /// 技术验证 V-1 用：记录 App 激活状态的变化，确认弹出 Sheet 时没有切换前台 App。
        private static func logActivationChanges() {
            let center = NotificationCenter.default
            for name in [NSApplication.didBecomeActiveNotification, NSApplication.didResignActiveNotification] {
                _ = center.addObserver(forName: name, object: nil, queue: .main) { notification in
                    logger.notice("app: \(notification.name.rawValue, privacy: .public)")
                }
            }
            _ = NSWorkspace.shared.notificationCenter.addObserver(
                forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
            ) { notification in
                let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                logger.notice("workspace: activated \(app?.bundleIdentifier ?? "-", privacy: .public)")
            }
        }
    }
#endif
