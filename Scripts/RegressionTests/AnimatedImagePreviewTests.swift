import AppKit
import Core
import ImageIO
import Storage
import SwiftUI
import UniformTypeIdentifiers

/// SH-20、SH-12：窗口始终留在屏幕外，显隐信号由测试控制，不移动用户的鼠标。
@main
enum AnimatedImagePreviewTests {
    private static var checks = 0

    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.finishLaunching()
        Task { @MainActor in
            do {
                try await run()
                print("PASS: \(checks) animated image preview checks")
                app.terminate(nil)
            } catch {
                fail("动图预览测试失败：\(error)")
            }
        }
        app.run()
    }

    private static func run() async throws {
        let root = URL.temporaryDirectory.appending(path: "wdrop-animation-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let database = try AppDatabase.inMemory()
        let library = Library(
            database: database, store: ContentStore(paths: AppPaths(root: root.appending(path: "store"))))
        let loader = PreviewLoader(library: library)
        func insert(_ representations: [Representation.Content]) throws -> Item {
            try database.insert(Item(zone: .clipboard, kind: .image, title: "Image"), representations: representations)
        }

        let png = Representation.Content(itemIndex: 0, type: UTType.png.identifier, data: sample(.png, count: 1))
        let gif = Representation.Content(itemIndex: 0, type: UTType.gif.identifier, data: sample(.gif))
        var mixed = Item(zone: .clipboard, kind: .image, title: "PNG + GIF")
        mixed.contentHash = ContentFingerprint.hash([png, gif])
        mixed = try database.saveClipboardItem(mixed, representations: [png, gif])
        let still = try insert([png])
        var other = gif
        other.itemIndex = 1
        for item in [
            still, try insert([png, other]),
            try insert([.init(itemIndex: 0, type: UTType.gif.identifier, data: sample(.gif, count: 1))]),
            try insert([.init(itemIndex: 0, type: UTType.tiff.identifier, data: sample(.tiff))]),
        ] {
            let image = await loader.image(for: item)
            expect(image?.mayAnimate == false, "单帧、另一张图片和多页 TIFF 不启动播放")
        }
        let broken = try insert([png, .init(itemIndex: 0, type: UTType.gif.identifier, data: Data([0, 1]))])
        let fallback = await loader.image(for: broken)
        expect(fallback != nil, "损坏的备选格式不影响原缩略图")
        await loader.playAnimation(for: broken, maximumPixelSize: 480) { _ in fail("损坏的动图不能播放") }
        expect(loader.activeAnimationCount == 0, "无有效帧不保留播放器")

        // 红蓝两帧无损 WebP（32×16，分别停留 60 / 130 ms），系统的 ImageIO 仅用于解码 WebP。
        let webP = Data(
            base64Encoded:
                "UklGRooAAABXRUJQVlA4WAoAAAACAAAAHwAADwAAQU5JTQYAAAD/////AABBTk1GKAAAAAAAAAAAAB8AAA8AADwAAAJWUDhMEAAAAC8fwAMAB1CT/kf/AxHR/wBBTk1GLgAAAAAAAAAAAB8AAA8AAIIAAABWUDhMFQAAAC8fwAMAB9AZAklbvO3vf//jiIj+BwA="
        )!
        try await verifyFrames(try insert([.init(itemIndex: 0, type: UTType.webP.identifier, data: webP)]), loader)
        let apng = sample(.png)
        try await verifyFrames(try insert([.init(itemIndex: 0, type: UTType.png.identifier, data: apng)]), loader)
        let url = root.appending(path: "animated.apng")
        try apng.write(to: url)
        try await verifyFrames(try library.addFiles([url], to: .shelf, as: .reference), loader)
        let file = root.appending(path: "animated.gif")
        try gif.data.write(to: file)
        let copy = try library.addFiles([file], to: .library, as: .copy)
        try await verifyFrames(copy, loader)

        // 首次读取只缓存静态封面。模拟重开后命中磁盘缩略图，仍须能播放原动图。
        _ = await loader.image(for: mixed)
        let directory = library.store.paths.thumbnails
        let key = DiskThumbnailCache.key(for: mixed, maximumPixelSize: PreviewLoader.thumbnailPixelSize)!
        await eventually("封面已写入磁盘缓存") {
            DiskThumbnailCache.load(named: key.filename, in: directory) != nil
        }
        let path = directory.appending(path: key.filename)
        let before = try Data(contentsOf: path)
        loader.releaseIdleCaches()
        loader.resumeLoading()
        try await verifyHover(mixed, still: still, loader: loader)
        let after = try Data(contentsOf: path)
        expect(before == after, "播放不改写静态封面")
        let slow = try insert([.init(itemIndex: 0, type: UTType.gif.identifier, data: sample(.gif, firstDelay: 30))])
        try await verifyLongDelay(slow, loader: loader)
        try await verifyLargePreview(copy, still: still, loader: loader)
        loader.releaseIdleCaches()
        expect(loader.thumbnailCacheStatistics.bytes == 0 && loader.largePreviewCacheStatistics.bytes == 0, "闲置释放封面")
    }

    private static func verifyFrames(_ item: Item, _ loader: PreviewLoader) async throws {
        var colors: [Bool] = []
        let player = Task {
            await loader.playAnimation(for: item, maximumPixelSize: 24) { image in
                expect(image.size.width == 24 && image.size.height == 12, "每一帧都遵守尺寸限制")
                colors.append(isBlue(image))
            }
        }
        await eventually("动图应循环播放：\(item.title)") { colors.count >= 3 }
        player.cancel()
        await player.value
        expect(colors.prefix(3).elementsEqual([false, true, false]), "红蓝帧按顺序循环")
        expect(loader.activeAnimationCount == 0, "取消播放退出解码循环")
    }

    private static func verifyLongDelay(_ item: Item, loader: PreviewLoader) async throws {
        loader.beginLargePreview()
        let poster = await loader.image(for: item, maximumPixelSize: 4_096)!
        let view = AnimatedPreviewImageView()
        let window = present(NSHostingView(rootView: Color.clear))
        window.contentView = view
        defer { window.orderOut(nil) }
        let start = loader.animationFrameCount
        view.configure(image: poster.image, item: item, previews: loader, maximumPixelSize: 4_096)
        await eventually("长延时动图已开始播放") { loader.animationFrameCount > start }
        try await Task.sleep(for: .milliseconds(300))
        expect(loader.animationFrameCount == start + 1, "遵守帧延时")
        weak let frame = view.image
        view.isHidden = true
        await eventually("隐藏立即取消长达 30 秒的等待，释放播放帧") {
            loader.activeAnimationCount == 0 && frame == nil && view.image === poster.image
        }
        view.isHidden = false
        await eventually("再次显示时播放") { loader.animationFrameCount >= start + 2 }
        NotificationCenter.default.post(name: NSWindow.willMiniaturizeNotification, object: window)
        await eventually("最小化动画开始时即停播") { loader.activeAnimationCount == 0 && view.image === poster.image }
        NotificationCenter.default.post(name: NSWindow.didDeminiaturizeNotification, object: window)
        await eventually("取消最小化可恢复播放") { loader.animationFrameCount >= start + 3 }
        view.resetPlayback()
        await eventually("拆除播放视图立即取消长延时任务") { loader.activeAnimationCount == 0 && view.image == nil }
        loader.releaseLargePreviews()
    }

    private static func verifyHover(_ item: Item, still: Item, loader: PreviewLoader) async throws {
        func content(_ target: Item, hovering: Bool) -> ItemPreview {
            ItemPreview(item: target, previews: loader, isHovering: hovering)
        }
        let poster = await loader.image(for: item)!
        expect(poster.mayAnimate, "静态 PNG 后的 GIF 可用")
        let host = NSHostingView(rootView: content(item, hovering: false))
        let window = present(host)
        defer { window.orderOut(nil) }
        let starts = loader.animationStartCount
        let bytes = loader.thumbnailCacheStatistics.bytes
        func player() -> AnimatedPreviewImageView? { find(in: host) }
        expect(player() == nil, "未悬停不创建播放视图")
        host.rootView = content(item, hovering: true)
        try await Task.sleep(for: .milliseconds(150))
        expect(player() == nil, "快速划过不创建播放视图")
        host.rootView = content(item, hovering: false)
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(100))
        let start = ContinuousClock.now
        host.rootView = content(item, hovering: true)
        await eventually("重新悬停显示动图") { player()?.image.map(isBlue) == true }
        expect(ContinuousClock.now - start >= .seconds(1), "连续悬停满 1 秒才播放")
        expect(loader.animationStartCount == starts + 1, "快速划过不打开动图源")
        expect(loader.thumbnailCacheStatistics.bytes == bytes, "播放帧不挤占缩略图缓存")
        weak let lastFrame = player()?.image
        host.rootView = content(item, hovering: false)
        await eventually("移开时取消播放并释放帧") {
            player() == nil && loader.activeAnimationCount == 0 && lastFrame == nil
        }
        let frames = loader.animationFrameCount
        host.rootView = content(still, hovering: true)
        try await Task.sleep(for: .milliseconds(1_150))
        expect(player() == nil && loader.animationStartCount == starts + 1, "悬停静图不启动播放任务")
        expect(loader.animationFrameCount == frames, "移开后没有后台换帧")
        let cached = await loader.image(for: item)
        expect(cached?.image === poster.image, "恢复原缩略图")
    }

    private static func verifyLargePreview(_ item: Item, still: Item, loader: PreviewLoader) async throws {
        loader.beginLargePreview()
        let state = QuickLookController.State()
        state.isPresented = true
        state.item = item
        let host = NSHostingView(rootView: QuickLookView(state: state, previews: loader, onOpen: { _ in }))
        let window = present(host)
        defer { window.orderOut(nil) }
        func canvas() -> ImagePreviewCanvas? { find(in: host) }
        await eventually("查看窗口无需悬停即播放") {
            canvas()?.scrollView.imageView.image.map(isBlue) == true
        }
        let scroll = canvas()!.scrollView
        scroll.zoom(by: 2)
        let zoom = scroll.magnification
        let start = loader.animationFrameCount
        await eventually("缩放后继续播放") { loader.animationFrameCount >= start + 3 }
        expect(!scroll.fitsWindow && scroll.magnification == zoom, "换帧不重置缩放")
        weak let old = scroll.imageView.image
        window.setVisibleForPlayback(false)
        await eventually("被遮挡时取消解码并释放帧") { loader.activeAnimationCount == 0 && old == nil }
        let paused = loader.animationFrameCount
        try await Task.sleep(for: .milliseconds(400))
        expect(loader.animationFrameCount == paused, "遮挡期间没有换帧")
        window.setVisibleForPlayback(true)
        await eventually("恢复可见时重新播放") { loader.animationFrameCount >= paused + 2 }
        expect(scroll.magnification == zoom, "恢复可见仍保留缩放")
        state.item = still
        await eventually("切换为静图，旧动图停止") { loader.activeAnimationCount == 0 && canvas() != nil }
        state.item = item
        await eventually("重新查看同一张动图") { loader.activeAnimationCount == 1 }
        state.isPresented = false
        window.contentView = nil
        loader.releaseLargePreviews()
        await eventually("关闭后没有解码任务或大图缓存") {
            loader.activeAnimationCount == 0 && loader.largePreviewCacheStatistics.bytes == 0
        }
    }

    private class TestWindow: NSWindow {
        private var visibleForPlayback = true
        override var occlusionState: NSWindow.OcclusionState { visibleForPlayback ? [.visible] : [] }

        func setVisibleForPlayback(_ visible: Bool) {
            visibleForPlayback = visible
            NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: self)
        }
    }

    private static func present<Content: View>(_ host: NSHostingView<Content>) -> TestWindow {
        host.sizingOptions = []
        let frame = NSRect(x: -20_000, y: -20_000, width: 720, height: 520)
        let window = TestWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = host
        window.setFrameOrigin(frame.origin)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        return window
    }

    private static func find<T: NSView>(in view: NSView) -> T? {
        if let match = view as? T { return match }
        for subview in view.subviews {
            if let match: T = find(in: subview) { return match }
        }
        return nil
    }

    private static func sample(_ type: UTType, count: Int = 2, firstDelay: Double = 0.06) -> Data {
        let data = NSMutableData()
        let output = CGImageDestinationCreateWithData(data, type.identifier as CFString, count, nil)!
        let context = CGContext(
            data: nil, width: 64, height: 32, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        for index in 0..<count {
            let color = index == 0 ? NSColor.red : NSColor.blue
            context.setFillColor(color.cgColor)
            context.fill(CGRect(x: 0, y: 0, width: 64, height: 32))
            let delay = index == 0 ? firstDelay : 0.13
            let properties: [CFString: Any] =
                type == .gif
                ? [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: delay]]
                : [kCGImagePropertyPNGDictionary: [kCGImagePropertyAPNGDelayTime: delay]]
            CGImageDestinationAddImage(output, context.makeImage()!, properties as CFDictionary)
        }
        expect(CGImageDestinationFinalize(output), "合成图片")
        return data as Data
    }

    private static func isBlue(_ image: NSImage) -> Bool {
        let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil)!
        let color = NSBitmapImageRep(cgImage: cg).colorAt(x: 3, y: 3)!.usingColorSpace(.sRGB)!
        return color.blueComponent > color.redComponent
    }

    private static func eventually(_ message: String, _ condition: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() {
            guard ContinuousClock.now < deadline else { fail(message) }
            try? await Task.sleep(for: .milliseconds(15))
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
