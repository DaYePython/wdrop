import AppKit
import Core
import Darwin
import GRDB
import ImageIO
import Storage
import UniformTypeIdentifiers

/// D-95：真实解码 4096 × 4096 合成 PNG，验证缓存字节预算、复用、关闭及晚到结果。
/// 独立内存数据库；不读取剪贴板，不启动 App，也不访问正式版数据。
@main
enum PreviewMemoryBudgetTests {
    private static var checks = 0
    private static let mib = 1_024 * 1_024

    static func main() async throws {
        let fixture = try Fixture()
        if CommandLine.arguments.contains("--scheduling-only") {
            try await previewScheduling(fixture)
            print("PASS: \(checks) preview scheduling checks")
            return
        }
        if CommandLine.arguments.contains("--resident-only") {
            await residentMemoryStaysBounded(fixture)
            print("PASS: \(checks) process memory checks")
            return
        }
        if CommandLine.arguments.contains("--zoom-only") {
            await zoomPreviewBudget(fixture)
            try await highBitDepthPreviewBudget(fixture)
            print("PASS: \(checks) zoom preview memory budget checks")
            return
        }
        if !CommandLine.arguments.contains("--reopen-only") {
            await residentMemoryStaysBounded(fixture)
            try await fillAndCloseRepeatedly(fixture)
            try await lateResultsStayDiscarded(fixture)
            try await cancelledResultsStayDiscarded(fixture)
            await zoomPreviewBudget(fixture)
            try await highBitDepthPreviewBudget(fixture)
            try await imageFormatsAndOrientation(fixture)
            try await fileThumbnailFallback(fixture)
            try await previewScheduling(fixture)
        }
        await reopenSameImage(fixture)
        try await diskThumbnailCacheReconciliationAndRace(fixture)
        print("PASS: \(checks) preview memory budget checks")
    }

    private final class Fixture {
        let root = URL.temporaryDirectory.appending(path: "wdrop-preview-budget-\(UUID())")
        let database: AppDatabase
        let library: Library
        let items: [Item]

        init() throws {
            database = try AppDatabase.inMemory()
            library = Library(database: database, store: ContentStore(paths: AppPaths(root: root)))
            let data = autoreleasepool { Self.png() }
            var items: [Item] = []
            for index in 0..<96 {
                let item = Item(zone: .clipboard, kind: .image, title: "Generated image \(index)")
                items.append(
                    try database.saveClipboardItem(
                        item, representations: [.init(itemIndex: 0, type: "public.png", data: data)]))
            }
            self.items = items
            print("Fixture: 96 × 4096×4096 RGBA8 PNG, encoded bytes/image=\(data.count)")
        }

        isolated deinit { try? FileManager.default.removeItem(at: root) }

        private static func png() -> Data {
            let side = 4_096
            let bitmap = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 8, samplesPerPixel: 4,
                hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            let bytes = bitmap.bitmapData!
            for y in 0..<side {
                for x in 0..<side {
                    let offset = y * bitmap.bytesPerRow + x * 4
                    bytes[offset] = UInt8(truncatingIfNeeded: x)
                    bytes[offset + 1] = UInt8(truncatingIfNeeded: y)
                    bytes[offset + 2] = UInt8(truncatingIfNeeded: x ^ y)
                    bytes[offset + 3] = 255
                }
            }
            return bitmap.representation(using: .png, properties: [:])!
        }
    }

    private final class WeakImage {
        weak var value: NSImage?
        init(_ value: NSImage?) { self.value = value }
    }

    /// SH-12：卡片批量加载不能挡住独立大预览，取消整批调用方后，新卡片也不能继续排在旧批次后。
    private static func previewScheduling(_ fixture: Fixture) async throws {
        let previewItem = fixture.items[24]
        let warmup = PreviewLoader(library: fixture.library)
        var idleLarge: [Double] = []
        var idleSmall: [Double] = []
        for _ in 0..<3 {
            warmup.resumeLoading()
            let smallStart = ContinuousClock.now
            _ = await warmup.image(for: previewItem)
            idleSmall.append(milliseconds(since: smallStart))
            warmup.beginLargePreview()
            let largeStart = ContinuousClock.now
            _ = await warmup.image(for: previewItem, maximumPixelSize: 4_096)
            idleLarge.append(milliseconds(since: largeStart))
            warmup.releaseIdleCaches()
        }
        let largeAllowance = max(300, idleLarge.sorted()[1] * 6)
        let smallAllowance = max(300, idleSmall.sorted()[1] * 4)
        var closedMemory: [Double] = []
        for cancel in [false, true] {
            var waits: [Double] = []
            var replacementWaits: [Double] = []
            for _ in 0..<3 {
                let cards = PreviewLoader(library: fixture.library)
                let preview = PreviewLoader(library: fixture.library)
                var finished = 0
                var loaded = 0
                let tasks = fixture.items.prefix(24).map { item in
                    Task(priority: .userInitiated) {
                        let result = await cards.image(for: item)
                        if result != nil { loaded += 1 }
                        finished += 1
                    }
                }
                try await Task.sleep(for: .milliseconds(20))
                expect(cards.activeImageLoadCount > 0, "24 张 4K 图片已形成卡片请求积压")
                let loadedBeforeCancellation = loaded
                if cancel {
                    for task in tasks { task.cancel() }
                    for _ in 0..<100 where cards.activeImageLoadCount > 0 {
                        try await Task.sleep(for: .milliseconds(5))
                    }
                    expect(cards.activeImageLoadCount == 0, "最后一个调用方取消后及时移除共享加载记录")
                }
                preview.beginLargePreview()
                let start = ContinuousClock.now
                var large = await preview.image(for: previewItem, maximumPixelSize: 4_096)
                let elapsed = milliseconds(since: start)
                waits.append(elapsed)
                expect(large != nil, "拥堵时独立加载器的大预览成功")
                expect(elapsed < largeAllowance, "大预览等待不能随 24 张卡片的总解码时间增加")
                if !cancel {
                    expect(finished < 24, "大预览在卡片批次结束前已经可用")
                } else {
                    let replacementStart = ContinuousClock.now
                    let replacement = await cards.image(for: previewItem)
                    let replacementElapsed = milliseconds(since: replacementStart)
                    replacementWaits.append(replacementElapsed)
                    expect(replacement != nil, "取消旧卡片批次后仍能加载新卡片")
                    expect(replacementElapsed < smallAllowance, "新卡片不必等待取消的旧批次继续解码")
                }
                for task in tasks { await task.value }
                if cancel { expect(loaded == loadedBeforeCancellation, "取消批次的迟到结果不再被调用方接纳") }
                expect(cards.activeImageLoadCount == 0, "整批完成后没有残留共享加载")
                large = nil
                cards.releaseIdleCaches()
                preview.releaseIdleCaches()
                try await Task.sleep(for: .milliseconds(50))
                closedMemory.append(residentMiB())
            }
            printTimings(cancel ? "cancelled batch large preview" : "busy batch large preview", waits)
            if cancel { printTimings("replacement thumbnail after cancellation", replacementWaits) }
        }
        let settled = Array(closedMemory.dropFirst(1))
        expect(settled.max()! - settled.first! < 32, "两路解码在多轮拥堵和取消后没有持续积累进程占用")
        print("Batch close RSS MiB: \(closedMemory.map { String(format: "%.1f", $0) }.joined(separator: ", "))")
    }

    /// SH-12、D-95：显式读取 RSS，防止系统解码缓存的增长被“缓存归零”和 NSImage 弱引用掩盖。
    private static func residentMemoryStaysBounded(_ fixture: Fixture) async {
        for pixelSize in [2_048, 4_096] {
            let loader = PreviewLoader(library: fixture.library)
            var samples: [Double] = []
            for _ in 0..<12 {
                loader.beginLargePreview()
                var result = await loader.image(for: fixture.items[0], maximumPixelSize: pixelSize)
                expect(result != nil, "重复解码真实 4K 图片成功")
                weak let image = result?.image
                result = nil
                loader.releaseLargePreviews()
                try? await Task.sleep(for: .milliseconds(50))
                expect(image == nil && loader.largePreviewCacheStatistics.bytes == 0, "每轮关闭释放当前图片及缓存")
                let resident = residentMiB()
                expect(resident > 0, "可读取当前测试进程的 RSS")
                samples.append(resident)
            }
            let settled = Array(samples.dropFirst(2))
            expect(settled.max()! - settled.first! < 24, "预热后反复解码和关闭不持续增加一份位图占用")
            print(
                "\(pixelSize) px close RSS MiB: \(samples.map { String(format: "%.1f", $0) }.joined(separator: ", "))")
        }
    }

    /// 解码路径替换后保留首帧、透明度、颜色及全部 EXIF 方向；用系统小图结果作像素对照。
    private static func imageFormatsAndOrientation(_ fixture: Fixture) async throws {
        let context = CGContext(
            data: nil, width: 96, height: 64, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        let colors: [CGColor] = [
            CGColor(red: 1, green: 0, blue: 0, alpha: 0.5), CGColor(red: 0, green: 1, blue: 0, alpha: 1),
            CGColor(red: 0, green: 0, blue: 1, alpha: 1), CGColor(red: 1, green: 1, blue: 1, alpha: 1),
        ]
        for index in 0..<4 {
            context.setFillColor(colors[index])
            context.fill(CGRect(x: (index % 2) * 48, y: (index / 2) * 32, width: 48, height: 32))
        }
        let original = context.makeImage()!
        let variants = (1...8).map { ("public.tiff", $0) } + [("public.png", 1), ("public.jpeg", 6)]
        let loader = PreviewLoader(library: fixture.library)
        for (format, orientation) in variants {
            let data = NSMutableData()
            let destination = CGImageDestinationCreateWithData(data, format as CFString, 1, nil)!
            CGImageDestinationAddImage(
                destination, original, [kCGImagePropertyOrientation: orientation] as CFDictionary)
            expect(CGImageDestinationFinalize(destination), "可创建带方向和颜色的格式样本")
            let source = CGImageSourceCreateWithData(data, nil)!
            let reference = CGImageSourceCreateThumbnailAtIndex(
                source, 0,
                [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceThumbnailMaxPixelSize: 4_096,
                ] as CFDictionary)!
            let item = try fixture.database.insert(
                Item(zone: .clipboard, kind: .image, title: "\(format) orientation \(orientation)"),
                representations: [
                    .init(itemIndex: 1, type: "public.png", data: Data()),
                    .init(itemIndex: 0, type: "public.html", data: Data("<b>Not an image</b>".utf8)),
                    .init(itemIndex: 0, type: format, data: data as Data),
                    .init(itemIndex: 0, type: "public.png", data: Data()),
                ])
            loader.beginLargePreview()
            let result = await loader.image(for: item, maximumPixelSize: 4_096)
            expect(result != nil, "\(format) 方向 \(orientation) 可解码")
            let actual = result!.image.cgImage(forProposedRect: nil, context: nil, hints: nil)!
            expect(actual.width == reference.width && actual.height == reference.height, "EXIF 旋转后的尺寸正确")
            expect(result!.pixelSize == CGSize(width: 96, height: 64), "原始尺寸元数据保持不变")
            let expectedBitmap = NSBitmapImageRep(cgImage: reference)
            let actualBitmap = NSBitmapImageRep(cgImage: actual)
            for x in [actual.width / 4, actual.width * 3 / 4] {
                for y in [actual.height / 4, actual.height * 3 / 4] {
                    let expected = expectedBitmap.colorAt(x: x, y: y)!.usingColorSpace(.sRGB)!
                    let output = actualBitmap.colorAt(x: x, y: y)!.usingColorSpace(.sRGB)!
                    expect(
                        abs(expected.redComponent - output.redComponent) < 0.03
                            && abs(expected.greenComponent - output.greenComponent) < 0.03
                            && abs(expected.blueComponent - output.blueComponent) < 0.03
                            && abs(expected.alphaComponent - output.alphaComponent) < 0.03,
                        "\(format) 方向 \(orientation) 保留颜色、透明度和像素位置")
                }
            }
            loader.releaseLargePreviews()
        }
    }

    /// SH-20：固定 Quick Look 的结果，避免系统版本和缩略图缓存影响回退路径的覆盖。
    private static func fileThumbnailFallback(_ fixture: Fixture) async throws {
        let context = CGContext(
            data: nil, width: 512, height: 256, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        let data = NSMutableData()
        let destination = CGImageDestinationCreateWithData(data, UTType.gif.identifier as CFString, 2, nil)!
        for color in [NSColor.red, .blue] {
            context.setFillColor(color.cgColor)
            context.fill(CGRect(x: 0, y: 0, width: context.width, height: context.height))
            CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        }
        expect(CGImageDestinationFinalize(destination), "合成红蓝两帧 GIF")
        try FileManager.default.createDirectory(at: fixture.root, withIntermediateDirectories: true)
        let url = fixture.root.appending(path: "animated.jpg")
        try data.write(to: url)
        let item = try fixture.library.addFiles([url], to: .shelf, as: .reference)

        let loader = PreviewLoader(library: fixture.library) { _ in nil }
        guard let result = await loader.image(for: item),
            let image = result.image.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else {
            expect(false, "后缀为 .jpg 的 GIF 应有文件缩略图")
            return
        }
        expect(image.width == 240 && image.height == 120, "按 Quick Look 的像素上限等比缩小")
        let color = NSBitmapImageRep(cgImage: image).colorAt(x: 120, y: 60)!.usingColorSpace(.sRGB)!
        expect(color.redComponent > 0.9 && color.blueComponent < 0.1, "文件卡片显示 GIF 的红色首帧")
        let bytes = image.bytesPerRow * image.height
        expect(result.decodedByteCount == bytes && loader.thumbnailCacheStatistics.bytes == bytes, "按解码后的字节数计费")
        let hit = await loader.image(for: item)
        expect(hit?.image === result.image, "复用静态缩略图")
        let copy = try fixture.library.addFiles([url], to: .library, as: .copy)
        let copied = await loader.image(for: copy)
        expect(copied?.image.size == result.image.size, "无扩展名的库内副本也可按内容生成缩略图")
        let unchanged = try Data(contentsOf: url)
        expect(unchanged == data as Data, "读取首帧不改变源文件")

        let marker = context.makeImage()!.cropping(to: CGRect(x: 0, y: 0, width: 32, height: 16))!
        let success = PreviewLoader(library: fixture.library) { _ in marker }
        let preferred = await success.image(for: item)
        expect(preferred?.image.size == CGSize(width: 32, height: 16), "优先使用 Quick Look 成功生成的缩略图")

        let cancelled = PreviewLoader(library: fixture.library) { _ in
            withUnsafeCurrentTask { $0?.cancel() }
            return nil
        }
        let discarded = await cancelled.image(for: item)
        expect(discarded == nil && cancelled.thumbnailCacheStatistics.bytes == 0, "取消的请求不回退到图片或图标")

        let broken = fixture.root.appending(path: "broken.jpg")
        try Data("not an image".utf8).write(to: broken)
        let invalid = try fixture.library.addFiles([broken], to: .shelf, as: .reference)
        let icon = await loader.image(for: invalid)
        expect(icon != nil, "无法解码的文件保留系统图标")
    }

    private static func fillAndCloseRepeatedly(_ fixture: Fixture) async throws {
        var loader: PreviewLoader? = PreviewLoader(library: fixture.library)
        // 两个入口持有同一加载器，和 Sheet / ManagementModel 的生产接线一致。
        var managerLoader = loader
        var thumbnailTimes: [Double] = []
        var largeTimes: [Double] = []
        var thumbnailReferences: [WeakImage] = []
        var largeReferences: [WeakImage] = []
        for round in 1...4 {
            for (index, item) in fixture.items.enumerated() {
                let start = ContinuousClock.now
                let result = await (index.isMultiple(of: 2) ? loader! : managerLoader!).image(for: item)
                thumbnailTimes.append(milliseconds(since: start))
                expect(result != nil, "缩略图生成成功")
                expect(result!.decodedByteCount == 480 * 480 * 4, "缩略图成本来自实际 RGBA8 解码尺寸")
                thumbnailReferences.append(WeakImage(result?.image))
                expect(loader!.thumbnailCacheStatistics.bytes <= PreviewLoader.thumbnailBudget, "缩略图不超过 48 MiB")
            }
            let last = fixture.items.last!
            let firstHit = await loader!.image(for: last)
            let secondHit = await managerLoader!.image(for: last)
            expect(firstHit?.image === secondHit?.image, "两个入口共享同一个缓存对象")
            let thumbnailBytes = loader!.thumbnailCacheStatistics.bytes
            let thumbnailCount = loader!.thumbnailCacheStatistics.count
            loader!.beginLargePreview()
            for item in fixture.items.prefix(12) {
                let start = ContinuousClock.now
                let result = await loader!.image(for: item, maximumPixelSize: 2_048)
                largeTimes.append(milliseconds(since: start))
                expect(result != nil, "大预览生成成功")
                expect(result!.decodedByteCount == 2_048 * 2_048 * 4, "大预览成本来自实际 RGBA8 解码尺寸")
                largeReferences.append(WeakImage(result?.image))
                expect(loader!.largePreviewCacheStatistics.bytes <= PreviewLoader.largePreviewBudget, "大预览不超过 32 MiB")
            }
            let large = loader!.largePreviewCacheStatistics
            expect(loader!.thumbnailCacheStatistics.bytes == thumbnailBytes, "浏览大预览不会挤掉缩略图")
            loader!.stopLargePreviewLoading()
            expect(loader!.largePreviewCacheStatistics.bytes == large.bytes, "退场动画期间已有缓存保留")
            let hidden = await loader!.image(for: last, maximumPixelSize: 2_048)
            expect(hidden == nil, "关闭期间不再开始大预览加载")
            loader!.releaseLargePreviews()
            expect(loader!.largePreviewCacheStatistics.bytes == 0, "动画结束后大预览缓存归零")
            expect(loader!.largePreviewCacheStatistics.count == 0, "动画结束后不保留大预览对象")
            expect(largeReferences.allSatisfy { $0.value == nil }, "已关闭的大预览图片实际释放")
            expect(loader!.thumbnailCacheStatistics.bytes == thumbnailBytes, "关闭大预览保留缩略图")
            print(
                "ROUND \(round): thumbnail bytes=\(thumbnailBytes) count=\(thumbnailCount); "
                    + "large peak bytes=\(large.bytes) count=\(large.count); after-close=0; "
                    + "process RSS MiB=\(String(format: "%.1f", residentMiB()))")
            fflush(nil)
        }
        printTimings("thumbnail decode", thumbnailTimes)
        printTimings("large decode", largeTimes)
        managerLoader = nil
        loader = nil
        expect(thumbnailReferences.allSatisfy { $0.value == nil }, "最后一个入口释放后缩略图也全部释放")
    }

    private static func reopenSameImage(_ fixture: Fixture) async {
        let loader = PreviewLoader(library: fixture.library)
        let item = fixture.items[0]
        var reopenTimes: [Double] = []
        var hitTimes: [Double] = []
        for _ in 0..<8 {
            loader.beginLargePreview()
            let start = ContinuousClock.now
            let result = await loader.image(for: item, maximumPixelSize: 2_048)
            reopenTimes.append(milliseconds(since: start))
            expect(result != nil, "每次重开同一张图都重新生成")
            let hitStart = ContinuousClock.now
            let cached = await loader.image(for: item, maximumPixelSize: 2_048)
            hitTimes.append(milliseconds(since: hitStart))
            expect(result?.image === cached?.image, "打开期间重复读取同一图使用缓存")
            loader.releaseLargePreviews()
            expect(loader.largePreviewCacheStatistics.bytes == 0, "每次关闭后大预览缓存归零")
        }
        printTimings("same image reopen", reopenTimes)
        printTimings("large cache hit", hitTimes)
    }

    /// P0-1 / P1-1 / P2-6：磁盘缩略图缓存对账清理、写盘与删除/标敏感竞态保护以及损坏文件容错。
    private static func diskThumbnailCacheReconciliationAndRace(_ fixture: Fixture) async throws {
        let root = URL.temporaryDirectory.appending(path: "wdrop-disk-thumb-test-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let paths = AppPaths(root: root)
        try paths.createDirectories()
        let database = try AppDatabase.inMemory()
        let library = Library(database: database, store: ContentStore(paths: paths))
        let loader = PreviewLoader(library: library)

        func makeTestPNG(seed: UInt8) -> Data {
            let side = 256
            let bmp = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 8, samplesPerPixel: 4,
                hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            memset(bmp.bitmapData!, Int32(seed), bmp.bytesPerRow * side)
            return bmp.representation(using: .png, properties: [:])!
        }

        let png = makeTestPNG(seed: 70)
        let hash1 = ContentFingerprint.hash([.init(itemIndex: 0, type: "public.png", data: png)])
        var item1 = Item(zone: .clipboard, kind: .image, title: "Clip 1", createdAt: .now.addingTimeInterval(-3_600))
        item1.contentHash = hash1
        item1 = try database.saveClipboardItem(
            item1, representations: [.init(itemIndex: 0, type: "public.png", data: png)])

        let png2 = makeTestPNG(seed: 140)
        let hash2 = ContentFingerprint.hash([.init(itemIndex: 0, type: "public.png", data: png2)])
        var item2 = Item(zone: .clipboard, kind: .image, title: "Clip 2", createdAt: .now)
        item2.contentHash = hash2
        item2 = try database.saveClipboardItem(
            item2, representations: [.init(itemIndex: 0, type: "public.png", data: png2)])

        guard let key1 = DiskThumbnailCache.key(for: item1, maximumPixelSize: PreviewLoader.thumbnailPixelSize),
            let key2 = DiskThumbnailCache.key(for: item2, maximumPixelSize: PreviewLoader.thumbnailPixelSize)
        else {
            expect(false, "有效图片应生成磁盘缩略图缓存键")
            return
        }
        let decoded1 = await loader.image(for: item1)
        let decoded2 = await loader.image(for: item2)
        expect(decoded1 != nil && decoded2 != nil, "磁盘缩略图测试条目正常解码")
        guard let cg1 = decoded1?.image.cgImage(forProposedRect: nil, context: nil, hints: nil),
            let cg2 = decoded2?.image.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else {
            expect(false, "解码结果应包含有效 CGImage")
            return
        }
        await DiskThumbnailCache.shared.store(
            itemID: item1.id, key: key1, image: cg1, pixelSize: decoded1?.pixelSize,
            in: paths.thumbnails, database: database)
        await DiskThumbnailCache.shared.store(
            itemID: item2.id, key: key2, image: cg2, pixelSize: decoded2?.pixelSize,
            in: paths.thumbnails, database: database)

        let file1 = paths.thumbnails.appending(path: key1.filename)
        let file2 = paths.thumbnails.appending(path: key2.filename)
        expect(FileManager.default.fileExists(atPath: file1.path), "有效图片写入磁盘缩略图")
        expect(FileManager.default.fileExists(atPath: file2.path), "第二张有效图片写入磁盘缩略图")
        let perms = (try? FileManager.default.attributesOfItem(atPath: file1.path)[.posixPermissions] as? Int) ?? 0
        expect(perms == 0o600, "磁盘缩略图文件权限为 0600")
        let hit1 = DiskThumbnailCache.load(named: key1.filename, in: paths.thumbnails)
        expect(hit1?.0.width == cg1.width && hit1?.0.height == cg1.height, "磁盘缩略图无损读回尺寸一致")

        // 模拟崩溃遗留 .tmp 文件和自动保留策略过期清理（P0-1）。
        let strayTemp = paths.thumbnails.appending(path: ".orphan.tmp")
        try Data("partial".utf8).write(to: strayTemp)
        _ = try database.trimClipboardHistory(olderThan: .now.addingTimeInterval(-1_800), keepingAtMost: 100)
        await PreviewLoader.reconcileDiskThumbnails(in: paths, database: database)
        expect(!FileManager.default.fileExists(atPath: file1.path), "自动保留期清理后对账移除过期图片缩略图")
        expect(!FileManager.default.fileExists(atPath: strayTemp.path), "对账一并清理遗留 .tmp 文件")
        expect(FileManager.default.fileExists(atPath: file2.path), "未过期的有效图片缩略图仍保留")

        // 标记为敏感后对账移除，且迟到的 store 不会写出孤儿文件（P1-1）。
        _ = try database.setSensitive(true, for: [item2.id])
        await PreviewLoader.reconcileDiskThumbnails(in: paths, database: database)
        expect(!FileManager.default.fileExists(atPath: file2.path), "标记敏感后对账移除磁盘缩略图")
        await DiskThumbnailCache.shared.store(
            itemID: item2.id, key: key2, image: cg2, pixelSize: decoded2?.pixelSize,
            in: paths.thumbnails, database: database)
        expect(!FileManager.default.fileExists(atPath: file2.path), "敏感条目的迟到写盘任务不会写出孤儿缩略图")

        // 损坏文件安全返回 nil。
        let corrupt = paths.thumbnails.appending(path: "corrupt-480.wthumb")
        try Data(repeating: 0xFF, count: 64).write(to: corrupt)
        expect(DiskThumbnailCache.load(named: "corrupt-480.wthumb", in: paths.thumbnails) == nil, "损坏的缩略图文件安全返回 nil")
        await PreviewLoader.reconcileDiskThumbnails(in: paths, database: database)
        expect(!FileManager.default.fileExists(atPath: corrupt.path), "未知孤儿缩略图在对账时被清理")
    }

    /// SH-12：可缩放预览即使申请 4K，方图也按像素面积限额，不解码整张原图。
    private static func zoomPreviewBudget(_ fixture: Fixture) async {
        let loader = PreviewLoader(library: fixture.library)
        var references: [WeakImage] = []
        var timings: [Double] = []
        for item in fixture.items.prefix(8) {
            loader.releaseLargePreviews()
            loader.beginLargePreview()
            let start = ContinuousClock.now
            let result = await loader.image(for: item, maximumPixelSize: 4_096)
            timings.append(milliseconds(since: start))
            expect(result != nil, "可缩放大预览生成成功")
            expect(result!.decodedByteCount <= PreviewLoader.largePreviewBudget, "单张大图也在 32 MiB 内")
            expect(result!.image.size.width > 2_048 && result!.image.size.width < 4_096, "4K 方图按面积降采样并保留更多细节")
            expect(loader.largePreviewCacheStatistics.count == 1, "切换只保留当前大图")
            references.append(WeakImage(result?.image))
        }
        print("Zoom preview decoded bytes: \(loader.largePreviewCacheStatistics.bytes)")
        loader.releaseIdleCaches()
        expect(references.allSatisfy { $0.value == nil }, "关闭可缩放预览后所有大图实际释放")
        printTimings("zoom preview decode", timings)
    }

    /// SH-12：16 位 PNG 每个像素可能占 8 字节，不能沿用 8 位图片的像素面积上限。
    private static func highBitDepthPreviewBudget(_ fixture: Fixture) async throws {
        let data: Data = autoreleasepool {
            let side = 3_072
            let bitmap = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 16, samplesPerPixel: 4,
                hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 64)!
            bitmap.bitmapData!.initialize(repeating: 0x7F, count: bitmap.bytesPerRow * side)
            return bitmap.representation(using: .png, properties: [:])!
        }
        let source = CGImageSourceCreateWithData(data as CFData, nil)!
        let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil)! as NSDictionary
        expect(properties[kCGImagePropertyDepth] as? Int == 16, "测试样本确实是 16 位 PNG")
        try FileManager.default.createDirectory(at: fixture.root, withIntermediateDirectories: true)
        let url = fixture.root.appending(path: "16-bit.png")
        try data.write(to: url)
        let item = try fixture.library.addFiles([url], to: .library, as: .copy)
        let loader = PreviewLoader(library: fixture.library)
        loader.beginLargePreview()
        let result = await loader.image(for: item, maximumPixelSize: 4_096)
        expect(result != nil, "图片文件的 16 位 PNG 预览加载成功")
        expect(result!.decodedByteCount <= PreviewLoader.largePreviewBudget, "高位深预览也不超过 32 MiB")
        expect(result!.image.size.width < 2_048, "高位深大图使用更小的像素面积")
        print("16-bit preview decoded bytes: \(result!.decodedByteCount)")
        loader.releaseIdleCaches()
        expect(loader.largePreviewCacheStatistics.bytes == 0, "高位深大图缓存关闭后归零")
    }

    private static func lateResultsStayDiscarded(_ fixture: Fixture) async throws {
        let loader = PreviewLoader(library: fixture.library)
        let blocker = DatabaseBlocker()
        let hold = blocker.hold(fixture.database)
        await blocker.waitUntilHeld()
        loader.beginLargePreview()
        var started = false
        let pending = Task {
            started = true
            return await loader.image(for: fixture.items[0], maximumPixelSize: 2_048)
        }
        while !started { await Task.yield() }
        loader.stopLargePreviewLoading()
        loader.releaseLargePreviews()
        // 关闭后立即重开，上一轮请求仍必须作废，不能只判断“当前是否打开”。
        loader.beginLargePreview()
        blocker.release()
        await hold.value
        let result = await pending.value
        expect(result == nil, "关闭并重开后，上一轮晚到图片被丢弃")
        expect(loader.largePreviewCacheStatistics.bytes == 0, "晚到结果不会重新填充大预览缓存")
        let fresh = await loader.image(for: fixture.items[0], maximumPixelSize: 2_048)
        expect(fresh != nil, "重开后的新请求可以正常生成预览")
        loader.releaseLargePreviews()
    }

    private static func cancelledResultsStayDiscarded(_ fixture: Fixture) async throws {
        let loader = PreviewLoader(library: fixture.library)
        let blocker = DatabaseBlocker()
        let hold = blocker.hold(fixture.database)
        await blocker.waitUntilHeld()
        var started = false
        let pending = Task {
            started = true
            return await loader.image(for: fixture.items[0])
        }
        while !started { await Task.yield() }
        pending.cancel()
        blocker.release()
        await hold.value
        let result = await pending.value
        expect(result == nil && loader.thumbnailCacheStatistics.bytes == 0, "取消的缩略图请求不再填入缓存")
    }

    /// 挡住数据库，确定加载已开始但结果尚未返回，不靠图片刚好解码得够慢来制造竞态。
    private final class DatabaseBlocker: @unchecked Sendable {
        nonisolated private let gate = DispatchSemaphore(value: 0)
        nonisolated private let entered = DispatchSemaphore(value: 0)

        func hold(_ database: AppDatabase) -> Task<Void, Never> {
            Task.detached { [self] in
                database.writer.writeWithoutTransaction { _ in
                    self.entered.signal()
                    self.gate.wait()
                }
            }
        }

        func waitUntilHeld() async {
            await withCheckedContinuation { continuation in
                DispatchQueue.global().async { [self] in
                    entered.wait()
                    continuation.resume()
                }
            }
        }

        func release() { gate.signal() }
    }

    private static func milliseconds(since start: ContinuousClock.Instant) -> Double {
        let elapsed = start.duration(to: .now).components
        return Double(elapsed.seconds) * 1_000 + Double(elapsed.attoseconds) / 1e15
    }

    private static func printTimings(_ label: String, _ values: [Double]) {
        let sorted = values.sorted()
        print(
            "\(label) ms: median=\(String(format: "%.2f", sorted[sorted.count / 2])), "
                + "p95=\(String(format: "%.2f", sorted[min(sorted.count - 1, Int(Double(sorted.count) * 0.95))])), "
                + "max=\(String(format: "%.2f", sorted.last!))")
    }

    private static func residentMiB() -> Double {
        var info = mach_task_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info>.size / MemoryLayout<natural_t>.size)
        let status = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &count)
            }
        }
        return status == KERN_SUCCESS ? Double(info.resident_size) / Double(mib) : -1
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("FAIL: \(message)\n".utf8))
            exit(1)
        }
        checks += 1
    }
}
