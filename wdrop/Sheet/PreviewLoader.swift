import AppKit
import Compression
import Core
import CoreImage
import CryptoKit
import Darwin
import ImageIO
import QuickLookThumbnailing
import Storage
import UniformTypeIdentifiers
import os

extension Item {
    /// 部分系统未将 .apng 扩展名注册为图片；解码仍以 ImageIO 识别的文件内容为准。
    var usesImagePreview: Bool {
        kind == .image || (isFile && kind == .file && (lastKnownPath ?? title).lowercased().hasSuffix(".apng"))
    }
}

/// 卡片预览用到的图片和文字（SH-20、SH-21）：在后台生成，缓存在内存中。
final class PreviewLoader {
    /// 图片预览：缩小后的图片和原图的像素尺寸（卡片底部显示，PRD-01 §5）。
    struct Image {
        let image: NSImage
        let pixelSize: CGSize?
        /// 实际生成的解码位图大小；不是压缩文件大小，也不包含视图或系统额外分配。
        let decodedByteCount: Int
        /// 经 ImageIO 解码时就能排除单帧图。Quick Look 和磁盘缩略图没有帧信息，留到悬停时再判断。
        var mayAnimate = true
    }

    /// PRD-00 §13、D-95：Sheet 和管理窗口共用加载器，两类图片分别按解码字节数限制。
    static let thumbnailBudget = 48 * 1_024 * 1_024
    nonisolated static let largePreviewBudget = 32 * 1_024 * 1_024

    /// 预览图的最大像素边长：卡片宽 196 pt，Retina 屏上为 2 倍，留一点余量。
    nonisolated static let thumbnailPixelSize = 480
    /// 富文本预览的字号，和纯文本一致。
    nonisolated static let textSize: CGFloat = 12.5

    let library: Library
    var database: AppDatabase { library.database }
    private let thumbnails = ImageCache(byteLimit: thumbnailBudget, countLimit: 200)
    private let largePreviews = ImageCache(byteLimit: largePreviewBudget, countLimit: 50)
    private var largePreviewGeneration = 0
    private var acceptsLargePreviews = false
    private var contentGeneration = 0
    private var acceptsContent = true
    private let quickLookThumbnail: (QLThumbnailGenerator.Request) async -> CGImage?
    private var thumbnailRequests: [UUID: QLThumbnailGenerator.Request] = [:]
    /// SH-11：卡片正文和尺寸说明会同时请求同一张图，共用解码任务。
    private var imageLoads: [String: ImageLoad] = [:]
    private final class ImageLoad {
        let task: Task<Image?, Never>
        let isLargePreview: Bool
        var waiters: Set<UUID> = []
        var didCacheResult = false

        init(task: Task<Image?, Never>, isLargePreview: Bool) {
            self.task = task
            self.isLargePreview = isLargePreview
        }
    }
    private let richTexts = NSCache<NSString, CachedAttributedString>()
    /// CB-27、D-105：查看窗口中按原格式排版的富文本。带图片的不缓存，见 `richDocument(for:limit:)`。
    private let richDocuments = NSCache<NSString, NSAttributedString>()
    private let codes = NSCache<NSString, CachedOptionalAttributedString>()
    private var appIcons: [String: NSImage] = [:]
    /// 16 pt 菜单图标缓存，避免筛选菜单每次重绘都复制 NSImage。
    private var menuAppIcons: [String: NSImage] = [:]
    /// CB-09：网站图标同样限制数量，浏览过的域名不能一直占用内存。
    private let siteIcons = NSCache<NSString, SiteIcon>()
    private var appTints: [String: NSColor] = [:]

    private nonisolated final class SiteIcon: @unchecked Sendable {
        let image: NSImage
        let fetchedAt: Date
        init(image: NSImage, fetchedAt: Date) {
            self.image = image
            self.fetchedAt = fetchedAt
        }
    }

    init(
        library: Library,
        quickLookThumbnail: @escaping (QLThumbnailGenerator.Request) async -> CGImage? = {
            try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: $0).cgImage
        }
    ) {
        self.library = library
        self.quickLookThumbnail = quickLookThumbnail
        richTexts.countLimit = 200
        richDocuments.countLimit = 8
        codes.countLimit = 50
        siteIcons.countLimit = 200
    }

    // MARK: - 来源 App（SH-21）

    func appIcon(for bundleID: String) -> NSImage? {
        guard acceptsContent else { return nil }
        if let icon = appIcons[bundleID] {
            return icon
        }
        let icon: NSImage
        if bundleID == Bundle.main.bundleIdentifier {
            // SH-21、SH-12：和应用的系统图标共用当前包里的资源。
            icon = ApplicationIcon.image
        } else {
            let url =
                NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first?.bundleURL
                ?? NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID)
            guard let url else { return nil }
            icon = NSWorkspace.shared.icon(forFile: url.path(percentEncoded: false))
        }
        appIcons[bundleID] = icon
        return icon
    }

    /// 菜单中使用的 16 pt 图标，按 bundleID 复用，避免渲染菜单时反复 `copy()`。
    func menuAppIcon(for bundleID: String) -> NSImage? {
        guard acceptsContent, bundleID != Item.otherDeviceSource else { return nil }
        if let cached = menuAppIcons[bundleID] {
            return cached
        }
        guard let icon = appIcon(for: bundleID), let small = icon.copy() as? NSImage else { return nil }
        small.size = NSSize(width: 16, height: 16)
        menuAppIcons[bundleID] = small
        return small
    }

    /// 卡片头部的底色：来源 App 图标的平均颜色（Q-06 的方案 B）。
    func tint(for bundleID: String) -> NSColor? {
        guard acceptsContent else { return nil }
        if let tint = appTints[bundleID] {
            return tint
        }
        guard let icon = appIcon(for: bundleID) else { return nil }
        let tint = Self.averageColor(of: icon)
        appTints[bundleID] = tint
        return tint
    }

    private static func averageColor(of image: NSImage) -> NSColor? {
        guard
            let bitmap = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: 1, pixelsHigh: 1, bitsPerSample: 8, samplesPerPixel: 4,
                hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)
        else { return nil }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
        NSGraphicsContext.current?.imageInterpolation = .high
        // 优先从 32 pt 表示取平均色，避免解开 1024×1024 .icns 高清层。
        if let rep = image.bestRepresentation(for: NSRect(x: 0, y: 0, width: 32, height: 32), context: nil, hints: nil)
        {
            rep.draw(in: NSRect(x: 0, y: 0, width: 1, height: 1))
        } else {
            image.draw(in: NSRect(x: 0, y: 0, width: 1, height: 1))
        }
        NSGraphicsContext.restoreGraphicsState()
        return bitmap.colorAt(x: 0, y: 0)
    }

    // MARK: - 网站图标（SH-20、CB-09）

    /// 获取过的网站图标；没有获取过或网站没有可用的图标时返回 nil。
    func siteIcon(for host: String) -> NSImage? {
        guard acceptsContent else { return nil }
        let key = host as NSString
        // CB-09、D-13：缓存命中也核对记录，清理历史或重新获取后不再返回旧图标。
        // 只读时间戳，正常命中不读取或解码图片数据。
        guard let fetchedAt = try? database.siteIconFetchedAt(for: host) else {
            siteIcons.removeObject(forKey: key)
            return nil
        }
        if let cached = siteIcons.object(forKey: key), cached.fetchedAt == fetchedAt {
            return cached.image
        }
        guard let stored = try? database.siteIcon(for: host), !stored.data.isEmpty,
            let icon = NSImage(data: stored.data)
        else {
            siteIcons.removeObject(forKey: key)
            return nil
        }
        siteIcons.setObject(SiteIcon(image: icon, fetchedAt: stored.fetchedAt), forKey: key)
        return icon
    }

    /// 异步读取网站图标，避免卡片在主线程同步访问 SQLite 和解码 PNG。
    func siteIconAsync(for host: String) async -> NSImage? {
        guard acceptsContent else { return nil }
        let generation = contentGeneration
        let key = host as NSString
        let cached = siteIcons.object(forKey: key)
        let database = database
        let outcome = await Task.detached(priority: .userInitiated) { () -> (status: Int, icon: SiteIcon?) in
            guard let fetchedAt = try? database.siteIconFetchedAt(for: host) else {
                return (0, nil)
            }
            if let cached, cached.fetchedAt == fetchedAt {
                return (1, cached)
            }
            guard let stored = try? database.siteIcon(for: host), !stored.data.isEmpty,
                let image = NSImage(data: stored.data)
            else {
                return (0, nil)
            }
            return (2, SiteIcon(image: image, fetchedAt: stored.fetchedAt))
        }.value
        guard !Task.isCancelled, acceptsContent, generation == contentGeneration else { return nil }
        switch outcome.status {
        case 0:
            siteIcons.removeObject(forKey: key)
            return nil
        case 1:
            return outcome.icon?.image
        default:
            if let entry = outcome.icon {
                siteIcons.setObject(entry, forKey: key)
                return entry.image
            }
            return nil
        }
    }

    // MARK: - 图片和文件

    /// SH-11、D-97：闲置时停止接纳加载结果，清空浏览产生的全部缓存，并释放 Core Image Metal 上下文。
    /// 正在同步解码的任务无法中途停止，完成后通过世代检查丢弃结果。
    func releaseIdleCaches() {
        acceptsContent = false
        contentGeneration &+= 1
        cancelImageLoads()
        for request in thumbnailRequests.values {
            QLThumbnailGenerator.shared.cancel(request)
        }
        thumbnailRequests.removeAll()
        thumbnails.removeAll()
        releaseLargePreviews()
        PreviewImageDecoder.releaseIdleContexts()
        richTexts.removeAllObjects()
        richDocuments.removeAllObjects()
        codes.removeAllObjects()
        siteIcons.removeAllObjects()
        appIcons.removeAll()
        menuAppIcons.removeAll()
        appTints.removeAll()
    }

    func resumeLoading() {
        acceptsContent = true
    }

    /// D-95：每次打开都隔离之前的加载结果；缩略图不受大预览的开关影响。
    func beginLargePreview() {
        largePreviewGeneration &+= 1
        cancelImageLoads(largeOnly: true)
        acceptsLargePreviews = true
    }

    /// 开始关闭时阻止晚到的结果；已有图片可保留到退场动画结束。
    func stopLargePreviewLoading() {
        largePreviewGeneration &+= 1
        acceptsLargePreviews = false
        cancelImageLoads(largeOnly: true)
    }

    func releaseLargePreviews() {
        stopLargePreviewLoading()
        largePreviews.removeAll()
    }

    /// CB-15、CB-30、D-36：按现存未删除且非敏感的图片条目对账清理磁盘缩略图缓存（含异常遗留 `.tmp`）。
    nonisolated static func reconcileDiskThumbnails(in paths: AppPaths, database: AppDatabase) async {
        await DiskThumbnailCache.shared.reconcile(in: paths.thumbnails, database: database)
    }

    struct CacheStatistics {
        let bytes: Int
        let count: Int
    }

    var thumbnailCacheStatistics: CacheStatistics { thumbnails.statistics }
    var largePreviewCacheStatistics: CacheStatistics { largePreviews.statistics }
    var activeImageLoadCount: Int { imageLoads.count }
    #if DEBUG
        private(set) var imageLoadStartCount = 0
        private(set) var animationStartCount = 0
        private(set) var activeAnimationCount = 0
        private(set) var animationFrameCount = 0
    #endif

    private func cancelImageLoads(largeOnly: Bool = false) {
        let keys = imageLoads.compactMap { key, load in
            !largeOnly || load.isLargePreview ? key : nil
        }
        for key in keys {
            imageLoads.removeValue(forKey: key)?.task.cancel()
        }
    }

    private func finishWaiting(_ waiter: UUID, for key: String, load: ImageLoad) {
        // SH-11、SH-12：取消回调与正常返回可能先后到达，每个调用方只离开一次。
        guard load.waiters.remove(waiter) != nil, load.waiters.isEmpty else { return }
        load.task.cancel()
        // 同 key 已经重开时，只清除自己等待的旧任务。
        if imageLoads[key] === load { imageLoads[key] = nil }
    }

    /// 图片条目用保存的图片格式生成；文件条目优先用 Quick Look 缩略图（SH-20）。
    /// `maximumPixelSize` 是图片条目缩小后的最大边长，快速查看时用更大的尺寸。
    func image(for item: Item, maximumPixelSize: Int = thumbnailPixelSize) async -> Image? {
        guard !Task.isCancelled, acceptsContent else { return nil }
        let contentGeneration = contentGeneration
        let isLargePreview = maximumPixelSize > Self.thumbnailPixelSize
        guard !isLargePreview || acceptsLargePreviews else { return nil }
        let generation = largePreviewGeneration
        let cache = isLargePreview ? largePreviews : thumbnails
        let key =
            "\(item.id)-\(item.contentHash ?? "")-\(item.blobHash ?? "")-\(item.lastKnownPath ?? "")-\(maximumPixelSize)"
        if let cached = cache.image(for: key) { return cached }
        let load: ImageLoad
        if let existing = imageLoads[key] {
            load = existing
        } else {
            let task = Task { await self.loadImage(for: item, maximumPixelSize: maximumPixelSize) }
            load = ImageLoad(task: task, isLargePreview: isLargePreview)
            imageLoads[key] = load
            #if DEBUG
                imageLoadStartCount &+= 1
            #endif
        }
        let waiter = UUID()
        load.waiters.insert(waiter)
        defer { finishWaiting(waiter, for: key, load: load) }
        let image = await withTaskCancellationHandler {
            await load.task.value
        } onCancel: {
            // 单个调用方取消不影响其他等待者；最后一个离开时立刻取消共享任务，
            // 让尚未进入解码的卡片跳过工作，不必等整条队列跑完。
            Task { @MainActor [weak self] in
                self?.finishWaiting(waiter, for: key, load: load)
            }
        }
        // D-95：取消的卡片请求和已关闭/重开的预览，不能在解码完成后重新占住缓存。
        guard !Task.isCancelled, acceptsContent, contentGeneration == self.contentGeneration,
            !isLargePreview || (acceptsLargePreviews && generation == largePreviewGeneration)
        else { return nil }
        if let image, !load.didCacheResult {
            load.didCacheResult = true
            cache.insert(image, for: key)
        }
        return image
    }

    /// SH-20、SH-12：只在预览可见时由视图的任务驱动。缓存始终是静态封面，播放帧不写入内存或磁盘缓存。
    func playAnimation(
        for item: Item, maximumPixelSize: Int, display: @MainActor (NSImage) -> Void
    ) async {
        let large = maximumPixelSize > Self.thumbnailPixelSize
        guard item.usesImagePreview, !item.isStack, !item.isPreviewOnly, !Task.isCancelled,
            acceptsContent, !large || acceptsLargePreviews
        else { return }
        let content = contentGeneration
        let generation = largePreviewGeneration
        #if DEBUG
            animationStartCount += 1
            activeAnimationCount += 1
            defer { activeAnimationCount -= 1 }
        #endif
        let decoder = large ? PreviewImageDecoder.largePreviews : .thumbnails
        await decoder.playAnimation(for: item, in: library, maximumPixelSize: maximumPixelSize) { frame in
            guard !Task.isCancelled, self.acceptsContent, self.contentGeneration == content,
                !large || (self.acceptsLargePreviews && self.largePreviewGeneration == generation)
            else { return false }
            let image = NSImage(cgImage: frame, size: .zero)
            image.cacheMode = .never
            #if DEBUG
                self.animationFrameCount += 1
            #endif
            display(image)
            return true
        }
    }

    private func loadImage(for item: Item, maximumPixelSize: Int) async -> Image? {
        guard !Task.isCancelled else { return nil }
        if item.isFile, !item.usesImagePreview || maximumPixelSize <= Self.thumbnailPixelSize {
            return await fileThumbnail(for: item)
        }
        let library = library
        let fileURL: URL? = item.isFile ? await Task.detached { library.currentURL(of: item) }.value : nil
        if item.isFile, fileURL == nil { return nil }
        let diskCacheDirectory: URL? =
            maximumPixelSize <= Self.thumbnailPixelSize && library.isStorageAvailable && !item.isSensitive
                && item.deletedAt == nil
            ? library.store.paths.thumbnails : nil
        guard
            let (thumbnail, pixelSize, mayAnimate) = await Self.imageThumbnail(
                for: item, in: database, fileURL: fileURL, maximumPixelSize: maximumPixelSize,
                diskCacheDirectory: diskCacheDirectory), !Task.isCancelled
        else { return nil }
        return Image(
            image: NSImage(cgImage: thumbnail, size: .zero), pixelSize: pixelSize,
            decodedByteCount: thumbnail.bytesPerRow * thumbnail.height, mayAnimate: mayAnimate)
    }

    /// SH-12、D-95：大预览有专用通道，不排在卡片后面；非敏感缩略图优先命中磁盘 LZ4 位图缓存（~0.2 ms，零 CIContext 开销）。
    private static func imageThumbnail(
        for item: Item, in database: AppDatabase, fileURL: URL?, maximumPixelSize: Int,
        diskCacheDirectory: URL?
    ) async -> PreviewImageDecoder.Thumbnail? {
        if let diskCacheDirectory,
            let key = DiskThumbnailCache.key(for: item, maximumPixelSize: maximumPixelSize)
        {
            if let hit = await Task.detached(
                priority: .userInitiated,
                operation: {
                    DiskThumbnailCache.load(named: key.filename, in: diskCacheDirectory)
                }
            ).value {
                return (hit.0, hit.1, true)
            }
            let decoder =
                maximumPixelSize > thumbnailPixelSize
                ? PreviewImageDecoder.largePreviews : PreviewImageDecoder.thumbnails
            guard
                let decoded = await decoder.thumbnail(
                    for: item, in: database, fileURL: fileURL, maximumPixelSize: maximumPixelSize)
            else { return nil }
            let image = decoded.image
            let pixelSize = decoded.pixelSize
            let itemID = item.id
            Task.detached(priority: .utility) {
                await DiskThumbnailCache.shared.store(
                    itemID: itemID, key: key, image: image, pixelSize: pixelSize,
                    in: diskCacheDirectory, database: database)
            }
            return decoded
        }
        let decoder =
            maximumPixelSize > thumbnailPixelSize
            ? PreviewImageDecoder.largePreviews : PreviewImageDecoder.thumbnails
        return await decoder.thumbnail(
            for: item, in: database, fileURL: fileURL, maximumPixelSize: maximumPixelSize)
    }

    private func fileThumbnail(for item: Item) async -> Image? {
        let library = library
        guard let url = await Task.detached(priority: .userInitiated, operation: { library.currentURL(of: item) }).value
        else { return nil }
        guard !Task.isCancelled else { return nil }
        let request = QLThumbnailGenerator.Request(
            fileAt: url, size: CGSize(width: 120, height: 120), scale: 2, representationTypes: .thumbnail)
        let requestID = UUID()
        thumbnailRequests[requestID] = request
        var thumbnail = await quickLookThumbnail(request)
        thumbnailRequests[requestID] = nil
        guard !Task.isCancelled else { return nil }
        // SH-20：扩展名可能与内容不符（如保存为 .jpg 的 GIF），库中的副本也可能没有扩展名。
        if thumbnail == nil, item.kind == .image || item.kind == .file {
            thumbnail = await PreviewImageDecoder.thumbnails.firstFrameThumbnail(
                at: url, maximumPixelSize: Int(request.size.width * request.scale))
            guard !Task.isCancelled else { return nil }
        }
        if let image = thumbnail {
            return Image(
                image: NSImage(cgImage: image, size: .zero), pixelSize: nil,
                decodedByteCount: image.bytesPerRow * image.height)
        }
        let icon = NSWorkspace.shared.icon(forFile: url.path(percentEncoded: false))
        guard let image = icon.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
            // 无法知道位图成本时照常显示，但不加入有字节预算的缓存。
            return Image(image: icon, pixelSize: nil, decodedByteCount: 0)
        }
        return Image(
            image: NSImage(cgImage: image, size: .zero), pixelSize: nil,
            decodedByteCount: image.bytesPerRow * image.height)
    }

    /// 文件现在的位置，只用于预览（D-11：库中的路径不交给其他 App）。
    func currentURL(of item: Item) -> URL? {
        library.currentURL(of: item)
    }

    /// 文件大小（PRD-01 §5）。库中的文件已经记下了大小；引用的文件读取它现在的大小，找不到时返回 nil。
    func fileSize(of item: Item) async -> Int64? {
        if item.storage != .reference, let byteSize = item.byteSize {
            return byteSize
        }
        let library = library
        return await Task.detached(priority: .utility) {
            guard let url = library.currentURL(of: item) else { return nil }
            return (try? url.resourceValues(forKeys: [.totalFileSizeKey, .fileSizeKey])).flatMap {
                ($0.totalFileSize ?? $0.fileSize).map(Int64.init)
            }
        }.value
    }

    // MARK: - 引用健康

    /// 引用条目在卡片显示时检查原文件（PRD-02 §10）。状态变化后数据库会更新，卡片随之刷新。
    func checkHealthIfNeeded(of item: Item) async {
        guard item.storage == .reference else { return }
        let library = library
        await Task.detached {
            _ = try? library.checkHealth(of: item)
        }.value
    }

    // MARK: - 原始纯文本（CB-22、CB-27、U-05）

    private nonisolated enum PlainTextCandidate: Sendable {
        case utf8(Data)
        case utf16(Data)
        case utf16External(Data)
        case plainText(Data)
        case url(Data)
        case rtf(Data)
        case rtfd(Data)
        case html(Data)
    }

    /// 按稳定的条目 UUID 读取保存的全部原始纯文本（按 `itemIndex` 合并多段，保留预格式化空白与超长正文；
    /// 事务内仅按优先级取出必要的原始表示 Data，退出读事务后再执行 RTF/RTFD/HTML 解码，不占用 SQLite 读连接）。
    nonisolated static func loadPlainText(for item: Item, in database: AppDatabase) -> String {
        let fetched: (fallback: String, groups: [[PlainTextCandidate]])? = try? database.withRepresentationSnapshot(
            of: item.id
        ) { currentItem, metadata, loadData in
            guard !metadata.isEmpty else { return (currentItem.searchText, []) }
            var groupedMetas: [(index: Int, metas: [Representation.Metadata])] = []
            for meta in metadata {
                if let last = groupedMetas.last, last.index == meta.itemIndex {
                    groupedMetas[groupedMetas.count - 1].metas.append(meta)
                } else {
                    groupedMetas.append((meta.itemIndex, [meta]))
                }
            }
            let groups = try groupedMetas.map { group -> [PlainTextCandidate] in
                func loadFirst(_ typeID: String) throws -> Data? {
                    guard let meta = group.metas.first(where: { $0.type == typeID }) else { return nil }
                    return try loadData(meta.itemIndex, meta.position)
                }
                // UTF-8 纯文本必然解码成功，命中后无需再读取同组的其他格式。
                if let data = try loadFirst(UTType.utf8PlainText.identifier) {
                    return [.utf8(data)]
                }
                var candidates: [PlainTextCandidate] = []
                if let data = try loadFirst(UTType.utf16PlainText.identifier) { candidates.append(.utf16(data)) }
                if let data = try loadFirst(UTType.utf16ExternalPlainText.identifier) {
                    candidates.append(.utf16External(data))
                }
                if let data = try loadFirst(UTType.plainText.identifier) { candidates.append(.plainText(data)) }
                if let data = try loadFirst(UTType.url.identifier) { candidates.append(.url(data)) }
                if let data = try loadFirst(UTType.rtf.identifier) { candidates.append(.rtf(data)) }
                if let data = try loadFirst(UTType.flatRTFD.identifier) { candidates.append(.rtfd(data)) }
                if let data = try loadFirst(UTType.html.identifier) { candidates.append(.html(data)) }
                return candidates
            }
            return (currentItem.searchText, groups)
        }
        guard let fetched else { return item.searchText }
        let segments = fetched.groups.compactMap(decodePlainText(from:))
        return segments.isEmpty ? fetched.fallback : segments.joined(separator: "\n")
    }

    /// 支持提取为纯文本的剪贴板表示类型，供多段文字判断与正文读取保持同一口径。
    nonisolated static let extractableTextTypes: Set<String> = [
        UTType.utf8PlainText.identifier,
        UTType.plainText.identifier,
        UTType.utf16PlainText.identifier,
        UTType.utf16ExternalPlainText.identifier,
        UTType.url.identifier,
        UTType.rtf.identifier,
        UTType.flatRTFD.identifier,
        UTType.html.identifier,
    ]

    /// 异步只读元数据判断条目是否包含多个可提取的文字段（不读取 data 列，也不把图片等非文字段计入）。
    func hasMultipleTextSegments(for item: Item) async -> Bool {
        let database = database
        let id = item.id
        return await Task.detached(priority: .userInitiated) {
            Self.extractableTextSegmentCount(ofItemID: id, in: database) > 1
        }.value
    }

    nonisolated static func extractableTextSegmentCount(ofItemID id: Item.ID, in database: AppDatabase) -> Int {
        guard let types = try? database.representationTypes(ofItemID: id) else { return 0 }
        return Set(types.filter { extractableTextTypes.contains($0.type) }.map(\.itemIndex)).count
    }

    private nonisolated static func decodePlainText(from candidates: [PlainTextCandidate]) -> String? {
        for candidate in candidates {
            switch candidate {
            case .utf8(let data):
                return String(decoding: data, as: UTF8.self)
            case .utf16(let data):
                if let text = Representation.decodeUTF16(data, external: false) { return text }
            case .utf16External(let data):
                if let text = Representation.decodeUTF16(data, external: true) { return text }
            case .plainText(let data):
                if let text = Representation.decodePlainText(data) { return text }
            case .url(let data):
                if let text = Representation.decodeNonFileURL(data) { return text }
            case .rtf(let data):
                if let attributed = NSAttributedString(rtf: data, documentAttributes: nil) {
                    return attributed.string
                }
            // CB-27：只有 RTFD 的一段同样计入多段文字，查看和「复制」用同一份正文；附件的占位符不算文字，
            // 只有附件时继续尝试同一项的 HTML。
            case .rtfd(let data):
                if let text = NSAttributedString(rtfd: data, documentAttributes: nil)?.string
                    .replacing("\u{FFFC}", with: ""),
                    !text.allSatisfy(\.isWhitespace)
                {
                    return text
                }
            case .html(let data):
                if let text = HTMLText.rawPlainText(from: data) { return text }
            }
        }
        return nil
    }

    func plainText(for item: Item) async -> String {
        let database = database
        return await Task.detached(priority: .userInitiated) {
            Self.loadPlainText(for: item, in: database)
        }.value
    }

    func plainTextSync(for item: Item) -> String {
        Self.loadPlainText(for: item, in: database)
    }

    // MARK: - 代码（CB-27）

    /// 大预览中代码的着色结果，不是代码时为 nil。在后台判断和着色，按条目缓存，来回切换卡片时不重复计算。
    func code(for item: Item, text: String? = nil, limit: Int) async -> AttributedString? {
        guard !Task.isCancelled, acceptsContent else { return nil }
        let generation = contentGeneration
        let key = "\(item.id)-\(item.contentHash ?? "")-\(item.category ?? "")-\(limit)" as NSString
        if let cached = codes.object(forKey: key) {
            return cached.value
        }
        let code = await Self.highlight(text ?? item.searchText, category: item.category, limit: limit)
        guard !Task.isCancelled, acceptsContent, generation == contentGeneration else { return nil }
        codes.setObject(CachedOptionalAttributedString(code), forKey: key)
        return code
    }

    @concurrent
    private static func highlight(_ text: String, category: String?, limit: Int) async -> AttributedString? {
        CodeHighlighting.highlighted(text, category: category, limit: limit)
    }

    // MARK: - 富文本的原格式（CB-27、D-105）

    /// 更大的 HTML 不排版，只显示纯文本：系统的 tidy 解析不能中途取消。
    nonisolated static let maximumHTMLByteCount = 4 * 1_024 * 1_024
    /// 富文本中图片的最长边（px）。一篇文档中的图片合计不超过大预览的预算（D-95）。
    nonisolated static let richImagePixelSize = 2_048

    /// 查看窗口按原格式显示富文本：依次使用 RTFD、RTF、HTML；多段文字、没有这些格式或解析失败时返回 nil，显示纯文本。
    func richDocument(for item: Item, limit: Int) async -> NSAttributedString? {
        guard !Task.isCancelled, acceptsContent else { return nil }
        let generation = contentGeneration
        let key = "\(item.id)-\(item.contentHash ?? "")-\(limit)" as NSString
        if let cached = richDocuments.object(forKey: key) {
            return cached
        }
        guard let (document, hasImages) = await Self.loadRichDocument(for: item, in: database, limit: limit) else {
            return nil
        }
        guard !Task.isCancelled, acceptsContent, generation == contentGeneration else { return nil }
        // 解码后的图片不计入缓存预算，带图片的文档回看时重新生成。
        if !hasImages { richDocuments.setObject(document, forKey: key) }
        return document
    }

    private nonisolated enum RichCandidate: Sendable {
        case rtfd(Data)
        case rtf(Data)
        case html(Data)
    }

    @concurrent
    private static func loadRichDocument(
        for item: Item, in database: AppDatabase, limit: Int
    ) async -> (NSAttributedString, Bool)? {
        // 先只查轻量元数据判断段数和字节上限，仅加载需要的富文本候选，跳过同条目携带的大图片 BLOB。
        let candidates: [RichCandidate]? = try? database.withRepresentationSnapshot(of: item.id) {
            _, metadata, loadData in
            guard Set(metadata.filter { extractableTextTypes.contains($0.type) }.map(\.itemIndex)).count <= 1 else {
                return []
            }
            var found: [RichCandidate] = []
            if let meta = metadata.first(where: { $0.type == UTType.flatRTFD.identifier }),
                let data = try loadData(meta.itemIndex, meta.position)
            {
                found.append(.rtfd(data))
            }
            if let meta = metadata.first(where: { $0.type == UTType.rtf.identifier }),
                let data = try loadData(meta.itemIndex, meta.position)
            {
                found.append(.rtf(data))
            }
            if let meta = metadata.first(where: { $0.type == UTType.html.identifier }),
                meta.byteCount <= maximumHTMLByteCount,
                let data = try loadData(meta.itemIndex, meta.position)
            {
                found.append(.html(data))
            }
            return found
        }
        guard let candidates, !candidates.isEmpty else { return nil }
        var text: NSMutableAttributedString?
        for candidate in candidates {
            guard !Task.isCancelled else { return nil }
            switch candidate {
            case .rtfd(let rtfd):
                if let document = RichTextDocument.rtf(rtfd, isRTFD: true, limit: limit) {
                    text = document
                }
            case .rtf(let rtf):
                if let document = RichTextDocument.rtf(rtf, isRTFD: false, limit: limit) {
                    text = document
                }
            case .html(let html):
                if let document = HTMLRichText.document(from: html, limit: limit) {
                    // HTML 中的图片不加载（D-13），排版时已换成图标。
                    return Task.isCancelled ? nil : (RichTextDocument.html(document), false)
                }
            }
            if text != nil { break }
        }
        guard let text, !Task.isCancelled else { return nil }
        let hasImages = await embedImages(in: text)
        guard !Task.isCancelled else { return nil }
        return (text, hasImages)
    }

    /// RTFD 中的图片用大预览的解码器降采样（D-98）；超出预算的图片和其他文件只显示图标。
    private nonisolated static func embedImages(in text: NSMutableAttributedString) async -> Bool {
        var remainingBytes = largePreviewBudget
        var hasImages = false
        for attachment in RichTextDocument.attachments(in: text) {
            guard !Task.isCancelled else { break }
            var decoded: (CGImage, CGSize)?
            if remainingBytes > 0, let data = attachment.data {
                decoded = await PreviewImageDecoder.largePreviews.image(
                    from: data, maximumPixelSize: richImagePixelSize)
            }
            if let (image, size) = decoded, image.bytesPerRow * image.height <= remainingBytes {
                remainingBytes -= image.bytesPerRow * image.height
                hasImages = true
                RichTextDocument.replaceAttachment(
                    at: attachment.range, in: text, image: image, naturalSize: size, placeholder: .photo)
            } else {
                let placeholder: RichTextDocument.Placeholder =
                    attachment.isFolder
                    ? .folder : decoded != nil || RichTextDocument.isImage(attachment.data) ? .photo : .doc
                RichTextDocument.replaceAttachment(
                    at: attachment.range, in: text, image: nil, naturalSize: .zero, placeholder: placeholder)
            }
        }
        return hasImages
    }

    // MARK: - 富文本

    /// 富文本保留基本样式（SH-20）：粗体、斜体、下划线、删除线。字号统一，颜色跟随系统外观，
    /// 否则深色模式下黑色的文字看不清。没有 RTF 时返回 nil，显示纯文本。
    /// 卡片里只显示几行，默认只取前 2,000 个字。查看窗口按原格式显示，见 `richDocument(for:limit:)`。
    func richText(for item: Item, size: CGFloat = textSize, limit: Int = 2_000) async -> AttributedString? {
        guard !Task.isCancelled, acceptsContent else { return nil }
        let generation = contentGeneration
        let key = "\(item.id)-\(item.contentHash ?? "")-\(size)-\(limit)" as NSString
        if let cached = richTexts.object(forKey: key) {
            return cached.value
        }
        guard let text = await Self.loadRichText(for: item, in: database, size: size, limit: limit) else { return nil }
        guard !Task.isCancelled, acceptsContent, generation == contentGeneration else { return nil }
        richTexts.setObject(CachedAttributedString(text), forKey: key)
        return text
    }

    @concurrent
    private static func loadRichText(
        for item: Item, in database: AppDatabase, size: CGFloat, limit: Int
    ) async -> AttributedString? {
        // 按稳定 UUID 先只读元数据，确认单段文字后再只加载 RTF BLOB，避免把图片或 HTML 一并拉进内存。
        let rtfData: Data? =
            (try? database.withRepresentationSnapshot(of: item.id) { _, metadata, loadData in
                guard Set(metadata.filter { extractableTextTypes.contains($0.type) }.map(\.itemIndex)).count <= 1,
                    let meta = metadata.first(where: { $0.type == UTType.rtf.identifier })
                else { return nil }
                return try loadData(meta.itemIndex, meta.position)
            }) ?? nil
        guard let rtfData,
            let source = NSAttributedString(rtf: rtfData, documentAttributes: nil)
        else { return nil }
        // 按 Swift 字符（字形簇）边界截断，与页脚字数统计和截断提示保持同一计数单位，避免 emoji 等代理对提前截断。
        let string = source.string
        let endIndex = string.index(string.startIndex, offsetBy: limit, limitedBy: string.endIndex) ?? string.endIndex
        let utf16Length = string[..<endIndex].utf16.count
        let range = NSRange(location: 0, length: min(utf16Length, source.length))
        let output = NSMutableAttributedString(string: source.attributedSubstring(from: range).string)
        let regularFont = NSFont.systemFont(ofSize: size, weight: .regular)
        let boldFont = NSFont.systemFont(ofSize: size, weight: .semibold)
        let italicFont =
            NSFont(descriptor: regularFont.fontDescriptor.withSymbolicTraits(.italic), size: size) ?? regularFont
        let boldItalicFont =
            NSFont(descriptor: boldFont.fontDescriptor.withSymbolicTraits(.italic), size: size) ?? boldFont
        source.enumerateAttributes(in: range) { attributes, range, _ in
            let traits = (attributes[.font] as? NSFont)?.fontDescriptor.symbolicTraits ?? []
            let font: NSFont =
                switch (traits.contains(.bold), traits.contains(.italic)) {
                case (true, true): boldItalicFont
                case (true, false): boldFont
                case (false, true): italicFont
                case (false, false): regularFont
                }
            output.addAttribute(.font, value: font, range: range)
            if let value = attributes[.underlineStyle] {
                output.addAttribute(.underlineStyle, value: value, range: range)
            }
            if let value = attributes[.strikethroughStyle] {
                output.addAttribute(.strikethroughStyle, value: value, range: range)
            }
        }
        return try? AttributedString(output, including: \.appKit)
    }
}

/// SH-12、D-95：ImageIO 读取和降采样，Core Image 输出限额位图并显式释放中间缓存。
/// 缩略图与大预览各自独立 actor，彻底脱离 MainActor 且互不阻塞；`CIContext` 惰性创建，闲置 30 秒后主动释放。
private actor PreviewImageDecoder {
    typealias Thumbnail = (image: CGImage, pixelSize: CGSize?, mayAnimate: Bool)
    private static let animatedTypes = [UTType.gif.identifier, UTType.webP.identifier, UTType.png.identifier]
    private static let animationCandidates = animatedTypes + [UTType.image.identifier]
    static let thumbnails = PreviewImageDecoder(prioritizesInteraction: false)
    static let largePreviews = PreviewImageDecoder(prioritizesInteraction: true)

    private let prioritizesInteraction: Bool
    private var context: CIContext?

    private init(prioritizesInteraction: Bool) {
        self.prioritizesInteraction = prioritizesInteraction
    }

    nonisolated static func releaseIdleContexts() {
        Task(priority: .utility) {
            await thumbnails.releaseContext()
            await largePreviews.releaseContext()
        }
    }

    private func releaseContext() {
        context?.clearCaches()
        context = nil
    }

    /// 只在 Quick Look 失败后按内容识别本地图片，避免下载云端占位文件（PRD-02 §12）。
    func firstFrameThumbnail(at url: URL, maximumPixelSize: Int) -> CGImage? {
        guard !Task.isCancelled, !ContentStore.isDataless(url),
            (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true
        else { return nil }
        return autoreleasepool {
            guard
                let source = CGImageSourceCreateWithURL(
                    url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
                let type = CGImageSourceGetType(source) as String?, UTType(type)?.conforms(to: .image) == true,
                !Task.isCancelled
            else { return nil }
            return CGImageSourceCreateThumbnailAtIndex(
                source, 0,
                [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceThumbnailMaxPixelSize: maximumPixelSize,
                    kCGImageSourceShouldCacheImmediately: true,
                ] as CFDictionary)
        }
    }

    private func acquireContext() -> CIContext {
        if let context { return context }
        let created = CIContext(
            options: [.cacheIntermediates: false, .priorityRequestLow: !prioritizesInteraction])
        context = created
        return created
    }

    func thumbnail(
        for item: Item, in database: AppDatabase, fileURL: URL?, maximumPixelSize: Int
    ) -> Thumbnail? {
        guard !Task.isCancelled else { return nil }
        let context = acquireContext()
        let result = autoreleasepool {
            decode(for: item, in: database, fileURL: fileURL, maximumPixelSize: maximumPixelSize, context: context)
        }
        context.clearCaches()
        return result
    }

    /// 复用缩略图和大图各自的串行解码通道。显示当前帧的同时最多提前解码一帧，等待时让出 actor。
    func playAnimation(
        for item: Item, in library: Library, maximumPixelSize: Int,
        display: @MainActor @Sendable (CGImage) -> Bool
    ) async {
        guard !Task.isCancelled, let source = autoreleasepool(invoking: { animationSource(for: item, in: library) })
        else { return }
        let count = CGImageSourceGetCount(source)
        var index = 0
        var deadline = ContinuousClock.now
        defer { context?.clearCaches() }
        while !Task.isCancelled {
            let decoded = autoreleasepool {
                decode(source, at: index, maximumPixelSize: maximumPixelSize, context: acquireContext())
            }
            guard let decoded else { return }
            let delay = frameDuration(decoded.properties)
            if deadline > .now {
                try? await Task.sleep(until: deadline, clock: .continuous)
            }
            guard !Task.isCancelled, await display(decoded.image) else { return }
            deadline = .now + delay
            index = (index + 1) % count
        }
    }

    private func isAnimated(_ source: CGImageSource) -> Bool {
        // 多页 TIFF、图标等也有多张图，不能把它们当成动图。
        guard let type = CGImageSourceGetType(source) as String? else { return false }
        return Self.animatedTypes.contains(type) && CGImageSourceGetCount(source) > 1
    }

    private func animationSource(for item: Item, in library: Library) -> CGImageSource? {
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        if item.isFile {
            guard let url = library.currentURL(of: item), !ContentStore.isDataless(url),
                let source = CGImageSourceCreateWithURL(url as CFURL, options), isAnimated(source)
            else { return nil }
            return source
        }

        // 同一张图可能先给静态 TIFF / PNG，再给 GIF。只检查首张图的备选格式，不能播到下一张。
        let database = library.database
        guard let types = try? database.representationTypes(ofItemID: item.id),
            let first = types.first(where: { UTType($0.type)?.conforms(to: .image) == true })
        else { return nil }
        for type in Self.animationCandidates
        where types.contains(where: { $0.itemIndex == first.itemIndex && $0.type == type }) {
            guard !Task.isCancelled else { return nil }
            if let data = try? database.firstRepresentationData(of: item.id, type: type),
                let source = CGImageSourceCreateWithData(data as CFData, options), isAnimated(source)
            {
                return source
            }
        }
        return nil
    }

    private func frameDuration(_ properties: [CFString: Any]?) -> Duration {
        func delay(_ dictionary: CFString, _ raw: CFString, _ adjusted: CFString) -> Double? {
            let values = properties?[dictionary] as? [CFString: Any]
            return values?[raw] as? Double ?? values?[adjusted] as? Double
        }
        let seconds =
            delay(kCGImagePropertyGIFDictionary, kCGImagePropertyGIFUnclampedDelayTime, kCGImagePropertyGIFDelayTime)
            ?? delay(
                kCGImagePropertyPNGDictionary, kCGImagePropertyAPNGUnclampedDelayTime, kCGImagePropertyAPNGDelayTime)
            ?? delay(
                kCGImagePropertyWebPDictionary, kCGImagePropertyWebPUnclampedDelayTime, kCGImagePropertyWebPDelayTime)
        // 零时长或损坏的帧不能形成空转循环。优先使用原始时长，避免系统把短帧统一放慢到 100 ms。
        guard let seconds, seconds.isFinite, seconds > 0 else { return .milliseconds(100) }
        return .seconds(max(seconds, 1.0 / 60))
    }

    /// CB-27、D-105：富文本中的图片。返回降采样后的图片和原图按分辨率换算的显示尺寸（pt）。
    func image(from data: Data, maximumPixelSize: Int) -> (CGImage, CGSize)? {
        guard !Task.isCancelled else { return nil }
        let context = acquireContext()
        let result = autoreleasepool { () -> (CGImage, CGSize)? in
            guard
                let source = CGImageSourceCreateWithData(
                    data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
                let (image, pixelSize, properties) = decode(
                    source, maximumPixelSize: maximumPixelSize, context: context),
                let pixelSize
            else { return nil }
            let dpi = (properties?[kCGImagePropertyDPIWidth] as? Double).flatMap { $0 > 0 ? $0 : nil } ?? 72
            let orientation = properties?[kCGImagePropertyOrientation] as? Int32 ?? 1
            let size = CGSize(width: pixelSize.width * 72 / dpi, height: pixelSize.height * 72 / dpi)
            // EXIF 方向 5–8 旋转了 90°，解码后的图片宽高互换。
            return (image, orientation >= 5 ? CGSize(width: size.height, height: size.width) : size)
        }
        context.clearCaches()
        return result
    }

    private func decode(
        for item: Item, in database: AppDatabase, fileURL: URL?, maximumPixelSize: Int, context: CIContext
    ) -> Thumbnail? {
        guard !Task.isCancelled else { return nil }
        let source: CGImageSource?
        var hasAlternatives = false
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        if let fileURL {
            // D-11：只在进程内读取原图，不把库路径交给系统预览或其他 App。
            source = CGImageSourceCreateWithURL(fileURL as CFURL, options)
        } else {
            // 只读第一份图片数据。若同一项还有可能是动图的格式，播放时再读，不改变静态封面和粘贴顺序。
            let first = try? database.withRepresentationSnapshot(of: item.id, inlineByteLimit: 0) {
                _, metadata, load -> (data: Data?, hasAlternatives: Bool) in
                guard let first = metadata.first(where: { UTType($0.type)?.conforms(to: .image) == true })
                else { return (nil, false) }
                let alternate = metadata.contains {
                    $0.itemIndex == first.itemIndex && $0.position != first.position
                        && Self.animationCandidates.contains($0.type)
                }
                return (try load(first.itemIndex, first.position), alternate)
            }
            guard let first, let data = first.data else { return nil }
            hasAlternatives = first.hasAlternatives
            source = CGImageSourceCreateWithData(data as CFData, options)
        }
        guard let source, let (image, size, _) = decode(source, maximumPixelSize: maximumPixelSize, context: context)
        else { return nil }
        return (image, size, hasAlternatives || isAnimated(source))
    }

    private func decode(
        _ source: CGImageSource, at index: Int = 0, maximumPixelSize: Int, context: CIContext
    ) -> (image: CGImage, pixelSize: CGSize?, properties: [CFString: Any]?)? {
        guard !Task.isCancelled else { return nil }
        let properties = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any]
        let width = properties?[kCGImagePropertyPixelWidth] as? Int
        let height = properties?[kCGImagePropertyPixelHeight] as? Int
        let depth = properties?[kCGImagePropertyDepth] as? Int ?? 8
        var pixelLimit = maximumPixelSize
        if maximumPixelSize > PreviewLoader.thumbnailPixelSize, let width, let height, width > 0, height > 0 {
            let pixelBudget: Double = depth > 8 ? 3_500_000 : 7_000_000
            let scale = min(1, sqrt(pixelBudget / (Double(width) * Double(height))))
            pixelLimit = min(pixelLimit, max(1, Int(Double(max(width, height)) * scale)))
        }
        // 先用格式自身的 2/4/8 倍降采样减少解码工作；不支持的格式由 Core Image 按输出尺寸渲染。
        let longestEdge = max(width ?? 0, height ?? 0)
        let subsample = [8, 4, 2].first { longestEdge / $0 >= pixelLimit } ?? 1
        guard
            let original = CGImageSourceCreateImageAtIndex(
                source, index,
                [
                    kCGImageSourceShouldCache: false,
                    kCGImageSourceShouldCacheImmediately: false,
                    kCGImageSourceShouldAllowFloat: false,
                    kCGImageSourceSubsampleFactor: subsample,
                ] as CFDictionary)
        else { return nil }
        let orientation = properties?[kCGImagePropertyOrientation] as? Int32 ?? 1
        let input = CIImage(cgImage: original).oriented(forExifOrientation: orientation)
        let extent = input.extent
        guard extent.width > 0, extent.height > 0, !extent.isInfinite, !extent.isNull else { return nil }
        let scale = min(1, CGFloat(pixelLimit) / max(extent.width, extent.height))
        let outputRect = CGRect(
            x: 0, y: 0, width: max(1, floor(extent.width * scale)), height: max(1, floor(extent.height * scale)))
        let scaled =
            input
            .transformed(by: CGAffineTransform(translationX: -extent.minX, y: -extent.minY))
            .transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let colorSpace =
            original.colorSpace.flatMap { $0.model == .rgb ? $0 : nil }
            ?? CGColorSpace(name: CGColorSpace.sRGB)!
        guard !Task.isCancelled,
            let thumbnail = context.createCGImage(
                scaled, from: outputRect, format: depth > 8 ? .RGBA16 : .RGBA8,
                colorSpace: colorSpace, deferred: false)
        else { return nil }
        return (thumbnail, width.flatMap { width in height.map { CGSize(width: width, height: $0) } }, properties)
    }
}

/// 磁盘 LZ4 无损缩略图缓存（存于 `AppPaths.thumbnails`，受设置 → 存储管理与一键清理缓存管辖）：
/// - 仅缓存非文件类图片条目（剪贴板图片及其钉住副本），以 `<hashPrefix>-<pixelSize>.wthumb` 命名；
/// - 写盘与对账清理全部串行在同一 actor，写盘前后均按 `item.id` 重查数据库，彻底杜绝写盘与删除/标敏感竞态；
/// - 对账清理按现存有效、未删除、非敏感条目的 `contentHash` 保留对应文件，其余及崩溃遗留 `.tmp` 全部删除。
actor DiskThumbnailCache {
    static let shared = DiskThumbnailCache()

    struct Key: Sendable {
        let contentHash: String
        let filename: String
    }

    private nonisolated static let magic: UInt32 = 0x3148_5457  // "WTH1"
    private nonisolated static let headerFieldCount = 11
    private nonisolated static let headerByteCount = headerFieldCount * MemoryLayout<UInt32>.size
    private nonisolated static let maxICCBytes = 2 * 1_024 * 1_024
    private nonisolated static let maxDiskBytes: Int64 = 64 * 1_024 * 1_024
    private nonisolated static let targetDiskBytes: Int64 = 48 * 1_024 * 1_024
    private nonisolated static let touchInterval: TimeInterval = 3_600
    private nonisolated static let sRGBColorSpace = CGColorSpace(name: CGColorSpace.sRGB)!

    private var writesSincePrune = 0

    nonisolated static func key(for item: Item, maximumPixelSize: Int) -> Key? {
        guard !item.isFile, item.kind == .image, maximumPixelSize <= PreviewLoader.thumbnailPixelSize,
            !item.isSensitive, item.deletedAt == nil,
            let contentHash = item.contentHash, !contentHash.isEmpty
        else { return nil }
        return Key(contentHash: contentHash, filename: "\(hashPrefix(contentHash))-\(maximumPixelSize).wthumb")
    }

    nonisolated static func load(named filename: String, in directory: URL) -> (CGImage, CGSize?)? {
        let url = directory.appending(path: filename)
        guard let fileData = try? Data(contentsOf: url, options: .mappedIfSafe),
            fileData.count > headerByteCount
        else { return nil }
        let decoded: (CGImage, CGSize?)? = fileData.withUnsafeBytes { raw -> (CGImage, CGSize?)? in
            guard let base = raw.baseAddress else { return nil }
            func field(_ index: Int) -> UInt32 {
                UInt32(littleEndian: base.loadUnaligned(fromByteOffset: index * 4, as: UInt32.self))
            }
            guard field(0) == magic else { return nil }
            let width = Int(field(1))
            let height = Int(field(2))
            let origWidth = Int(field(3))
            let origHeight = Int(field(4))
            let bitsPerComponent = Int(field(5))
            let bitsPerPixel = Int(field(6))
            let bytesPerRow = Int(field(7))
            let bitmapInfoRaw = field(8)
            let iccLength = Int(field(9))
            let uncompressedSize = Int(field(10))
            guard width > 0, width <= 2_048, height > 0, height <= 2_048,
                bitsPerComponent == 8 || bitsPerComponent == 16,
                bitsPerPixel == 32 || bitsPerPixel == 64,
                bytesPerRow >= width * (bitsPerPixel / 8),
                uncompressedSize == bytesPerRow * height,
                uncompressedSize <= 32 * 1_024 * 1_024,
                iccLength >= 0, iccLength <= maxICCBytes,
                headerByteCount + iccLength < fileData.count
            else { return nil }

            let colorSpace: CGColorSpace
            if iccLength > 0 {
                let iccSlice = Data(bytes: base.advanced(by: headerByteCount), count: iccLength)
                colorSpace = CGColorSpace(iccData: iccSlice as CFData) ?? sRGBColorSpace
            } else {
                colorSpace = sRGBColorSpace
            }

            let compressedOffset = headerByteCount + iccLength
            let compressedCount = fileData.count - compressedOffset
            var pixels = Data(count: uncompressedSize)
            let decodedCount = pixels.withUnsafeMutableBytes { dstRaw -> Int in
                guard let dst = dstRaw.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return 0 }
                let src = base.advanced(by: compressedOffset).assumingMemoryBound(to: UInt8.self)
                return compression_decode_buffer(dst, uncompressedSize, src, compressedCount, nil, COMPRESSION_LZ4)
            }
            guard decodedCount == uncompressedSize,
                let provider = CGDataProvider(data: pixels as CFData),
                let image = CGImage(
                    width: width, height: height, bitsPerComponent: bitsPerComponent, bitsPerPixel: bitsPerPixel,
                    bytesPerRow: bytesPerRow, space: colorSpace, bitmapInfo: CGBitmapInfo(rawValue: bitmapInfoRaw),
                    provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
            else { return nil }

            let pixelSize: CGSize? =
                (origWidth > 0 && origHeight > 0) ? CGSize(width: origWidth, height: origHeight) : nil
            return (image, pixelSize)
        }
        if decoded != nil {
            // 超过 1 小时未更新修改时间时刷新一次，使容量淘汰近似 LRU 而非 FIFO。
            if let modified = (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?
                .contentModificationDate,
                Date.now.timeIntervalSince(modified) > touchInterval
            {
                try? FileManager.default.setAttributes([.modificationDate: Date.now], ofItemAtPath: url.path)
            }
        }
        return decoded
    }

    func store(
        itemID: Item.ID, key: Key, image: CGImage, pixelSize: CGSize?,
        in directory: URL, database: AppDatabase
    ) {
        // CB-15、D-36：写盘前核对条目仍有效、未删除、非敏感且内容哈希一致。
        guard (try? database.isImageEligibleForDiskThumbnail(id: itemID, contentHash: key.contentHash)) == true else {
            return
        }
        guard let provider = image.dataProvider, let pixelCFData = provider.data else { return }
        let pixelData = pixelCFData as Data
        let uncompressedSize = image.bytesPerRow * image.height
        guard uncompressedSize > 0, uncompressedSize <= 32 * 1_024 * 1_024, pixelData.count >= uncompressedSize else {
            return
        }

        let iccData: Data
        if let space = image.colorSpace, space.name != CGColorSpace.sRGB, let icc = space.copyICCData() {
            let rawICC = icc as Data
            // 超过读取上限的 ICC 直接跳过写盘，避免写入无法读回的缓存文件。
            guard rawICC.count <= Self.maxICCBytes else { return }
            iccData = rawICC
        } else {
            iccData = Data()
        }

        // LZ4 最坏情况下输出不超过输入 + 少量头，额外留 1/16 + 64 字节余量。
        let dstCapacity = uncompressedSize + (uncompressedSize / 16) + 64
        var compressed = Data(count: dstCapacity)
        let compressedCount = pixelData.withUnsafeBytes { srcRaw -> Int in
            guard let src = srcRaw.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return 0 }
            return compressed.withUnsafeMutableBytes { dstRaw -> Int in
                guard let dst = dstRaw.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return 0 }
                return compression_encode_buffer(dst, dstCapacity, src, uncompressedSize, nil, COMPRESSION_LZ4)
            }
        }
        guard compressedCount > 0 else { return }
        compressed.count = compressedCount

        var payload = Data(capacity: Self.headerByteCount + iccData.count + compressedCount)
        let header: [UInt32] = [
            Self.magic,
            UInt32(image.width),
            UInt32(image.height),
            UInt32(max(0, Int(pixelSize?.width ?? 0))),
            UInt32(max(0, Int(pixelSize?.height ?? 0))),
            UInt32(image.bitsPerComponent),
            UInt32(image.bitsPerPixel),
            UInt32(image.bytesPerRow),
            image.bitmapInfo.rawValue,
            UInt32(iccData.count),
            UInt32(uncompressedSize),
        ]
        for value in header {
            var le = value.littleEndian
            withUnsafeBytes(of: &le) { payload.append(contentsOf: $0) }
        }
        payload.append(iccData)
        payload.append(compressed)

        let manager = FileManager.default
        try? manager.createDirectory(
            at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)

        let target = directory.appending(path: key.filename)
        let temp = directory.appending(path: ".\(UUID().uuidString).tmp")
        guard manager.createFile(atPath: temp.path, contents: payload, attributes: [.posixPermissions: 0o600]) else {
            return
        }
        if rename(temp.path, target.path) != 0 {
            try? manager.removeItem(at: temp)
            return
        }
        // 落盘后再次核对：若编码/写盘期间条目被删除或标为敏感，立即删除刚写出的文件。
        if (try? database.isImageEligibleForDiskThumbnail(id: itemID, contentHash: key.contentHash)) != true {
            try? manager.removeItem(at: target)
            return
        }

        writesSincePrune += 1
        if writesSincePrune >= 32 {
            writesSincePrune = 0
            pruneIfNeeded(in: directory)
        }
    }

    /// 对账式清理：按现存未删除、非敏感图片条目的 `contentHash` 保留对应 `.wthumb`，其余文件与遗留 `.tmp` 全部移除，
    /// 并同步执行 64 MiB 容量上限淘汰。
    func reconcile(in directory: URL, database: AppDatabase) {
        let manager = FileManager.default
        guard
            let entries = try? manager.contentsOfDirectory(
                at: directory, includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey]),
            !entries.isEmpty
        else { return }
        guard let activeHashes = try? database.activeImageContentHashes() else { return }
        let keepPrefixes = Set(activeHashes.map(Self.hashPrefix))
        var total: Int64 = 0
        var kept: [(url: URL, size: Int64, modified: Date)] = []
        for entry in entries {
            let name = entry.lastPathComponent
            if name.hasSuffix(".tmp") {
                try? manager.removeItem(at: entry)
                continue
            }
            guard name.hasSuffix(".wthumb"),
                let separator = name.firstIndex(of: "-"),
                keepPrefixes.contains(String(name[..<separator]))
            else {
                if name.hasSuffix(".wthumb") {
                    try? manager.removeItem(at: entry)
                }
                continue
            }
            let values = try? entry.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
            let size = Int64(values?.fileSize ?? 0)
            let modified = values?.contentModificationDate ?? .distantPast
            total += size
            kept.append((entry, size, modified))
        }
        evictIfOverBudget(kept, total: total, manager: manager)
    }

    private func pruneIfNeeded(in directory: URL) {
        let manager = FileManager.default
        let keys: [URLResourceKey] = [.fileSizeKey, .contentModificationDateKey]
        guard let entries = try? manager.contentsOfDirectory(at: directory, includingPropertiesForKeys: keys) else {
            return
        }
        var total: Int64 = 0
        var files: [(url: URL, size: Int64, modified: Date)] = []
        for entry in entries {
            let name = entry.lastPathComponent
            if name.hasSuffix(".tmp") {
                // 只清掉超过 5 分钟的遗留临时文件，不误删正在写入的文件。
                if let modified = (try? entry.resourceValues(forKeys: [.contentModificationDateKey]))?
                    .contentModificationDate,
                    Date.now.timeIntervalSince(modified) > 300
                {
                    try? manager.removeItem(at: entry)
                }
                continue
            }
            guard name.hasSuffix(".wthumb") else { continue }
            let values = try? entry.resourceValues(forKeys: Set(keys))
            let size = Int64(values?.fileSize ?? 0)
            let modified = values?.contentModificationDate ?? .distantPast
            total += size
            files.append((entry, size, modified))
        }
        evictIfOverBudget(files, total: total, manager: manager)
    }

    private func evictIfOverBudget(
        _ files: [(url: URL, size: Int64, modified: Date)], total: Int64, manager: FileManager
    ) {
        guard total > Self.maxDiskBytes else { return }
        var remaining = total
        for file in files.sorted(by: { $0.modified < $1.modified }) {
            guard remaining > Self.targetDiskBytes else { break }
            try? manager.removeItem(at: file.url)
            remaining -= file.size
        }
    }

    nonisolated static func hashPrefix(_ contentHash: String) -> String {
        let digest = SHA256.hash(data: Data("clip:\(contentHash)".utf8))
        return String(ContentFingerprint.hex(digest).prefix(32))
    }
}

/// D-95：O(1) 双向链表 LRU 图片缓存。插入完成后持有的解码字节数不超过预算；
/// 可见视图和正在解码的任务另有持有，不把这里的预算表述为整个进程的内存上限。
private final class ImageCache {
    private final class Node {
        let key: String
        let image: PreviewLoader.Image
        weak var prev: Node?
        var next: Node?

        init(key: String, image: PreviewLoader.Image) {
            self.key = key
            self.image = image
        }
    }

    private let byteLimit: Int
    private let countLimit: Int
    private var nodes: [String: Node] = [:]
    private var head: Node?
    private var tail: Node?
    private var bytes = 0

    init(byteLimit: Int, countLimit: Int) {
        self.byteLimit = byteLimit
        self.countLimit = countLimit
    }

    var statistics: PreviewLoader.CacheStatistics { .init(bytes: bytes, count: nodes.count) }

    func image(for key: String) -> PreviewLoader.Image? {
        guard let node = nodes[key] else { return nil }
        moveToHead(node)
        return node.image
    }

    func insert(_ image: PreviewLoader.Image, for key: String) {
        if let old = nodes.removeValue(forKey: key) {
            bytes -= old.image.decodedByteCount
            unlink(old)
        }
        let cost = image.decodedByteCount
        guard cost > 0, cost <= byteLimit else { return }
        while bytes > byteLimit - cost || nodes.count >= countLimit {
            guard let oldest = tail else { break }
            bytes -= oldest.image.decodedByteCount
            nodes.removeValue(forKey: oldest.key)
            unlink(oldest)
        }
        let node = Node(key: key, image: image)
        nodes[key] = node
        insertAtHead(node)
        bytes += cost
    }

    func removeAll() {
        var current = head
        while let node = current {
            let next = node.next
            node.prev = nil
            node.next = nil
            current = next
        }
        head = nil
        tail = nil
        nodes.removeAll()
        bytes = 0
    }

    private func insertAtHead(_ node: Node) {
        node.prev = nil
        node.next = head
        head?.prev = node
        head = node
        if tail == nil { tail = node }
    }

    private func moveToHead(_ node: Node) {
        guard head !== node else { return }
        unlink(node)
        insertAtHead(node)
    }

    private func unlink(_ node: Node) {
        let prev = node.prev
        let next = node.next
        if let prev { prev.next = next } else { head = next }
        if let next { next.prev = prev } else { tail = prev }
        node.prev = nil
        node.next = nil
    }
}

/// `NSCache` 只能保存类的实例；使用具体的非泛型 `nonisolated` 类，避免默认 MainActor 隔离下泛型 `deinit` 在 macOS 14 Release 全模块优化中触发编译器崩溃。
private nonisolated final class CachedAttributedString {
    let value: AttributedString
    init(_ value: AttributedString) { self.value = value }
}

private nonisolated final class CachedOptionalAttributedString {
    let value: AttributedString?
    init(_ value: AttributedString?) { self.value = value }
}
