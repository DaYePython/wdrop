import AppKit
import CoreVideo
import VisionKit

/// SH-12、D-111：在「查看」的图片上直接选择和复制文字，用系统的实况文本（VisionKit）在本机识别。
/// 只识别当前显示的图片，结果随图片释放，不写数据库；搜索用的文字识别（SE-07）另走 `TextRecognizer`。
final class ImageTextSelection: NSObject, ImageAnalysisOverlayViewDelegate {
    /// 用方向键快速切换图片时，不为一闪而过的图片启动识别：已经开始的识别无法中途停止。
    private static let delay = Duration.milliseconds(200)
    /// 正在运行的识别。同时只运行一个，快速翻图时不会有多张大图的识别一起占着内存。
    private static var running: Task<Void, Never>?
    /// 用过的选择层留给下一张图片。系统每创建一个，内部就有一组视图不再释放（约 2 MiB），不能每张图片新建。
    private static var spareOverlay: ImageAnalysisOverlayView?
    #if DEBUG
        private(set) static var finishedRecognitionCount = 0
        private(set) static var activeRecognitionCount = 0
        private(set) static var peakRecognitionCount = 0
    #endif

    private weak var imageView: PannablePreviewImageView?
    private weak var source: NSImage?
    private var recognition: Task<Void, Never>?
    /// 换图后加一，晚到的识别结果据此丢弃。
    private var generation = 0
    /// 识别到文字后才加上，没有文字的图片保持原来的视图结构。
    private(set) var overlay: ImageAnalysisOverlayView?
    private var cursorTracking: NSTrackingArea?
    /// 图片上有没有可以选择的文字，变化时通知底部的胶囊。
    var onAvailabilityChange: ((Bool) -> Void)?

    /// 关闭后整张图片恢复拖动平移，识别结果保留，可以随时再打开。
    var isEnabled = true {
        didSet {
            guard isEnabled != oldValue, let overlay else { return }
            if !isEnabled {
                overlay.resetSelection()
                returnFocusToImage()
            }
            overlay.isHidden = !isEnabled
        }
    }

    init(imageView: PannablePreviewImageView) {
        self.imageView = imageView
        super.init()
    }

    isolated deinit { recognition?.cancel() }

    /// 在后台识别一张静态图片，直接用已经解码的预览图，不再读取原图。同一张图片只识别一次。
    func recognize(_ image: NSImage) {
        guard source !== image else { return }
        reset()
        guard ImageAnalyzer.isSupported else { return }
        source = image
        recognition = Task { [weak self] in
            try? await Task.sleep(for: Self.delay)
            while !Task.isCancelled, let running = Self.running { await running.value }
            // 等待期间不持有图片，轮到时再取。
            guard !Task.isCancelled,
                let bitmap = self?.source?.cgImage(forProposedRect: nil, context: nil, hints: nil)
            else { return }
            self?.analyze(bitmap)
        }
    }

    private func analyze(_ bitmap: CGImage) {
        let generation = generation
        Self.running = Task { [weak self] in
            #if DEBUG
                Self.activeRecognitionCount += 1
                Self.peakRecognitionCount = max(Self.peakRecognitionCount, Self.activeRecognitionCount)
            #endif
            defer {
                Self.running = nil
                #if DEBUG
                    Self.activeRecognitionCount -= 1
                    Self.finishedRecognitionCount += 1
                #endif
            }
            let analysis = await Self.analysis(of: bitmap)
            guard let self, generation == self.generation, let analysis, analysis.hasResults(for: .text) else { return }
            show(analysis)
        }
    }

    /// 只识别文字，不识别二维码，也不用需要联网的视觉查询（D-13）。语言由系统自动判断。
    @concurrent
    private nonisolated static func analysis(of image: CGImage) async -> sending ImageAnalysis? {
        guard let buffer = pixelBuffer(from: image) else { return nil }
        return try? await ImageAnalyzer().analyze(
            buffer, orientation: .up, configuration: ImageAnalyzer.Configuration(.text))
    }

    /// D-95：直接把 `CGImage` 交给识别或整张画进缓冲区，系统都会留住最近约 32 份整图大小的转换结果，累计可达数百 MiB。
    /// 分条画进像素缓冲区，每份很小，占用不随看过的图片增加。
    /// 透明的地方垫中灰色：垫黑色认不出黑字，垫白色认不出白字。
    private nonisolated static func pixelBuffer(from image: CGImage) -> CVPixelBuffer? {
        var buffer: CVPixelBuffer?
        let attributes = [kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary] as CFDictionary
        CVPixelBufferCreate(nil, image.width, image.height, kCVPixelFormatType_32BGRA, attributes, &buffer)
        guard let buffer, CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else { return nil }
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard
            let context = CGContext(
                data: CVPixelBufferGetBaseAddress(buffer), width: image.width, height: image.height,
                bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(buffer),
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        context.setFillColor(CGColor(gray: 0.5, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: image.width, height: image.height))
        for top in stride(from: 0, to: image.height, by: 64) {
            autoreleasepool {
                let height = min(64, image.height - top)
                // 裁剪的原点在左上角，画布的原点在左下角。
                guard let strip = image.cropping(to: CGRect(x: 0, y: top, width: image.width, height: height))
                else { return }
                context.draw(
                    strip, in: CGRect(x: 0, y: image.height - top - height, width: image.width, height: height))
            }
        }
        return buffer
    }

    /// 换图和关闭窗口时调用。系统不会因为图片变化清除旧的识别结果，留着会选到上一张图片的文字。
    func reset() {
        recognition?.cancel()
        recognition = nil
        generation &+= 1
        source = nil
        guard let overlay else { return }
        returnFocusToImage()
        overlay.resetSelection()
        overlay.analysis = nil
        overlay.delegate = nil
        if let cursorTracking { overlay.removeTrackingArea(cursorTracking) }
        cursorTracking = nil
        overlay.removeFromSuperview()
        self.overlay = nil
        Self.spareOverlay = overlay
        onAvailabilityChange?(false)
    }

    func clearSelection() {
        if let overlay, overlay.hasActiveTextSelection { overlay.resetSelection() }
    }

    private func show(_ analysis: ImageAnalysis) {
        guard let imageView else { return }
        let overlay = Self.spareOverlay ?? ImageAnalysisOverlayView()
        Self.spareOverlay = nil
        overlay.frame = imageView.bounds
        overlay.autoresizingMask = [.width, .height]
        overlay.delegate = self
        overlay.preferredInteractionTypes = .textSelection
        // 系统自带的实况文本按钮会和底部胶囊重复。
        overlay.isSupplementaryInterfaceHidden = true
        let tracking = NSTrackingArea(
            rect: .zero, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect], owner: self)
        overlay.addTrackingArea(tracking)
        cursorTracking = tracking
        overlay.analysis = analysis
        overlay.isHidden = !isEnabled
        imageView.addSubview(overlay)
        self.overlay = overlay
        onAvailabilityChange?(true)
    }

    /// 选择文字后焦点在覆盖层上。覆盖层隐藏或移除前把焦点还给滚动视图，缩放快捷键才继续有效。
    private func returnFocusToImage() {
        guard let overlay, let window = overlay.window, let scroll = imageView?.enclosingScrollView,
            (window.firstResponder as? NSView)?.isDescendant(of: overlay) == true
        else { return }
        window.makeFirstResponder(scroll)
    }

    /// `hasText(at:)` 的坐标原点在左上角，而覆盖层自己的坐标不翻转，要先换算。
    func hasText(atWindowPoint location: NSPoint) -> Bool {
        guard let overlay else { return false }
        let point = overlay.convert(location, from: nil)
        return overlay.hasText(at: NSPoint(x: point.x, y: overlay.bounds.height - point.y))
    }

    /// 系统只在移到文字上时换成文字光标，移开后不恢复，由这里换回图片的光标。
    @objc(mouseMoved:) func mouseMoved(_ event: NSEvent) {
        guard let overlay, let imageView, let frameView = event.window?.contentView?.superview else { return }
        guard let hit = frameView.hitTest(event.locationInWindow), hit.isDescendant(of: overlay) else {
            // 图片延伸到标题栏和底部胶囊下面，移到这些控件上时用箭头。
            NSCursor.arrow.set()
            return
        }
        (hasText(atWindowPoint: event.locationInWindow) ? .iBeam : imageView.panCursor).set()
    }

    // MARK: - ImageAnalysisOverlayViewDelegate

    /// 只在文字上开始选择。空白处的按下沿响应链交给图片，照常平移和双击缩放。
    func overlayView(
        _ overlayView: ImageAnalysisOverlayView, shouldBeginAt point: CGPoint,
        forAnalysisType analysisType: ImageAnalysisOverlayView.InteractionTypes
    ) -> Bool {
        overlayView.hasText(at: point)
    }

    func overlayView(
        _ overlayView: ImageAnalysisOverlayView, shouldShowMenuForEvent event: NSEvent, atPoint point: CGPoint
    ) -> Bool {
        overlayView.hasText(at: point)
    }

    /// 系统菜单中的「拷贝图像」「共享图像」用的是缩小后的预览图，不是原图，去掉以免误用。
    func overlayView(
        _ overlayView: ImageAnalysisOverlayView, updatedMenuFor menu: NSMenu, for event: NSEvent, at point: CGPoint
    ) -> NSMenu {
        let imageTags = [
            ImageAnalysisOverlayView.MenuTag.copyImage, ImageAnalysisOverlayView.MenuTag.shareImage,
            ImageAnalysisOverlayView.MenuTag.copySubject, ImageAnalysisOverlayView.MenuTag.shareSubject,
        ]
        for item in menu.items where imageTags.contains(item.tag) { menu.removeItem(item) }
        while let last = menu.items.last, last.isSeparatorItem { menu.removeItem(last) }
        return menu
    }
}
