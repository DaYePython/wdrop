import AppKit
import Capture
import Core
import Search
import Storage
import SwiftUI

/// 只记录调用的自动粘贴接口：不发送按键。
@MainActor
enum FakeAutoPaste {
    static var isAccessibilityTrusted = true
    static var isSecureInputEnabled = false
    /// 假想的前台 App。测试进程启动时可能自己就是前台 App，不能依赖运行时碰巧打开着什么。
    static let otherApp: pid_t = 1
    static var frontmost: pid_t? = otherApp
    private(set) static var sentTargets: [pid_t] = []
    private(set) static var sentWithLocalKeyWindow = false
    /// D-68：发送 ⌘V 时 Sheet 还在滑出。
    private(set) static var sentWhileSheetVisible = false

    /// 测试专用的剪贴板，不影响系统剪贴板。
    static let pasteboard = NSPasteboard.withUniqueName()

    static let environment = SheetController.PasteEnvironment(
        pasteboard: pasteboard,
        decision: {
            AutoPaste.decide(isAccessibilityTrusted: isAccessibilityTrusted, isSecureInputEnabled: isSecureInputEnabled)
        },
        isAccessibilityTrusted: { isAccessibilityTrusted },
        requestAccessibility: {},
        sendPasteKeystroke: { processIdentifier in
            sentTargets.append(processIdentifier)
            sentWithLocalKeyWindow = sentWithLocalKeyWindow || NSApp.keyWindow != nil
            sentWhileSheetVisible = NSApp.windows.contains { $0 is FloatingPanel && $0.isVisible }
        },
        frontmostProcessIdentifier: { frontmost })

    static func reset() {
        isAccessibilityTrusted = true
        isSecureInputEnabled = false
        frontmost = otherApp
        sentTargets.removeAll()
        sentWithLocalKeyWindow = false
        sentWhileSheetVisible = false
    }
}

/// CB-21 / D-23 / D-24：通过真实面板、动画和事件分发验证搜索框焦点和粘贴流程。
/// 数据库在内存中，自动粘贴的副作用由 FakeAutoPaste 记录。
@main
enum PasteInteractionTests {
    private static var checks = 0

    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.finishLaunching()
        Task { @MainActor in
            // 防止回归导致 continuation 未恢复时测试无限等待。
            let timeout = Task {
                try? await Task.sleep(for: .seconds(180))
                guard !Task.isCancelled else { return }
                fail("交互测试超时")
            }
            await run()
            timeout.cancel()
            print("PASS: \(checks) paste interaction regressions")
            app.terminate(nil)
        }
        app.run()
    }

    private static func run() async {
        // 进程刚启动就弹出 key window 时，系统会当作启动时的激活，测试进程变成前台 App，之后 Sheet 的焦点行为都不一样
        await sleep(500)
        let confirmation = ConfirmationController()
        guard let database = try? AppDatabase.inMemory() else { fail("无法创建数据库") }
        // 搜索框中输入 wa 时，卡片区只剩这一条，回车粘贴它
        _ = try? database.saveClipboardItem(
            Item(zone: .clipboard, kind: .text, title: "wa", searchText: "wa"),
            representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data("wa".utf8))])
        let storageRoot = URL.temporaryDirectory.appending(
            path: "wdrop-paste-tests-\(UUID())", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: storageRoot) }
        let library = Library(database: database, store: ContentStore(paths: AppPaths(root: storageRoot)))
        let sheet = SheetController(
            library: library, recorder: ClipboardRecorder(database: database, ownBundleID: "com.example.test"),
            collections: CollectionList(database: database), toast: ToastController(), confirmation: confirmation,
            environment: FakeAutoPaste.environment, onOpenSettings: {}, onOpenManager: {})
        defer { FakeAutoPaste.pasteboard.releaseGlobally() }

        // PRD-01 §3：鼠标滚轮的纵向滚动转为横向，方向不变；已经带横向分量的滚动不转换。
        guard
            let wheel = CGEvent(
                scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: -3, wheel2: 0, wheel3: 0
            ).flatMap(NSEvent.init(cgEvent:)),
            let sideways = CGEvent(
                scrollWheelEvent2Source: nil, units: .line, wheelCount: 2, wheel1: 0, wheel2: 2, wheel3: 0
            ).flatMap(NSEvent.init(cgEvent:))
        else { fail("无法创建滚轮事件") }
        let converted = SheetController.horizontalScroll(from: wheel)
        expect(
            converted?.scrollingDeltaY == 0 && (converted?.scrollingDeltaX ?? 0) < 0 && wheel.scrollingDeltaY < 0,
            "滚轮的纵向滚动必须转为同方向的横向滚动")
        expect(SheetController.horizontalScroll(from: sideways) == nil, "已经是横向的滚动不能再转换")

        // D-56：开启平滑滚动的鼠标是精确滚动，可能模拟手势阶段，但由工具的进程发出，同样转换；
        // 触控板的手势滚动来自硬件（进程号 0），保持原生的横向滑动。
        let pixelScroll = { (phase: CGScrollPhase?, momentum: CGMomentumScrollPhase, processID: Int64?) -> NSEvent? in
            guard
                let event = CGEvent(
                    scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: -6, wheel2: 0, wheel3: 0)
            else { return nil }
            event.setIntegerValueField(.scrollWheelEventScrollPhase, value: Int64(phase?.rawValue ?? 0))
            event.setIntegerValueField(.scrollWheelEventMomentumPhase, value: Int64(momentum.rawValue))
            if let processID {
                event.setIntegerValueField(.eventSourceUnixProcessID, value: processID)
            }
            return NSEvent(cgEvent: event)
        }
        guard let smoothed = pixelScroll(nil, .none, nil), let simulated = pixelScroll(.changed, .none, nil),
            let trackpad = pixelScroll(.changed, .none, 0), let trackpadMomentum = pixelScroll(nil, .continuous, 0)
        else { fail("无法创建精确滚动事件") }
        let convertedSmoothed = SheetController.horizontalScroll(from: smoothed)
        expect(
            smoothed.hasPreciseScrollingDeltas && (convertedSmoothed?.scrollingDeltaX ?? 0) < 0,
            "平滑滚动的鼠标（没有手势阶段）必须转为横向滚动")
        let convertedSimulated = SheetController.horizontalScroll(from: simulated)
        expect(
            (convertedSimulated?.scrollingDeltaX ?? 0) < 0 && convertedSimulated?.scrollingDeltaY == 0
                && convertedSimulated?.phase == .changed,
            "工具模拟手势阶段的平滑滚动必须转为横向滚动，并保留手势阶段")
        expect(
            SheetController.horizontalScroll(from: trackpad) == nil
                && SheetController.horizontalScroll(from: trackpadMomentum) == nil,
            "触控板的手势滚动和惯性滚动不能转换")

        await verifySearchEditingKeys(sheet)

        var panel = await prepare(sheet)
        guard let screenFrame = panel.screen?.frame else { fail("Sheet 没有显示在屏幕上") }
        let body = sheet.visibleFrame
        expect(
            panel.frame.minX == screenFrame.minX && panel.frame.maxX == screenFrame.maxX,
            "面板窗口须覆盖屏幕两侧，给玻璃阴影留出绘制空间")
        expect(
            body.minX == screenFrame.minX + 12 && body.maxX == screenFrame.maxX - 12,
            "Sheet 主体两侧须各留 12 pt，拖出边界以主体为准")
        for (x, inside) in [
            (body.minX - 6, false), (body.minX + 6, true), (body.maxX - 6, true), (body.maxX + 6, false),
        ] {
            let hit = NSWindow.windowNumber(at: NSPoint(x: x, y: body.midY), belowWindowWithWindowNumber: 0)
            expect((hit == panel.windowNumber) == inside, "点击两侧阴影应穿透，点击主体应命中 Sheet")
        }

        // D-26：⌘← / ⌘→ 切换区域标签，搜索框有焦点时也切换；⇧⌘← 留给搜索框选中文字。
        sendArrow(panel, right: true, modifiers: .command)
        expect(sheet.debugTab == .shelf, "⌘→ 切到右边的标签")
        sendArrow(panel, right: false, modifiers: .command)
        sendArrow(panel, right: false, modifiers: .command)
        expect(sheet.debugTab == .library, "⌘← 从剪贴板循环到库")
        sendArrow(panel, right: false, modifiers: [.command, .shift])
        expect(sheet.debugTab == .library, "⇧⌘← 不能切换标签")
        sheet.hide()
        await waitUntilHidden(panel)

        // D-55：拖出的卡片离开 Sheet 时暂时让开：移除面板，但仍算作打开，失去 key 状态也不收起；
        // 拖拽没有完成时原样升回来（搜索词不变），拖出后收起时真正收起。
        panel = await prepare(sheet)
        sheet.tuckForDrag()
        await waitUntilHidden(panel)
        expect(sheet.isShown && sheet.model.query == "wa", "暂时让开时 Sheet 仍算作打开，搜索词不变")
        sheet.restoreAfterDrag()
        await sleep(350)
        expect(
            panel.isVisible && panel.isKeyWindow && sheet.model.isPresented && sheet.model.query == "wa",
            "拖拽没有完成时 Sheet 原样升回来，继续接收键盘输入")
        sheet.tuckForDrag()
        sheet.restoreAfterDrag()
        await sleep(350)
        expect(panel.isVisible && sheet.model.isPresented, "滑下去的动画还没结束就升回来时，面板不能被移除")
        sheet.tuckForDrag()
        await waitUntilHidden(panel)
        var hidden = false
        sheet.hide { hidden = true }
        await waitUntil { hidden }
        sheet.restoreAfterDrag()
        await sleep(100)
        expect(hidden && !sheet.isShown && !panel.isVisible, "拖出后收起时，暂时让开的 Sheet 真正收起，不再升回来")

        // D-57：提示跟着 Sheet 升降：打开时浮在 Sheet 上方，收起或拖出时暂时让开后回到 Dock 上方，升回来时跟上去。
        panel = await prepare(sheet)
        sheet.showToast("Test", systemImage: "checkmark")
        guard
            let toastWindow = NSApp.windows.first(where: { $0 is FloatingPanel && $0 !== panel && $0.isVisible }),
            let screen = panel.screen
        else { fail("提示没有显示出来") }
        let aboveSheet = screen.frame.minY + sheet.height + 12 - FloatingCard.shadowMargin
        let aboveDock = screen.frame.minY + ToastController.restingBottomInset(on: screen) - FloatingCard.shadowMargin
        expect(abs(toastWindow.frame.minY - aboveSheet) < 0.5, "Sheet 打开时提示浮在它上方")
        sheet.tuckForDrag()
        await waitUntilHidden(panel)
        await sleep(100)
        expect(abs(toastWindow.frame.minY - aboveDock) < 0.5, "拖出卡片、Sheet 暂时让开时，提示回到 Dock 上方")
        sheet.restoreAfterDrag()
        await sleep(350)
        // 浮动面板不在 orderedIndex 的范围内，按窗口编号的前后顺序判断
        let windowOrder = NSWindow.windowNumbers() ?? []
        expect(
            abs(toastWindow.frame.minY - aboveSheet) < 0.5
                && windowOrder.firstIndex(of: toastWindow.windowNumber as NSNumber) ?? .max
                    < windowOrder.firstIndex(of: panel.windowNumber as NSNumber) ?? .max,
            "Sheet 升回来时提示跟上去，并且在 Sheet 前面")
        sheet.hide()
        await waitUntilHidden(panel)
        await sleep(100)
        expect(abs(toastWindow.frame.minY - aboveDock) < 0.5, "Sheet 收起后提示在 Dock 上方")
        sheet.toast.dismiss()

        // SH-12：空格打开快速查看后主动聚焦独立窗口，Esc 在预览窗口内关闭它。
        panel = await prepare(sheet)
        let previousApp = NSWorkspace.shared.frontmostApplication
        sendKey(panel, code: 53, characters: "\u{1B}")
        await sleep(100)
        sendKey(panel, code: 49, characters: " ")
        await sleep(300)
        expect(
            sheet.quickLook.isShown && sheet.quickLook.window?.isKeyWindow == true && !sheet.isShown,
            "空格必须打开并聚焦快速查看，底部栏随焦点转移收起")
        sendKey(sheet.quickLook.window!, code: 53, characters: "\u{1B}")
        await sleep(300)
        expect(!sheet.quickLook.isShown && !sheet.isShown, "预览窗口获得的 Esc 关闭预览")
        sheet.hide()
        await waitUntilHidden(panel)
        // SH-08、SH-12：由生产关闭路径交还焦点，不能在测试里手动切回原 App。
        await waitUntil {
            NSWorkspace.shared.frontmostApplication?.processIdentifier == previousApp?.processIdentifier
                && !NSApp.isActive && NSApp.keyWindow == nil
        }
        expect(
            NSWorkspace.shared.frontmostApplication?.processIdentifier == previousApp?.processIdentifier
                && previousApp?.processIdentifier != ProcessInfo.processInfo.processIdentifier
                && NSApp.keyWindow == nil,
            "关闭快速查看后自动恢复原 App，后续粘贴继续交给原窗口")

        // D-24：第一次 Esc 只清空并收起搜索，再按一次才收起 Sheet。
        panel = await prepare(sheet)
        sendKey(panel, code: 53, characters: "\u{1B}")
        await sleep(60)
        expect(sheet.isShown && !(panel.firstResponder is NSTextView), "第一次 Esc 只能收起搜索框")
        sendKey(panel, code: 53, characters: "\u{1B}")
        await waitUntilHidden(panel)
        expect(!sheet.isShown, "搜索框收起后再按 Esc 必须收起 Sheet")

        // 直接输入后立即回车只交给搜索框，不能粘贴当前选择。
        panel = await prepare(sheet, waitAfterTyping: 0)
        pressReturn(panel)
        await sleep(120)
        expect(
            FakeAutoPaste.sentTargets.isEmpty && sheet.isShown,
            "直接输入后立即回车不能粘贴当前选择")
        sheet.hide()
        await waitUntilHidden(panel)

        // 停顿超过输入窗口后，第一次回车必须正常粘贴。
        panel = await prepare(sheet, waitAfterTyping: 250)
        let target = FakeAutoPaste.otherApp
        pressReturn(panel)
        // D-68：按下回车就交出键盘焦点，面板留在屏幕上继续滑出；滑完之前就发送 ⌘V
        expect(!panel.isKeyWindow && panel.isVisible, "按下回车后面板必须立刻交出键盘焦点，继续滑出")
        await sleep(450)
        expect(FakeAutoPaste.sentTargets == [target], "正常粘贴必须只发送一次到原目标")
        expect(FakeAutoPaste.sentWhileSheetVisible, "不能等收起动画播完才发送 ⌘V")
        expect(!FakeAutoPaste.sentWithLocalKeyWindow, "发送时不能有 wdrop 的 key window")
        expect(FakeAutoPaste.pasteboard.string(forType: .string) == "wa", "粘贴的必须是选中的卡片")

        // D-39：wdrop 自己是前台 App 时（管理窗口打开着）没有粘贴目标：不能把自己切到后台，也不发送 ⌘V。
        panel = await prepare(sheet)
        FakeAutoPaste.frontmost = ProcessInfo.processInfo.processIdentifier
        pressReturn(panel)
        expect(panel.isKeyWindow && NSApp.isActive, "wdrop 是前台 App 时不能交出焦点")
        await waitUntilHidden(panel)
        await sleep(100)
        expect(FakeAutoPaste.sentTargets.isEmpty, "wdrop 是前台 App 时只复制，不发送 ⌘V")

        // 等待焦点恢复期间切换了前台 App：内容不能粘贴到另一个 App。
        panel = await prepare(sheet)
        pressReturn(panel)
        FakeAutoPaste.frontmost = 2
        await waitUntilHidden(panel)
        await sleep(100)
        expect(FakeAutoPaste.sentTargets.isEmpty, "前台 App 切换后不能继续粘贴")

        // ⌘V 发出后、Sheet 还没滑完时重新打开：旧动画的回调不能移除面板。
        panel = await prepare(sheet)
        pressReturn(panel)
        await waitUntil { !FakeAutoPaste.sentTargets.isEmpty }
        sheet.show()
        await sleep(350)
        expect(sheet.isShown && panel.isVisible && panel.isKeyWindow, "重新打开后 Sheet 必须保持可用")
        expect(FakeAutoPaste.sentTargets.count == 1, "重新打开不能重复发送")
        sheet.hide()
        await sleep(300)

        // 即使 Sheet 没有重新打开，其他 wdrop 窗口取得焦点时也不能继续发送。
        panel = await prepare(sheet)
        pressReturn(panel)
        let otherWindow = FloatingPanel()
        otherWindow.setFrame(NSRect(x: 100, y: 100, width: 100, height: 60), display: false)
        otherWindow.makeKeyAndOrderFront(nil)
        await sleep(180)
        expect(FakeAutoPaste.sentTargets.isEmpty, "其他本地窗口取得焦点后不能继续粘贴")
        otherWindow.orderOut(nil)
        await waitUntilHidden(panel)

        // 动画还没结束时重新打开；旧动画回调不能启动粘贴。
        panel = await prepare(sheet)
        pressReturn(panel)
        sheet.show()
        await sleep(450)
        expect(
            panel.isVisible && panel.isKeyWindow && FakeAutoPaste.sentTargets.isEmpty,
            "重新打开必须取消还没发送的粘贴，并重新接收键盘输入")
        sheet.hide()
        await sleep(300)

        // 安全输入确认：长按 Return 的重复事件不能替用户作决定。
        FakeAutoPaste.reset()
        let answer = Task { await confirmation.ask(content, on: NSScreen.main) }
        await sleep(180)
        guard let card = NSApp.keyWindow else { fail("确认卡片未显示") }
        pressReturn(card, isRepeat: true)
        await sleep(60)
        expect(card.isVisible, "重复回车必须被吞掉，确认卡片应继续等待")
        pressReturn(card)
        expect(await answer.value, "松开后重新按回车应正常确认")

        // 等待确认期间重新打开 Sheet，取消后旧任务不能再次发送。
        panel = await prepare(sheet, secure: true)
        pressReturn(panel)
        await sleep(450)
        guard let pendingCard = NSApp.keyWindow, pendingCard !== panel else { fail("安全输入时未请求确认") }
        sheet.show()
        await sleep(200)
        expect(!pendingCard.isVisible && FakeAutoPaste.sentTargets.isEmpty, "重新打开必须关闭旧确认并取消粘贴")
        sheet.hide()
        await sleep(300)

        // 已确认后的等待同样可以取消。
        // 机器慢时 20 ms 的等待可能拖到粘贴已经发出，那样就不是要测的情况，重来一次。
        for attempt in 1... {
            panel = await prepare(sheet, secure: true)
            pressReturn(panel)
            await sleep(450)
            guard let confirmedCard = NSApp.keyWindow else { fail("确认卡片未显示") }
            pressReturn(confirmedCard)
            await sleep(20)
            if FakeAutoPaste.sentTargets.isEmpty { break }
            guard attempt < 5 else { fail("确认后总是来不及在粘贴发出前重新打开") }
            sheet.hide()
            await waitUntilHidden(panel)
        }
        sheet.show()
        await sleep(180)
        expect(FakeAutoPaste.sentTargets.isEmpty, "确认后重新打开也不能执行旧粘贴")
        sheet.hide()
        await sleep(300)

        // 新鲜的安全输入确认仍然可以粘贴。
        panel = await prepare(sheet, secure: true)
        let confirmedTarget = FakeAutoPaste.otherApp
        pressReturn(panel)
        await sleep(450)
        guard let normalCard = NSApp.keyWindow else { fail("确认卡片未显示") }
        pressReturn(normalCard)
        await waitUntil { !FakeAutoPaste.sentTargets.isEmpty }
        expect(FakeAutoPaste.sentTargets == [confirmedTarget], "正常确认后必须粘贴一次")

        // 用户取消时只保留复制结果。
        panel = await prepare(sheet, secure: true)
        pressReturn(panel)
        await sleep(450)
        guard let cancelledCard = NSApp.keyWindow else { fail("确认卡片未显示") }
        sendKey(cancelledCard, code: 53, characters: "\u{1B}")
        await sleep(180)
        expect(FakeAutoPaste.sentTargets.isEmpty, "取消确认不能发送粘贴")

        await verifyNameInput(sheet, database: database)
        await verifyTextEntryOutsideClick(sheet)
        await verifyDoubleClick(sheet, library: library)
        await verifyPinnedStack(sheet, database: database)
        await verifyDrops(sheet, database: database, storageRoot: storageRoot)
        await verifyShakeDrop(sheet, database: database, storageRoot: storageRoot)
        await verifyFilters(sheet, database: database)
        await verifyMultipleSelection(sheet, database: database)
        await verifyCardOrder(sheet, database: database)
        await verifyTextTransform(sheet, database: database)
        await verifySearchAfterRapidReopening(sheet)
        await verifyLongTextActions(sheet, database: database)
    }

    /// D-58：在 Sheet 中新建集合时用卡片输入名称：不激活 wdrop，Sheet 不收起；每次打开时默认名称都全选，
    /// 直接打字替换。Esc 取消，↩ 新建，之后 Sheet 继续接收键盘输入。
    private static func verifyNameInput(_ sheet: SheetController, database: AppDatabase) async {
        do {
            // 加入集合会把条目钉住到库，用单独的条目，不影响其他测试用到的 wa
            let item = try database.saveClipboardItem(
                Item(zone: .clipboard, kind: .text, title: "member", searchText: "member"),
                representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data("member".utf8))])
            let panel = await prepare(sheet)
            let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier
            let collectionCount = try database.collections().count
            for confirms in [false, true] {
                sheet.perform(.addToNewCollection([item]))
                await sleep(300)
                guard let card = NSApp.keyWindow, card !== panel, let field = card.firstResponder as? NSTextView else {
                    fail("输入名称的卡片必须成为 key window，输入框获得焦点")
                }
                expect(
                    field.string == "Untitled Collection"
                        && field.selectedRange() == NSRange(location: 0, length: field.string.utf16.count),
                    "每次打开时默认名称都全选")
                expect(
                    sheet.isShown && NSWorkspace.shared.frontmostApplication?.processIdentifier == frontmost,
                    "输入名称时不激活 wdrop，Sheet 不收起")
                if confirms {
                    field.insertText("Work", replacementRange: NSRange(location: NSNotFound, length: 0))
                    pressReturn(card)
                } else {
                    sendKey(card, code: 53, characters: "\u{1B}")
                }
                await sleep(300)
                expect(sheet.isShown && panel.isKeyWindow, "关闭输入名称的卡片后 Sheet 继续接收键盘输入")
            }
            let collections = try database.collections()
            guard collections.count == collectionCount + 1, let work = collections.first(where: { $0.name == "Work" })
            else { fail("Esc 不新建，↩ 按输入的名称新建一个集合") }
            expect(try database.collectionIDs(containingAll: [item.id]).contains(work.id), "新建的集合中有这张卡片")
            sheet.hide()
            await waitUntilHidden(panel)
            sheet.toast.dismiss()
        } catch {
            fail("输入名称回归失败：\(error)")
        }
    }

    /// SH-06、D-89：编辑卡片可以一直开着，但不能让 Sheet 收不起来。焦点在 Sheet 和卡片之间切换时不收起；
    /// 落到其他窗口时 Sheet 收起、卡片留着，重新唤出后也一样。卡片关闭后 Sheet 继续接收键盘输入。
    private static func verifyTextEntryOutsideClick(_ sheet: SheetController) async {
        // 代表 Sheet 和卡片以外的窗口：点击它等于点击 Sheet 以外的区域
        let outside = FloatingPanel()
        outside.setFrame(NSRect(x: 0, y: 0, width: 10, height: 10), display: false)
        defer { outside.orderOut(nil) }
        let panel = await prepare(sheet)
        sheet.perform(.newText(nil))
        await sleep(300)
        guard let card = NSApp.keyWindow, card !== panel, TextEntryController.presented?.owns(card) == true else {
            fail("新建文本的卡片必须成为 key window")
        }
        expect(sheet.isShown, "打开编辑卡片时 Sheet 不收起")
        panel.makeKeyAndOrderFront(nil)
        await sleep(100)
        expect(sheet.isShown && panel.isKeyWindow, "从卡片点回 Sheet 时不收起")
        card.makeKeyAndOrderFront(nil)
        await sleep(100)
        expect(sheet.isShown && card.isKeyWindow, "从 Sheet 点回卡片时不收起")

        outside.makeKeyAndOrderFront(nil)
        await waitUntilHidden(panel)
        expect(card.isVisible && TextEntryController.presented != nil, "卡片有焦点时点击外面：Sheet 收起，卡片留着")

        sheet.show()
        await sleep(350)
        expect(sheet.isShown && panel.isKeyWindow && card.isVisible, "卡片开着时重新唤出，Sheet 接收键盘输入")
        outside.makeKeyAndOrderFront(nil)
        await waitUntilHidden(panel)
        expect(card.isVisible, "Sheet 有焦点时点击外面：Sheet 收起，卡片留着")

        sheet.show()
        await sleep(350)
        card.makeKeyAndOrderFront(nil)
        await sleep(100)
        // 没有改动时 Esc 关闭卡片
        sendKey(card, code: 53, characters: "\u{1B}")
        await sleep(300)
        expect(
            !card.isVisible && TextEntryController.presented == nil && sheet.isShown && panel.isKeyWindow,
            "关闭卡片不算点击外面，Sheet 继续接收键盘输入")
        sheet.hide()
        await waitUntilHidden(panel)
    }

    /// SH-28：双击卡片粘贴，和选中后按 ↩ 相同。双击堆时粘贴整堆：第一次点击已经展开了堆，
    /// 第二次按下的位置上是子卡片，不能只粘贴它。
    private static func verifyDoubleClick(_ sheet: SheetController, library: Library) async {
        do {
            var panel = await prepare(sheet)
            // 搜索词刚过滤出卡片，等它布局好
            await waitUntil { sheet.cards.displayedItems.first.flatMap { sheet.cards.cardFrames[$0.id] } != nil }
            await sleep(350)
            guard let item = sheet.cards.displayedItems.first, let frame = sheet.cards.cardFrames[item.id] else {
                fail("找不到卡片")
            }
            let point = CGPoint(x: frame.midX, y: frame.midY)
            await click(panel, at: point, count: 1)
            await click(panel, at: point, count: 2)
            await waitUntilHidden(panel)
            await sleep(200)
            expect(
                FakeAutoPaste.sentTargets.count == 1 && FakeAutoPaste.pasteboard.string(forType: .string) == "wa",
                "双击卡片粘贴它")

            let folder = URL.temporaryDirectory.appending(
                path: "wdrop-double-click-\(UUID())", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: folder) }
            let urls = try ["a.txt", "b.txt"].map { name in
                let url = folder.appending(path: name)
                try Data(name.utf8).write(to: url)
                return url
            }
            let stack = try library.addFiles(urls, to: .shelf, as: .reference)
            FakeAutoPaste.reset()
            sheet.toggle(.shelf)
            await waitUntil { sheet.cards.cardFrames[stack.id] != nil }
            await sleep(350)
            panel = sheet.panel
            guard let stackFrame = sheet.cards.cardFrames[stack.id] else { fail("找不到堆的卡片") }
            let stackPoint = CGPoint(x: stackFrame.midX, y: stackFrame.midY)
            await click(panel, at: stackPoint, count: 1)
            await waitUntil {
                sheet.cards.expandedStack?.id == stack.id
                    && sheet.cards.item(at: stackPoint).map { $0.id != stack.id }
                        == true
            }
            expect(sheet.cards.expandedStack?.id == stack.id, "单击堆时展开")
            await click(panel, at: stackPoint, count: 2)
            await waitUntilHidden(panel)
            await sleep(200)
            let pasted = FakeAutoPaste.pasteboard.readObjects(forClasses: [NSURL.self]) as? [URL] ?? []
            expect(
                FakeAutoPaste.sentTargets.count == 1 && Set(pasted.map(\.lastPathComponent)) == ["a.txt", "b.txt"],
                "双击堆时粘贴整堆")
            // 拖入测试要求暂存是空的
            try library.database.markDeleted([stack.id], at: .now)
        } catch {
            fail("双击粘贴回归失败：\(error)")
        }
    }

    /// 在 Sheet 中点击，事件经过 Sheet 的本地事件监听。`count` 为 2 时是双击的第二下。
    private static func click(_ window: NSWindow, at point: CGPoint, count: Int) async {
        guard let container = window.contentView else { fail("找不到 Sheet 的内容视图") }
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            guard
                let event = NSEvent.mouseEvent(
                    with: type, location: container.convert(point, to: nil), modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                    eventNumber: 1, clickCount: count, pressure: type == .leftMouseDown ? 1 : 0)
            else { fail("无法创建鼠标事件") }
            NSApp.sendEvent(event)
            await sleep(30)
        }
    }

    /// CB-34：用真实搜索框和已选卡片验证删除、撤销分别作用于当前焦点。
    private static func verifySearchEditingKeys(_ sheet: SheetController) async {
        let panel = await prepare(sheet)
        guard let editor = panel.firstResponder as? NSTextView, let card = sheet.cards.selectedItem else {
            fail("需要聚焦的搜索框和选中的测试卡片")
        }
        var cardUndoCount = 0
        sheet.actions.undoAction = { cardUndoCount += 1 }
        // 打字的撤销分组在事件循环下一轮才结束；没结束就删除，系统会把两步合成一步撤销
        await waitUntil { editor.undoManager?.groupingLevel == 0 }
        editor.setSelectedRange(NSRange(location: 1, length: 0))
        sendKey(panel, code: 51, characters: "\u{7F}", modifiers: .command)
        expect(editor.string == "a" && sheet.model.query == "a", "⌘⌫ 只删除光标到行首的搜索文字")
        sendKey(panel, code: 6, characters: "z", modifiers: .command)
        expect(editor.string == "wa" && cardUndoCount == 0, "⌘Z 撤销文字编辑，保留卡片的撤销操作")
        sendKey(panel, code: 6, characters: "Z", modifiers: [.command, .shift])
        expect(editor.string == "a", "⇧⌘Z 重做文字编辑")
        sendKey(panel, code: 6, characters: "z", modifiers: .command)
        editor.setSelectedRange(NSRange(location: 1, length: 1))
        sendKey(panel, code: 51, characters: "\u{7F}", modifiers: .command)
        expect(editor.string == "w", "⌘⌫ 有选区时只删除选中的文字")
        sendKey(panel, code: 0, characters: "a", modifiers: .command)
        sendKey(panel, code: 51, characters: "\u{7F}", modifiers: .command)
        sendKey(panel, code: 51, characters: "\u{7F}", modifiers: .command, isRepeat: true)
        expect(editor.string.isEmpty && panel.firstResponder === editor, "清空后继续按 ⌘⌫ 仍停留在搜索框")
        let saved = try? sheet.database.item(id: card.id)
        expect(saved?.id == card.id && saved?.deletedAt == nil, "重复 ⌘⌫ 必须保留选中的卡片")
        editor.undoManager?.removeAllActions()
        sendKey(panel, code: 6, characters: "z", modifiers: .command)
        expect(editor.string.isEmpty && cardUndoCount == 0, "没有文字可撤销时也不会撤销卡片操作")

        sendKey(panel, code: 53, characters: "\u{1B}")
        await waitUntil { !(panel.firstResponder is NSTextView) && sheet.cards.selection == card.id }
        sendKey(panel, code: 6, characters: "z", modifiers: .command)
        expect(cardUndoCount == 1, "离开搜索框后 ⌘Z 才撤销卡片操作")
        sendKey(panel, code: 51, characters: "\u{7F}", modifiers: .command)
        expect((try? sheet.database.item(id: card.id))?.deletedAt != nil, "卡片获得焦点后 ⌘⌫ 删除卡片")
        sendKey(panel, code: 6, characters: "z", modifiers: .command)
        let restored = try? sheet.database.item(id: card.id)
        expect(restored?.id == card.id && restored?.deletedAt == nil, "⌘Z 恢复刚删除的卡片")
        sheet.toast.dismiss()
        sheet.hide()
        await waitUntilHidden(panel)
    }

    /// SH-01、D-24：搜索有焦点时快速关闭再打开，立即输入的首批字符不能丢失；⌘F 和 Esc 仍正常工作。
    private static func verifySearchAfterRapidReopening(_ sheet: SheetController) async {
        let panel = await prepare(sheet)
        sheet.hide()
        sheet.show()
        expect(!(panel.firstResponder is NSTextView), "快速重开时不能恢复上次的文本编辑焦点")
        // 不等布局或收起动画完成，模拟唤出后立即打字。
        sendKey(panel, code: 13, characters: "w")
        sendKey(panel, code: 0, characters: "a")
        await sleep(250)
        guard let editor = panel.firstResponder as? NSTextView else { fail("快速重开后直接打字必须聚焦搜索") }
        expect(editor.string == "wa", "快速重开后的连续输入不能丢字或混入上次的搜索词")
        sendKey(panel, code: 3, characters: "f", modifiers: .command)
        expect(editor.selectedRange() == NSRange(location: 0, length: 2), "⌘F 必须全选已有搜索词")
        sendKey(panel, code: 53, characters: "\u{1B}")
        await sleep(60)
        expect(
            sheet.isShown && !sheet.model.isSearchExpanded && !(panel.firstResponder is NSTextView),
            "快速重开后 Esc 仍只清空并收起搜索")
        sendKey(panel, code: 53, characters: "\u{1B}")
        await waitUntilHidden(panel)
        expect(!sheet.isShown, "再次 Esc 必须收起快速重开的 Sheet")
    }

    /// CB-26：变换后作为纯文本粘贴，原条目不变；文字不符合要求时只提示，不写剪贴板、不收起 Sheet。
    private static func verifyTextTransform(_ sheet: SheetController, database: AppDatabase) async {
        do {
            let item = try database.saveClipboardItem(
                Item(zone: .clipboard, kind: .text, title: "wdrop 暂存", searchText: "wdrop 暂存"),
                representations: [
                    .init(itemIndex: 0, type: "public.utf8-plain-text", data: Data("  wdrop 暂存\n".utf8))
                ])
            var panel = await prepare(sheet)
            sheet.perform(.transformText(item, .trimWhitespace))
            await waitUntilHidden(panel)
            await sleep(200)
            expect(FakeAutoPaste.pasteboard.string(forType: .string) == "wdrop 暂存", "变换后粘贴变换的结果")
            expect(FakeAutoPaste.sentTargets.count == 1, "变换后自动粘贴")
            expect(
                try database.representations(of: item).first?.data == Data("  wdrop 暂存\n".utf8), "原条目的内容不变")

            panel = await prepare(sheet)
            let changeCount = FakeAutoPaste.pasteboard.changeCount
            sheet.perform(.transformText(item, .formatJSON))
            await sleep(300)
            expect(
                sheet.isShown && FakeAutoPaste.pasteboard.changeCount == changeCount, "不是 JSON 时不写剪贴板、不收起 Sheet")
            sheet.hide()
            await waitUntilHidden(panel)
            sheet.toast.dismiss()
        } catch {
            fail("文本变换回归失败：\(error)")
        }
    }

    /// SH-20、CB-22、CB-26：没有独立纯文本格式的记录也能粘贴、变换和拖出完整内容。
    private static func verifyLongTextActions(_ sheet: SheetController, database: AppDatabase) async {
        do {
            let text = String(repeating: "long line\n", count: 200) + "original ending"
            let link = "https://example.invalid/?" + String(repeating: "a", count: 2_000) + "&tail=complete"
            let entry = try database.insert(
                Item(zone: .clipboard, kind: .text, title: "wa long text", searchText: text))
            let linkEntry = try database.insert(
                Item(zone: .clipboard, kind: .link, title: "wa long link", searchText: link))
            sheet.model.select(.clipboard)
            var panel = await prepare(sheet)
            await waitUntil { sheet.cards.items.contains { $0.id == linkEntry.id } }
            guard let card = sheet.cards.items.first(where: { $0.id == entry.id }),
                let linkCard = sheet.cards.items.first(where: { $0.id == linkEntry.id })
            else { fail("没有加载长文本和长链接卡片") }
            expect(card.searchText.count == ItemRow.textLength, "粘贴操作收到的是卡片的短文本")
            expect(linkCard.searchText.count == ItemRow.textLength, "拖出操作收到的是卡片的短链接")
            let (writers, _) = try sheet.pasteboardWriters(for: linkCard)
            expect((writers.first as? NSPasteboardItem)?.string(forType: .URL) == link, "拖出完整链接")

            for plainText in [false, true] {
                sheet.perform(.paste([card], plainText: plainText))
                await waitUntilHidden(panel)
                expect(FakeAutoPaste.pasteboard.string(forType: .string) == text, "粘贴保留没有独立纯文本格式的原文")
                panel = await prepare(sheet)
            }
            sheet.perform(.transformText(card, .uppercase))
            await waitUntilHidden(panel)
            expect(FakeAutoPaste.pasteboard.string(forType: .string) == text.uppercased(), "变换使用完整文本")
        } catch {
            fail("长内容操作回归失败：\(error)")
        }
    }

    /// PRD-01 §6.3、CB-25、D-35：⇧→ 和 ⌘ 点击多选；↩ 把文字按选择的顺序用换行连接后粘贴，跳过图片；
    /// CB-24、D-68：卡片在 Sheet 滑完后才换位，滑出途中看不到顺序变化；滑出途中重新打开时这次粘贴也要记下。
    /// Sheet 打开时换位（如再次复制）没有动画，直接到新位置。
    private static func verifyCardOrder(_ sheet: SheetController, database: AppDatabase) async {
        func text(_ string: String) throws -> Item {
            try database.saveClipboardItem(
                Item(zone: .clipboard, kind: .text, title: string, searchText: string),
                representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data(string.utf8))])
        }
        /// 打开 Sheet，清除 prepare 输入的搜索词，等卡片区显示全部条目。
        func prepareCards(first: Item.ID) async -> NSWindow {
            let panel = await prepare(sheet)
            sendKey(panel, code: 53, characters: "\u{1B}")
            // 等搜索框真正失去焦点（D-24），再操作卡片
            await sleep(100)
            await waitUntil { sheet.cards.items.first?.id == first }
            return panel
        }
        do {
            let older = try text("较早的条目")
            let newer = try text("较新的条目")
            let cards = sheet.cards

            var panel = await prepareCards(first: newer.id)
            cards.select(older.id)
            // 选中和回车落在同一轮事件循环时，收起动画会被打断；实际操作中它们至少隔一帧
            await sleep(100)
            pressReturn(panel)
            // 面板移除之后才记录这次粘贴。滑出期间一直检查顺序，不看某个固定时刻，机器慢时也成立
            expect(panel.isVisible, "按下回车后 Sheet 还在滑出")
            var movedWhileVisible = false
            for _ in 0..<400 where panel.isVisible {
                if cards.items.first?.id != newer.id { movedWhileVisible = true }
                await sleep(5)
            }
            expect(!movedWhileVisible, "Sheet 滑出途中卡片不能换位")
            await waitUntilHidden(panel)
            await waitUntil { cards.items.first?.id == older.id }
            expect(cards.items.first?.id == older.id, "Sheet 滑完后把粘贴的卡片移到最前（CB-24）")

            panel = await prepareCards(first: older.id)
            cards.select(newer.id)
            await sleep(100)
            pressReturn(panel)
            sheet.show()
            await waitUntil { cards.items.first?.id == newer.id }
            expect(cards.items.first?.id == newer.id, "滑出途中重新打开时也要记下这次粘贴（CB-24）")
            sheet.hide()
            await waitUntilHidden(panel)

            // 鼠标在 Sheet 上时，卡片换位会改变悬停状态，画面的变化不全是换位造成的
            panel = await prepareCards(first: newer.id)
            // 清除搜索词时卡片有增删，等 SH-27 的动画播完
            await sleep(400)
            if !sheet.visibleFrame.contains(NSEvent.mouseLocation),
                let first = cards.cardFrames[newer.id], let second = cards.cardFrames[older.id]
            {
                // 这两张互换位置。只比较正文：卡片顶部的相对时间会随时间变化
                let bodies = first.union(second).divided(atDistance: 60, from: .minYEdge).remainder
                try database.markUsed(older.id, movesToFront: true)
                await waitUntil { cards.items.first?.id == older.id }
                await sleep(30)
                let moved = snapshot(of: panel, in: bodies)
                await sleep(400)
                expect(looksSame(moved, snapshot(of: panel, in: bodies)), "Sheet 打开时换位不能有动画")
            }
            sheet.hide()
            await waitUntilHidden(panel)
        } catch {
            fail("卡片顺序的测试失败：\(error)")
        }
    }

    /// 窗口这个区域当前的画面。`frame` 和 `SheetCards.cardFrames` 一样，左上角为原点。
    private static func snapshot(of window: NSWindow, in frame: CGRect) -> NSBitmapImageRep? {
        guard let view = window.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: frame) else {
            return nil
        }
        view.cacheDisplay(in: frame, to: bitmap)
        return bitmap
    }

    /// 两个画面看起来是否相同。选中框的抗锯齿每次重绘略有差别（实测最多差 8），文字和选中框移动时差得远比这大。
    private static func looksSame(_ first: NSBitmapImageRep?, _ second: NSBitmapImageRep?) -> Bool {
        guard let first, let second, let firstData = first.bitmapData, let secondData = second.bitmapData,
            first.bytesPerPlane == second.bytesPerPlane
        else { return false }
        return (0..<first.bytesPerPlane).allSatisfy { abs(Int(firstData[$0]) - Int(secondData[$0])) < 32 }
    }

    /// 全是图片时一起粘贴，每张是剪贴板中单独的一项。粘贴后按选择的顺序移到最前（CB-24）。
    private static func verifyMultipleSelection(_ sheet: SheetController, database: AppDatabase) async {
        func text(_ string: String) throws -> Item {
            try database.saveClipboardItem(
                Item(zone: .clipboard, kind: .text, title: string, searchText: string),
                representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data(string.utf8))])
        }
        func image(_ byte: UInt8) throws -> Item {
            var item = Item(zone: .clipboard, kind: .image, title: "")
            item.contentHash = "image-\(byte)"
            return try database.saveClipboardItem(
                item, representations: [.init(itemIndex: 0, type: "public.png", data: Data([byte]))])
        }
        // CB-24 的默认值（只注册，不写入测试程序的偏好设置）
        UserDefaults.standard.register(defaults: [Preferences.Key.clipboardMovesPastedToFront: true])
        do {
            let second = try text("第二段")
            let first = try text("第一段")
            let picture = try image(1)
            let otherPicture = try image(2)
            let cards = sheet.cards

            // 最左边是最新的图片；⇧→ 从它开始扩展，两张图片按选择的顺序成为两项
            var panel = await prepare(sheet)
            sendKey(panel, code: 53, characters: "\u{1B}")
            // 等搜索框真正失去焦点（D-24），再操作卡片
            await sleep(100)
            await waitUntil { cards.items.first?.id == otherPicture.id }
            sendArrow(panel, right: true, modifiers: .shift)
            expect(cards.selectedIDs == [otherPicture.id, picture.id], "⇧→ 把右边的卡片加入多选")
            sendArrow(panel, right: true, modifiers: .shift)
            sendArrow(panel, right: false, modifiers: .shift)
            expect(cards.selectedIDs == [otherPicture.id, picture.id], "⇧← 收回多选到起点和当前卡片之间")
            pressReturn(panel)
            await waitUntilHidden(panel)
            await sleep(200)
            let pasted = FakeAutoPaste.pasteboard.pasteboardItems ?? []
            expect(
                pasted.map { $0.data(forType: .png) } == [Data([2]), Data([1])], "全是图片时按选择的顺序一起粘贴")

            // ⌘ 点击按点击的顺序多选；有文字时只粘贴文字，跳过图片
            panel = await prepare(sheet)
            sendKey(panel, code: 53, characters: "\u{1B}")
            // 等搜索框真正失去焦点（D-24），再操作卡片
            await sleep(100)
            await waitUntil { cards.items.first?.id == otherPicture.id }
            cards.select(second.id)
            cards.click(picture.id, modifiers: .command)
            cards.click(first.id, modifiers: .command)
            expect(cards.selectedIDs == [second.id, picture.id, first.id], "⌘ 点击按点击的顺序加入多选")
            cards.click(picture.id, modifiers: .command)
            expect(cards.selectedIDs == [second.id, first.id], "再次 ⌘ 点击移出多选")
            cards.click(picture.id, modifiers: .command)
            pressReturn(panel)
            await waitUntilHidden(panel)
            await sleep(200)
            expect(FakeAutoPaste.pasteboard.string(forType: .string) == "第二段\n第一段", "文字按选择的顺序用换行连接")
            expect(FakeAutoPaste.pasteboard.pasteboardItems?.count == 1, "有文字时跳过图片")
            let front = try database.items(in: .clipboard).prefix(2).map(\.id)
            expect(front == [second.id, first.id], "粘贴后按选择的顺序移到最前，跳过的图片不动（CB-24）")

            // ⇧ 点击从起点选到这一张，单击回到只选一张
            panel = await prepare(sheet)
            sendKey(panel, code: 53, characters: "\u{1B}")
            // 等搜索框真正失去焦点（D-24），再操作卡片
            await sleep(100)
            await waitUntil { cards.items.first?.id == second.id }
            // 现在的顺序：第二段、第一段、两张图片（都在前面的粘贴中移到了最前）
            cards.click(picture.id, modifiers: .shift)
            expect(
                cards.selectedIDs == [second.id, first.id, otherPicture.id, picture.id], "⇧ 点击选中起点到这一张之间的卡片")
            cards.click(picture.id, modifiers: [])
            expect(cards.selectedIDs == [picture.id], "单击只选中这一张")
            sheet.hide()
            await waitUntilHidden(panel)
            sheet.toast.dismiss()
        } catch {
            fail("多选回归失败：\(error)")
        }
    }

    /// SE-03、SH-11：选择筛选后卡片区只剩符合条件的条目；切换标签清除，同标签重开保留。
    private static func verifyFilters(_ sheet: SheetController, database: AppDatabase) async {
        let url = "https://example.com/filter"
        _ = try? database.saveClipboardItem(
            Item(zone: .clipboard, kind: .link, title: url, searchText: url),
            representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data(url.utf8))])
        sheet.model.collapseSearch()
        sheet.show()
        await sleep(350)
        guard let panel = NSApp.keyWindow else { fail("Sheet 未成为 key window") }
        sheet.cards.filterSelection = .init(kind: .link)
        await waitUntil { sheet.cards.items.map(\.kind) == [.link] && sheet.cards.facets.kinds.count > 1 }
        expect(sheet.cards.items.map(\.kind) == [.link], "选择「链接」后卡片区只剩链接")
        expect(sheet.cards.facets.kinds.contains { $0.value == .text }, "类型菜单仍列出其他类型，可以直接换一个")
        sendArrow(panel, right: true, modifiers: .command)
        await sleep(60)
        expect(sheet.cards.filterSelection.isEmpty, "切换标签时清除筛选")
        sendArrow(panel, right: false, modifiers: .command)
        await sleep(60)
        sheet.cards.filterSelection = .init(kind: .link)
        sheet.model.query = "filter"
        sheet.hide()
        await waitUntilHidden(panel)
        sheet.show()
        await sleep(350)
        expect(sheet.cards.filterSelection.kind == .link && sheet.model.query == "filter", "同标签重新弹出保留筛选和搜索")
        expect(!sheet.model.isSearchFocused, "保留搜索时不抢输入焦点")

        // JV-20：右键「分类 ▸」手动设置分类；之后「分类 ▾」中出现这个分类，搜索分类名也能找到它（SE-02）
        guard let link = sheet.cards.items.first(where: { $0.title == url }) else { fail("没有找到筛选用的链接") }
        sheet.cards.perform(.setCategory([link], "article_link"))
        await waitUntil { sheet.cards.facets.categories.map(\.value) == ["article_link"] }
        expect((try? database.item(id: link.id))??.categorySource == .manual, "手动设置的分类记为手动")
        expect(sheet.cards.facets.categories.map(\.value) == ["article_link"], "设置分类后「分类 ▾」中出现这个分类")
        sheet.model.query = "Articles"
        await waitUntil { sheet.cards.items.map(\.id) == [link.id] }
        expect(sheet.cards.items.map(\.id) == [link.id], "搜索分类名能找到这个条目")
        sheet.hide()
        await waitUntilHidden(panel)
    }

    /// PRD-01 §7、PRD-02 §4：拖入文件和文字。用测试专用的剪贴板模拟拖拽，不需要真的拖动。
    private static func verifyDrops(_ sheet: SheetController, database: AppDatabase, storageRoot: URL) async {
        sheet.show()
        await sleep(350)
        guard let container = sheet.panel.contentView as? SheetContainerView else { fail("Sheet 的内容视图不对") }
        do {
            try FileManager.default.createDirectory(at: storageRoot, withIntermediateDirectories: true)
            let file = storageRoot.appending(path: "拖入的文件.txt")
            try Data("drop".utf8).write(to: file)
            let pasteboard = NSPasteboard.withUniqueName()
            defer { pasteboard.releaseGlobally() }
            pasteboard.clearContents()
            pasteboard.writeObjects([file as NSURL])

            let info = FakeDraggingInfo(pasteboard: pasteboard, window: sheet.panel)
            expect(container.draggingEntered(info) == [], "进入时还没有悬停在目标上")
            await sleep(300)
            expect(sheet.drop.isActive, "拖拽进入 Sheet 时必须切换为投放态")
            guard let shelf = sheet.drop.targetFrames[.shelf], let library = sheet.drop.targetFrames[.library] else {
                fail("投放目标没有布局")
            }
            info.move(to: shelf, in: container)
            expect(container.draggingUpdated(info) == .link, "放入暂存默认是引用，显示替身角标（ST-04）")
            expect(container.performDragOperation(info), "放入暂存必须成功")
            await waitUntil { (try? database.items(in: .shelf).count) == 1 }
            let added = try database.items(in: .shelf).first
            expect(added?.storage == .reference && added?.title == "拖入的文件.txt", "文件必须以引用放入暂存")
            // 暂存写入完成后，切换标签还要等主线程上的回调。
            await waitUntil { sheet.debugTab == .shelf && !sheet.drop.isActive }
            expect(sheet.debugTab == .shelf && !sheet.drop.isActive, "投放后回到普通状态并切到暂存标签（SH-46）")

            pasteboard.clearContents()
            pasteboard.setString("拖入的文字", forType: .string)
            _ = container.draggingEntered(info)
            await sleep(300)
            info.move(to: library, in: container)
            expect(container.draggingUpdated(info) == .copy, "文字一律保存副本（SH-42）")
            expect(container.performDragOperation(info), "钉住到库必须成功")
            await waitUntil { (try? database.items(in: .library).contains { $0.title == "拖入的文字" }) == true }
            expect(
                try database.items(in: .library).contains { $0.title == "拖入的文字" && $0.storage == .copy },
                "文字必须以副本钉住到库")
        } catch {
            fail("拖入回归失败：\(error)")
        }
        sheet.hide()
        await sleep(300)
        sheet.toast.dismiss()
    }

    /// SH-03、D-62：晃动唤出时直接是投放态，不等鼠标进入 Sheet，并保持到拖拽结束。
    private static func verifyShakeDrop(_ sheet: SheetController, database: AppDatabase, storageRoot: URL) async {
        guard let container = sheet.panel.contentView as? SheetContainerView else { fail("Sheet 的内容视图不对") }
        let panel = sheet.panel
        do {
            let file = storageRoot.appending(path: "晃动拖入的文件.txt")
            try Data("shake".utf8).write(to: file)
            let pasteboard = NSPasteboard.withUniqueName()
            defer { pasteboard.releaseGlobally() }
            pasteboard.clearContents()
            pasteboard.writeObjects([file as NSURL])
            let info = FakeDraggingInfo(pasteboard: pasteboard, window: panel)

            sheet.showForDrop(from: pasteboard)
            expect(sheet.drop.session?.content == .files(count: 1), "晃动唤出时不等鼠标进入，直接是投放态")
            await sleep(350)
            guard let shelf = sheet.drop.targetFrames[.shelf] else { fail("投放目标没有布局") }
            expect(shelf.maxY <= panel.frame.height, "Sheet 升起后，投放目标的位置要跟着更新")

            // 鼠标进入又离开：投放态保持，不再悬停在目标上
            _ = container.draggingEntered(info)
            info.move(to: shelf, in: container)
            expect(container.draggingUpdated(info) == .link, "移到「放入暂存」上时高亮，默认是引用")
            container.draggingExited(info)
            expect(sheet.drop.isActive && sheet.drop.session?.target == nil, "晃动唤出的投放态在拖拽离开后保持")

            // 投放态下看不到卡片，按键不能操作它们
            FakeAutoPaste.reset()
            pressReturn(panel)
            await sleep(180)
            expect(sheet.isShown && FakeAutoPaste.sentTargets.isEmpty, "投放态下按 ↩ 不能粘贴看不到的卡片")

            // 在 Sheet 以外的地方松手：0.3 s 后收起，下次弹出时回到卡片
            sheet.dragDidEnd()
            await waitUntilHidden(panel)
            expect(!sheet.drop.isActive, "收起后投放态结束")
            sheet.show()
            expect(!sheet.drop.isActive, "之后正常弹出时是卡片")
            sheet.hide()
            await waitUntilHidden(panel)

            // 松开鼠标的事件比投放的回调先到时，投放仍然成功
            sheet.showForDrop(from: pasteboard)
            await sleep(350)
            guard let library = sheet.drop.targetFrames[.library] else { fail("投放目标没有布局") }
            _ = container.draggingEntered(info)
            info.move(to: library, in: container)
            _ = container.draggingUpdated(info)
            sheet.dragDidEnd()
            expect(container.performDragOperation(info), "松开鼠标后才收到投放时，必须放入成功")
            let isPinned = { try database.items(in: .library).contains { $0.title == file.lastPathComponent } }
            await waitUntil { (try? isPinned()) == true }
            expect(try isPinned(), "晃动唤出后投放的文件必须钉住到库")
            await waitUntilHidden(panel)

            // 收起动画被打断时，不能把投放态带到下一次弹出
            sheet.showForDrop(from: pasteboard)
            await sleep(100)
            sheet.hide()
            sheet.show()
            expect(!sheet.drop.isActive, "收起动画中重新弹出时回到卡片")
            sheet.hide()
            await waitUntilHidden(panel)

            // Sheet 接收不了的内容：不显示没法投放的投放态
            pasteboard.clearContents()
            pasteboard.setData(Data("x".utf8), forType: NSPasteboard.PasteboardType("com.example.private"))
            sheet.showForDrop(from: pasteboard)
            expect(sheet.isShown && !sheet.drop.isActive, "接收不了的内容只弹出 Sheet")
            sheet.hide()
            await waitUntilHidden(panel)
        } catch {
            fail("晃动投放回归失败：\(error)")
        }
        sheet.toast.dismiss()
    }

    /// CB-33、ST-23：真实的钉住、撤销和恢复命令必须同步处理堆中的文件。
    /// 钉住可能要复制文件，在后台进行，所以等它完成后再检查。
    private static func verifyPinnedStack(_ sheet: SheetController, database: AppDatabase) async {
        do {
            let files = ["a.txt", "b.txt"].map {
                Item(zone: .clipboard, storage: .reference, kind: .file, title: $0)
            }
            let stack = try database.saveClipboardItem(
                Item(zone: .clipboard, storage: .reference, kind: .file, title: "a.txt, b.txt"), files: files)
            sheet.perform(.pin([stack]))
            await waitUntil { (try? database.item(id: stack.id)?.zone) == .library }
            expect(try database.item(id: stack.id)?.zone == .library, "钉住后父条目必须进入库")
            expect(try database.files(in: stack).allSatisfy { $0.zone == .library }, "钉住后子条目必须一起进入库")

            try database.markUsed(stack.id, movesToFront: false)
            sheet.actions.undoAction?()
            expect(try database.item(id: stack.id)?.zone == .clipboard, "撤销钉住后父条目必须回到剪贴板")
            expect(try database.files(in: stack).allSatisfy { $0.zone == .clipboard }, "撤销钉住后子条目必须一起返回")
            expect(try database.item(id: stack.id)?.useCount == 1, "撤销区域变化不能覆盖之后记录的使用次数")

            sheet.perform(.pin([stack]))
            await waitUntil { (try? database.item(id: stack.id)?.zone) == .library }
            try database.markDeleted([stack.id], at: .now.addingTimeInterval(-7_200))
            try database.trimClipboardHistory(
                olderThan: nil, keepingAtMost: 5_000, purgingDeletedBefore: .now.addingTimeInterval(-3_600))
            sheet.perform(.restore([stack]))
            let restoredFiles = try database.files(in: stack)
            expect(restoredFiles.map(\.id) == files.map(\.id), "恢复库中的堆时，文件不能因剪贴板清理丢失")
            expect(restoredFiles.allSatisfy { $0.zone == .library && $0.deletedAt == nil }, "恢复后子条目必须仍属于库")
            sheet.toast.dismiss()
        } catch {
            fail("钉住文件堆回归失败：\(error)")
        }
    }

    private static var content: ConfirmationController.Content {
        .init(systemImage: "lock", title: "Test", message: "Test", confirmTitle: "Paste")
    }

    private static func prepare(
        _ sheet: SheetController, secure: Bool = false, waitAfterTyping: Int = 250
    ) async -> NSWindow {
        FakeAutoPaste.reset()
        FakeAutoPaste.isSecureInputEnabled = secure
        // 每项粘贴用例从空搜索开始；SH-11 的同标签保留行为在 verifyFilters 单独验证。
        sheet.model.collapseSearch()
        sheet.cards.filterSelection = .init()
        sheet.show()
        await sleep(350)
        guard let panel = NSApp.keyWindow else { fail("Sheet 未成为 key window") }
        // D-24：空搜索时不占焦点；直接打字时展开并收到这次按键。
        expect(
            !sheet.model.isSearchFocused && !sheet.model.isSearchExpanded && sheet.model.query.isEmpty
                && !(panel.firstResponder is NSTextView),
            "弹出时搜索框必须清空并收起，不能获得焦点")
        sendKey(panel, code: 13, characters: "w")
        sendKey(panel, code: 0, characters: "a")
        // 等搜索结果更新到卡片区
        await sleep(waitAfterTyping)
        guard let editor = panel.firstResponder as? NSTextView, editor.string == "wa" else {
            fail("直接打字必须展开搜索框并按顺序输入")
        }
        return panel
    }

    /// 最多等 2 s。
    private static func waitUntil(_ condition: () -> Bool) async {
        for _ in 0..<100 where !condition() {
            await sleep(20)
        }
    }

    private static func waitUntilHidden(_ panel: NSWindow) async {
        for _ in 0..<160 {
            if !panel.isVisible { return }
            await sleep(5)
        }
        fail("Sheet 未按时收起")
    }

    private static func pressReturn(_ window: NSWindow, isRepeat: Bool = false) {
        sendKey(window, code: 36, characters: "\r", isRepeat: isRepeat)
    }

    /// 真实键盘的方向键事件带有 .function 和 .numericPad。
    private static func sendArrow(_ window: NSWindow, right: Bool, modifiers: NSEvent.ModifierFlags) {
        sendKey(
            window, code: right ? 124 : 123, characters: right ? "\u{F703}" : "\u{F702}",
            modifiers: modifiers.union([.function, .numericPad]))
    }

    private static func sendKey(
        _ window: NSWindow, code: UInt16, characters: String, modifiers: NSEvent.ModifierFlags = [],
        isRepeat: Bool = false
    ) {
        let event = NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: modifiers,
            timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil,
            characters: characters, charactersIgnoringModifiers: characters,
            isARepeat: isRepeat, keyCode: code)!
        NSApp.sendEvent(event)
    }

    private static func sleep(_ milliseconds: Int) async {
        try? await Task.sleep(for: .milliseconds(milliseconds))
    }

    private static func expect(_ condition: Bool, _ message: String) {
        guard condition else { fail(message) }
        checks += 1
    }

    private static func fail(_ message: String) -> Never {
        print("FAIL after \(checks) checks: \(message)")
        exit(1)
    }
}

/// 模拟拖拽：只提供 Sheet 用到的信息。
final class FakeDraggingInfo: NSObject, NSDraggingInfo {
    let draggingPasteboard: NSPasteboard
    let draggingDestinationWindow: NSWindow?
    var draggingLocation = NSPoint.zero
    var draggingSourceOperationMask: NSDragOperation = .every
    var draggedImageLocation: NSPoint { draggingLocation }
    var draggedImage: NSImage? { nil }
    var draggingSource: Any? { nil }
    var draggingSequenceNumber: Int { 1 }
    var draggingFormation: NSDraggingFormation = .default
    var animatesToDestination = false
    var numberOfValidItemsForDrop = 1
    var springLoadingHighlight: NSSpringLoadingHighlight { .none }

    init(pasteboard: NSPasteboard, window: NSWindow) {
        draggingPasteboard = pasteboard
        draggingDestinationWindow = window
    }

    /// 移到投放目标的中心。目标的位置是左上角为原点的窗口坐标，拖拽的位置是左下角为原点。
    func move(to frame: CGRect, in view: NSView) {
        draggingLocation = view.convert(NSPoint(x: frame.midX, y: frame.midY), to: nil)
    }

    func slideDraggedImage(to screenPoint: NSPoint) {}
    func resetSpringLoading() {}
    func enumerateDraggingItems(
        options enumOpts: NSDraggingItemEnumerationOptions = [], for view: NSView?, classes classArray: [AnyClass],
        searchOptions: [NSPasteboard.ReadingOptionKey: Any] = [:],
        using block: (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void
    ) {}
}
