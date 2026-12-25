import AppKit
import Core
import ImageIO
import Storage
import SwiftUI
import UniformTypeIdentifiers
import VisionKit

/// SH-12、D-111：在查看窗口的图片上选择文字。窗口始终在屏幕外，进程不能成为前台；鼠标事件直接发给窗口，
/// 不移动用户的鼠标；复制写到专用剪贴板，不读写系统剪贴板。
@main
enum ImageTextSelectionTests {
    private static var checks = 0
    private static let imageSize = CGSize(width: 1_600, height: 1_000)
    /// 图片坐标（原点在左下角）：文字行内的起点、终点，以及没有文字的位置。
    private static let textStart = NSPoint(x: 205, y: 728)
    private static let textEnd = NSPoint(x: 480, y: 728)
    private static let blank = NSPoint(x: 300, y: 850)

    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        app.finishLaunching()
        Task { @MainActor in
            do {
                verifyMenu()
                try await verifyPanning()
                if ImageAnalyzer.isSupported {
                    try await verifySelection()
                    try await verifyPreviewWindow()
                    try await verifyMemory()
                    print("PASS: \(checks) image text selection checks")
                } else {
                    // 没有实况文本的机器（部分虚拟机）上只确认图片照常显示、不出现选择层。
                    try await verifyUnsupported()
                    print("SKIP: Live Text is not supported here; selection was not exercised")
                    print("PASS: \(checks) image text selection checks")
                }
                exit(0)
            } catch {
                fail("图片文字选择测试失败：\(error)")
            }
        }
        app.run()
    }

    /// SH-12：只在图片超出窗口的方向上拖动，到边缘为止。
    private static func verifyPanning() async throws {
        let canvas = ImagePreviewCanvas(image: NSImage(cgImage: picture(nil), size: .zero))
        let scroll = canvas.scrollView
        let window = present(canvas)
        defer { window.orderOut(nil) }
        func bounds() -> NSRect { scroll.contentView.bounds }
        func near(_ a: CGFloat, _ b: CGFloat) -> Bool { abs(a - b) < 1 }
        /// 从窗口中间按下，按窗口坐标移动，可以远远超出窗口。
        func pan(_ steps: [NSSize]) {
            var point = NSPoint(x: 360, y: 260)
            window.sendEvent(event(.leftMouseDown, at: point, in: window))
            for step in steps {
                point.x += step.width
                point.y += step.height
                window.sendEvent(event(.leftMouseDragged, at: point, in: window))
            }
            window.sendEvent(event(.leftMouseUp, at: point, in: window))
        }
        let far: CGFloat = 20_000

        scroll.zoomToFit()
        let fitted = bounds()
        expect(!scroll.canPan, "适合窗口时没有可以拖动的部分")
        for step in [NSSize(width: far, height: far), NSSize(width: -50, height: 30)] {
            pan([step])
            expect(near(bounds().minX, fitted.minX) && near(bounds().minY, fitted.minY), "适合窗口时拖不动")
        }

        scroll.zoom(by: 1 / scroll.magnification)
        expect(scroll.canPan, "放大后可以拖动")
        let start = bounds().origin
        pan([NSSize(width: 40, height: 25)])
        expect(near(bounds().minX, start.x - 40) && near(bounds().minY, start.y - 25), "边界之内跟着鼠标移动")
        pan([NSSize(width: far, height: far)])
        expect(near(bounds().minX, 0) && near(bounds().minY, 0), "向右上拖，停在图片的左下边缘")
        pan([NSSize(width: -far, height: -far)])
        expect(
            near(bounds().maxX, imageSize.width) && near(bounds().maxY, imageSize.height), "向左下拖，停在图片的右上边缘")
        pan([NSSize(width: -500, height: 0), NSSize(width: 30, height: 0)])
        expect(near(bounds().maxX, imageSize.width - 30), "拖过边缘后往回拖，图片立即跟着动")

        // 停在边缘时缩小、调整窗口，也不会露出边缘以外的空白。
        pan([NSSize(width: -far, height: -far)])
        scroll.zoom(by: 0.8)
        expect(
            bounds().maxX <= imageSize.width + 1 && bounds().maxY <= imageSize.height + 1 && bounds().minX >= -1,
            "在边缘缩小后仍在边界之内")
        window.setContentSize(NSSize(width: 900, height: 640))
        canvas.layoutSubtreeIfNeeded()
        pan([NSSize(width: -1, height: -1)])
        expect(bounds().maxX <= imageSize.width + 1 && bounds().maxY <= imageSize.height + 1, "调整窗口后仍在边界之内")

        // 长图：宽度放得下，只能上下拖。
        window.setContentSize(NSSize(width: 720, height: 520))
        canvas.setImage(NSImage(size: NSSize(width: 300, height: 4_000)))
        canvas.layoutSubtreeIfNeeded()
        scroll.zoom(by: 1 / scroll.magnification)
        let center = bounds().midX
        pan([NSSize(width: 300, height: far)])
        expect(near(bounds().midX, center) && near(center, 150), "放得下的方向始终居中")
        expect(near(bounds().minY, 0), "超出的方向可以拖到边缘")
    }

    /// 真实的画布：选择、复制、平移、缩放、开关、换图和释放。
    private static func verifySelection() async throws {
        let canvas = ImagePreviewCanvas(image: NSImage(cgImage: picture("Hello selectable world"), size: .zero))
        let scroll = canvas.scrollView
        let selection = scroll.imageView.textSelection
        let window = present(canvas)
        defer { window.orderOut(nil) }
        let controls = canvas.subviews.last!
        let width = controls.fittingSize.width
        selection.recognize(scroll.imageView.poster!)
        await eventually("识别到文字后出现选择层") { selection.overlay != nil }
        let overlay = selection.overlay!
        await eventually("识别到文字后胶囊中出现按钮") { controls.fittingSize.width > width }
        expect(overlay.text.contains("Hello selectable world"), "识别出图片中的文字")
        expect(overlay.preferredInteractionTypes == .textSelection, "只开启文字选择")

        for magnification in [scroll.magnification, 1, 2] {
            show(scroll, at: magnification)
            try await Task.sleep(for: .milliseconds(300))
            expect(selection.hasText(atWindowPoint: location(textStart, scroll)), "\(magnification) 倍下能找到文字")
            expect(!selection.hasText(atWindowPoint: location(blank, scroll)), "\(magnification) 倍下空白处没有文字")
            try await drag(from: textStart, to: textEnd, in: scroll)
            expect(overlay.selectedText.hasPrefix("Hello sel"), "\(magnification) 倍下拖动选中文字")
            expect(!overlay.selectedText.contains("world"), "\(magnification) 倍下只选中拖过的部分")
        }

        // 复制：和 ⌘C 用同一份选中内容，写到专用剪贴板。
        let responder = window.firstResponder as? NSView
        expect(responder?.isDescendant(of: overlay) == true, "选择后焦点在选择层上")
        expect(responder?.responds(to: #selector(NSText.copy(_:))) == true, "选择层响应「复制」")
        expect(responder?.responds(to: #selector(NSResponder.selectAll(_:))) == true, "选择层响应「全选」")
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        let requestor = responder as? NSServicesMenuRequestor
        expect(requestor?.writeSelection?(to: pasteboard, types: [.string]) == true, "可以写出选中的文字")
        expect(pasteboard.string(forType: .string) == overlay.selectedText, "写出的就是选中的文字")

        // 选择后缩放快捷键仍然有效。
        let zoom = scroll.magnification
        responder?.keyDown(with: key("-", code: 27))
        expect(scroll.magnification < zoom, "选择后 ⌘- 仍可缩小")

        // 空白处：取消选择，照常平移和双击缩放。
        show(scroll, at: 2)
        try await drag(from: textStart, to: textEnd, in: scroll)
        expect(overlay.hasActiveTextSelection, "平移前有选中的文字")
        var origin = scroll.contentView.bounds.origin
        try await drag(from: blank, to: NSPoint(x: blank.x + 60, y: blank.y - 20), in: scroll)
        expect(scroll.contentView.bounds.origin != origin, "有选中的文字时，从空白处拖动仍平移图片")
        expect(!overlay.hasActiveTextSelection, "点空白处取消选择")
        show(scroll, at: 2)
        try await click(blank, count: 2, in: scroll)
        expect(scroll.fitsWindow, "双击空白处恢复适合窗口")

        // 光标：文字上是文字光标，空白处恢复手形，移到胶囊上是箭头。
        show(scroll, at: 1)
        selection.mouseMoved(event(.mouseMoved, at: location(textStart, scroll), in: window))
        expect(NSCursor.current === NSCursor.iBeam, "文字上显示文字光标")
        selection.mouseMoved(event(.mouseMoved, at: location(blank, scroll), in: window))
        expect(NSCursor.current === NSCursor.openHand, "移开文字后恢复手形")
        let button = controls.convert(NSPoint(x: controls.bounds.midX, y: controls.bounds.midY), to: nil)
        selection.mouseMoved(event(.mouseMoved, at: button, in: window))
        expect(NSCursor.current === NSCursor.arrow, "移到胶囊上显示箭头")

        scroll.zoomToFit()
        selection.mouseMoved(event(.mouseMoved, at: location(blank, scroll), in: window))
        expect(NSCursor.current === NSCursor.arrow, "图片完整显示时不能拖动，空白处显示箭头")

        // 关掉「选择文本」：整张图片恢复拖动平移，焦点回到图片。
        show(scroll, at: 2)
        try await drag(from: textStart, to: textEnd, in: scroll)
        canvas.toggleTextSelection()
        expect(overlay.isHidden && !overlay.hasActiveTextSelection, "关闭后隐藏选择层并取消选择")
        expect(window.firstResponder === scroll, "关闭后焦点回到图片，快捷键继续有效")
        let magnification = scroll.magnification
        window.firstResponder?.keyDown(with: key("=", code: 24))
        expect(scroll.magnification > magnification, "关闭后 ⌘+ 仍可放大")
        origin = scroll.contentView.bounds.origin
        try await drag(from: textStart, to: textEnd, in: scroll)
        expect(scroll.contentView.bounds.origin != origin, "关闭后在文字上拖动是平移")
        expect(!overlay.hasActiveTextSelection, "关闭后不会选中文字")
        canvas.toggleTextSelection()
        show(scroll, at: 1)
        try await drag(from: textStart, to: textEnd, in: scroll)
        expect(overlay.hasActiveTextSelection, "重新打开后不用再识别就能选择")

        // 换图：旧文字立即失效；没有文字的图片不出现选择层和按钮。
        let empty = NSImage(cgImage: picture(nil), size: .zero)
        canvas.setImage(empty)
        expect(selection.overlay == nil && overlay.superview == nil, "换图立即移除上一张的选择层")
        expect(window.firstResponder === scroll, "换图后焦点回到图片")
        selection.recognize(empty)
        try await Task.sleep(for: .seconds(1.5))
        expect(selection.overlay == nil, "没有文字的图片不出现选择层")
        await eventually("没有文字时隐藏按钮") { controls.fittingSize.width == width }

        // 透明底的图片：黑字和白字都能识别。
        for color in [NSColor.black, .white] {
            let clear = NSImage(cgImage: picture("Transparent text", background: nil, color: color), size: .zero)
            canvas.setImage(clear)
            selection.recognize(clear)
            await eventually("识别透明底上的文字") { selection.overlay?.text.contains("Transparent") == true }
        }

        // 识别途中换图：晚到的结果不能盖到新图片上。
        let late = NSImage(cgImage: picture("Late result"), size: .zero)
        canvas.setImage(late)
        selection.recognize(late)
        try await Task.sleep(for: .milliseconds(210))
        canvas.setImage(empty)
        try await Task.sleep(for: .seconds(1.5))
        expect(selection.overlay == nil, "换图后丢弃晚到的识别结果")
    }

    /// 真实的查看内容：静态图识别，动图不识别，关闭后释放。
    private static func verifyPreviewWindow() async throws {
        let root = URL.temporaryDirectory.appending(path: "wdrop-image-text-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let database = try AppDatabase.inMemory()
        let loader = PreviewLoader(
            library: Library(database: database, store: ContentStore(paths: AppPaths(root: root))))
        func insert(_ formats: [(UTType, Data)]) throws -> Item {
            try database.insert(
                Item(zone: .clipboard, kind: .image, title: "Image"),
                representations: formats.map { .init(itemIndex: 0, type: $0.0.identifier, data: $0.1) })
        }
        let text = picture("Hello selectable world")
        let still = try insert([(.png, encode([text], as: .png))])
        // 浏览器复制的图片同时有 TIFF 和 PNG，加载时会先标为可能是动图。
        let alternatives = try insert([(.tiff, encode([text], as: .tiff)), (.png, encode([text], as: .png))])
        let animated = try insert([(.gif, encode([text, picture("Second frame")], as: .gif))])

        loader.beginLargePreview()
        let mayAnimate = await loader.image(for: alternatives, maximumPixelSize: 4_096)?.mayAnimate
        expect(mayAnimate == true, "多种格式的静态图先标为可能是动图")
        let state = QuickLookController.State()
        state.isPresented = true
        state.item = still
        // 和真实窗口一样，关闭时整个宿主视图一起释放。
        var host: NSHostingView? = NSHostingView(
            rootView: QuickLookView(state: state, previews: loader, onOpen: { _ in }))
        host?.sizingOptions = []
        let window = present(host!)
        defer { window.orderOut(nil) }
        func canvas() -> ImagePreviewCanvas? { host.flatMap { find(in: $0) } }
        func overlay() -> ImageAnalysisOverlayView? { canvas()?.scrollView.imageView.textSelection.overlay }

        await eventually("打开静态图片自动识别") { overlay()?.text.contains("Hello") == true }
        weak let first = canvas()
        let shared = overlay()
        state.item = alternatives
        await eventually("确认是静态图后照常识别") {
            canvas() !== first && overlay()?.text.contains("Hello") == true
        }
        await eventually("切换条目后释放上一张的画布") { first == nil }
        expect(overlay() === shared, "切换图片沿用同一个选择层")
        state.item = animated
        await eventually("动图开始播放") { loader.activeAnimationCount == 1 }
        try await Task.sleep(for: .seconds(1.5))
        expect(canvas() != nil && overlay() == nil, "动图不识别文字")

        state.item = still
        await eventually("切回静态图重新识别") { overlay() != nil }
        weak let oldCanvas = canvas()
        weak let oldImage = canvas()?.scrollView.imageView.image
        state.isPresented = false
        state.item = nil
        window.contentView = nil
        host = nil
        loader.releaseLargePreviews()
        await eventually("关闭后释放画布和图片") { oldCanvas == nil && oldImage == nil }
        expect(
            shared?.superview == nil && shared?.analysis == nil && shared?.delegate == nil, "留用的选择层不带上一张图片的内容")
    }

    /// D-95、D-111：反复打开大图，占用不随看过的图片增加；快速翻图时识别不堆积。
    private static func verifyMemory() async throws {
        let size = CGSize(width: 2_645, height: 2_645)
        for text in [nil, "Hello selectable world"] {
            var closed: [Double] = []
            for index in 0..<10 {
                let finished = ImageTextSelection.finishedRecognitionCount
                await open(picture(text.map { "\($0) \(index)" }, size: size)) { selection in
                    await eventually("大图完成识别") { ImageTextSelection.finishedRecognitionCount > finished }
                    expect((selection.overlay != nil) == (text != nil), "有文字时才出现选择层")
                }
                closed.append(residentMiB())
            }
            // 前三次包含系统识别框架的加载。一张图解码后约 27 MiB，之后七次合计也不能多出一张。
            let settled = closed.dropFirst(3)
            print("Recognition RSS MiB: \(closed.map { String(format: "%.0f", $0) }.joined(separator: ", "))")
            expect(settled.max()! - settled.first! < 27, "反复识别大图不增加占用")
        }

        let finished = ImageTextSelection.finishedRecognitionCount
        for index in 0..<6 {
            await open(picture("Quick switch \(index)", size: size)) { _ in
                try? await Task.sleep(for: .milliseconds(230))
            }
        }
        await eventually("途中关闭的识别都已结束") { ImageTextSelection.activeRecognitionCount == 0 }
        expect(ImageTextSelection.finishedRecognitionCount > finished, "快速翻图时启动过识别")
        expect(ImageTextSelection.peakRecognitionCount == 1, "同时只运行一个识别")
    }

    /// 打开一张图片，执行检查后关闭，等画布和图片释放。
    private static func open(_ image: CGImage, _ body: (ImageTextSelection) async -> Void) async {
        weak var oldCanvas: ImagePreviewCanvas?
        do {
            let canvas = ImagePreviewCanvas(image: NSImage(cgImage: image, size: .zero))
            oldCanvas = canvas
            let window = present(canvas)
            let selection = canvas.scrollView.imageView.textSelection
            selection.recognize(canvas.scrollView.imageView.poster!)
            await body(selection)
            selection.reset()
            window.contentView = nil
            window.close()
        }
        await eventually("关闭后释放画布") { oldCanvas == nil }
        try? await Task.sleep(for: .milliseconds(100))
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

    private static func verifyUnsupported() async throws {
        let canvas = ImagePreviewCanvas(image: NSImage(cgImage: picture("Hello"), size: .zero))
        let selection = canvas.scrollView.imageView.textSelection
        selection.recognize(canvas.scrollView.imageView.poster!)
        try await Task.sleep(for: .milliseconds(500))
        expect(selection.overlay == nil && canvas.scrollView.imageView.image != nil, "不支持时照常显示图片")
    }

    /// 只检查菜单内容，不弹出菜单。
    private static func verifyMenu() {
        let menu = NSMenu()
        for (title, tag) in [
            ("Copy Text", 0), ("-", 0), ("Copy Image", ImageAnalysisOverlayView.MenuTag.copyImage),
            ("Share Image", ImageAnalysisOverlayView.MenuTag.shareImage),
        ] {
            let item = title == "-" ? NSMenuItem.separator() : NSMenuItem(title: title, action: nil, keyEquivalent: "")
            item.tag = tag
            menu.addItem(item)
        }
        let selection = ImageTextSelection(imageView: PannablePreviewImageView())
        let click = NSEvent.mouseEvent(
            with: .rightMouseDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil,
            eventNumber: 0, clickCount: 1, pressure: 1)!
        let updated = selection.overlayView(ImageAnalysisOverlayView(), updatedMenuFor: menu, for: click, at: .zero)
        expect(updated.items.map(\.title) == ["Copy Text"], "右键菜单去掉复制预览图的命令和多余的分隔线")
    }

    // MARK: - 工具

    /// 屏幕外的窗口会被系统视为不可见，不会检查是不是动图。
    private final class VisibleWindow: NSWindow {
        override var occlusionState: NSWindow.OcclusionState { [.visible] }
    }

    private static func present(_ view: NSView) -> NSWindow {
        let frame = NSRect(x: -20_000, y: -20_000, width: 720, height: 520)
        let window = VisibleWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        window.setFrameOrigin(frame.origin)
        window.orderBack(nil)
        view.layoutSubtreeIfNeeded()
        return window
    }

    /// 缩放到指定比例，并让测试用的文字和空白处都在可见范围内。
    private static func show(_ scroll: ImagePreviewScrollView, at magnification: CGFloat) {
        scroll.zoom(by: magnification / scroll.magnification)
        let visible = scroll.contentView.bounds.size
        scroll.contentView.scroll(to: NSPoint(x: 340 - visible.width / 2, y: 780 - visible.height / 2))
        scroll.reflectScrolledClipView(scroll.contentView)
    }

    private static func location(_ point: NSPoint, _ scroll: ImagePreviewScrollView) -> NSPoint {
        scroll.imageView.convert(point, to: nil)
    }

    private static func event(
        _ type: NSEvent.EventType, at location: NSPoint, in window: NSWindow, count: Int = 1
    ) -> NSEvent {
        NSEvent.mouseEvent(
            with: type, location: location, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: count, pressure: 1)!
    }

    private static func key(_ character: String, code: UInt16) -> NSEvent {
        NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0, windowNumber: 0, context: nil,
            characters: character, charactersIgnoringModifiers: character, isARepeat: false, keyCode: code)!
    }

    /// 位置先换算成窗口坐标再发送：平移会移动图片，边拖边换算得到的就不是鼠标的移动了。
    private static func drag(from start: NSPoint, to end: NSPoint, in scroll: ImagePreviewScrollView) async throws {
        let window = scroll.window!
        let from = location(start, scroll)
        // 从已选中的文字上按下是拖走这段文字（系统的标准行为），不是重新选择。
        if start == textStart { scroll.imageView.textSelection.clearSelection() }
        let to = location(end, scroll)
        window.sendEvent(event(.leftMouseDown, at: from, in: window))
        for step in 1...8 {
            let progress = CGFloat(step) / 8
            let point = NSPoint(x: from.x + (to.x - from.x) * progress, y: from.y + (to.y - from.y) * progress)
            window.sendEvent(event(.leftMouseDragged, at: point, in: window))
            try await Task.sleep(for: .milliseconds(20))
        }
        window.sendEvent(event(.leftMouseUp, at: to, in: window))
        try await Task.sleep(for: .milliseconds(150))
    }

    private static func click(_ point: NSPoint, count: Int, in scroll: ImagePreviewScrollView) async throws {
        let window = scroll.window!
        let location = location(point, scroll)
        for index in 1...count {
            window.sendEvent(event(.leftMouseDown, at: location, in: window, count: index))
            window.sendEvent(event(.leftMouseUp, at: location, in: window, count: index))
            try await Task.sleep(for: .milliseconds(30))
        }
    }

    private static func picture(
        _ text: String?, size: CGSize = imageSize, background: NSColor? = .white, color: NSColor = .black
    ) -> CGImage {
        let context = CGContext(
            data: nil, width: Int(size.width), height: Int(size.height), bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        if let background {
            context.setFillColor(background.cgColor)
            context.fill(CGRect(origin: .zero, size: size))
        }
        if let text {
            NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
            (text as NSString).draw(
                at: NSPoint(x: 200, y: 700),
                withAttributes: [.font: NSFont.systemFont(ofSize: 48), .foregroundColor: color])
            NSGraphicsContext.current = nil
        }
        return context.makeImage()!
    }

    private static func encode(_ frames: [CGImage], as type: UTType) -> Data {
        let data = NSMutableData()
        let output = CGImageDestinationCreateWithData(data, type.identifier as CFString, frames.count, nil)!
        let delay = [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: 0.1]] as CFDictionary
        for frame in frames { CGImageDestinationAddImage(output, frame, type == .gif ? delay : nil) }
        expect(CGImageDestinationFinalize(output), "合成图片")
        return data as Data
    }

    private static func find<T: NSView>(in view: NSView) -> T? {
        if let match = view as? T { return match }
        for subview in view.subviews {
            if let match: T = find(in: subview) { return match }
        }
        return nil
    }

    private static func eventually(_ message: String, _ condition: () -> Bool) async {
        // 第一次识别要加载系统模型，CI 上可能较慢。
        let deadline = ContinuousClock.now + .seconds(30)
        while !condition() {
            guard ContinuousClock.now < deadline else { fail(message) }
            try? await Task.sleep(for: .milliseconds(20))
        }
        checks += 1
    }

    private static func expect(_ condition: Bool, _ message: String) {
        if !condition { fail(message) }
        checks += 1
    }

    private static func fail(_ message: String) -> Never {
        print("FAIL: \(message)")
        exit(1)
    }
}
