import AppKit
import Observation
import SwiftUI

#if WDROP_GPUI
    // GPUI owns frame decoding and playback. Both hosts use the same AppKit and VisionKit canvas.
    typealias AnimatedPreviewImageView = NSImageView
#else
    import Core

    /// SH-12：使用 AppKit 原生滚动和捏合缩放，播放时沿用封面的画布尺寸。
    struct ZoomableImageView: NSViewRepresentable {
        let image: PreviewLoader.Image
        let item: Item
        let previews: PreviewLoader
        let maximumPixelSize: Int

        func makeNSView(context: Context) -> ImagePreviewCanvas { ImagePreviewCanvas(image: image.image) }

        func updateNSView(_ view: ImagePreviewCanvas, context: Context) {
            view.setImage(image.image)
            if image.mayAnimate {
                view.scrollView.imageView.configure(
                    image: image.image, item: item, previews: previews, maximumPixelSize: maximumPixelSize)
            } else {
                view.scrollView.imageView.textSelection.recognize(image.image)
            }
        }

        static func dismantleNSView(_ view: ImagePreviewCanvas, coordinator: ()) {
            view.scrollView.imageView.textSelection.reset()
            view.scrollView.imageView.resetPlayback()
            view.scrollView.onZoom = nil
        }
    }
#endif

final class ImagePreviewCanvas: NSView {
    let scrollView = ImagePreviewScrollView()
    private let checkerboard = CheckerboardBackgroundView()
    private let zoomState = ImagePreviewControls.State()
    private var textSelection: ImageTextSelection { scrollView.imageView.textSelection }
    private var pluginTextToggle: (() -> Bool)?

    init(image: NSImage) {
        super.init(frame: .zero)
        checkerboard.isHidden = true
        checkerboard.setAccessibilityElement(false)
        // SH-12：操作提示仅供 VoiceOver 读取，图片区域悬停时不显示大块浮层。
        scrollView.setAccessibilityHelp(String(localized: "Pinch to zoom. Scroll to pan; use the mouse wheel to zoom."))
        // SH-12、U-05：上下胶囊共用 SwiftUI 的原生玻璃，支持点击百分比切 100% 及透明棋盘格背景切换。
        let controls = NSHostingView(
            rootView: ImagePreviewControls(
                state: zoomState,
                onZoomOut: { [weak self] in self?.scrollView.zoom(by: 0.8) },
                onZoomIn: { [weak self] in self?.scrollView.zoom(by: 1.25) },
                onToggleActualSize: { [weak self] in self?.scrollView.toggleActualSize() },
                onFit: { [weak self] in self?.scrollView.zoomToFit() },
                onToggleCheckerboard: { [weak self] in self?.toggleCheckerboard() },
                onToggleTextSelection: { [weak self] in self?.toggleTextSelection() }))
        controls.sizingOptions = [.intrinsicContentSize]
        controls.clipsToBounds = false
        for view in [checkerboard, scrollView, controls] {
            view.translatesAutoresizingMaskIntoConstraints = false
            addSubview(view)
        }
        NSLayoutConstraint.activate([
            checkerboard.topAnchor.constraint(equalTo: topAnchor),
            checkerboard.leadingAnchor.constraint(equalTo: leadingAnchor),
            checkerboard.trailingAnchor.constraint(equalTo: trailingAnchor),
            checkerboard.bottomAnchor.constraint(equalTo: bottomAnchor),
            scrollView.topAnchor.constraint(equalTo: topAnchor),
            scrollView.leadingAnchor.constraint(equalTo: leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: trailingAnchor),
            scrollView.bottomAnchor.constraint(equalTo: bottomAnchor),
            controls.heightAnchor.constraint(equalToConstant: 48),
            controls.centerXAnchor.constraint(equalTo: centerXAnchor),
            controls.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -20),
        ])
        scrollView.onZoom = { [weak zoomState] zoom in
            guard let zoomState else { return }
            // 工具栏只展示整数百分比，避免 120Hz 捏合缩放时浮点微抖触发不必要的 SwiftUI 重排。
            if Int((zoom * 100).rounded()) != Int((zoomState.magnification * 100).rounded()) {
                zoomState.magnification = zoom
            }
        }
        textSelection.onAvailabilityChange = { [weak zoomState] in zoomState?.hasSelectableText = $0 }
        setImage(image)
    }

    private func toggleCheckerboard() {
        zoomState.showsCheckerboard.toggle()
        checkerboard.isHidden = !zoomState.showsCheckerboard
    }

    /// D-111：整屏都是文字的图片没有空白处可拖，关掉文字选择后恢复拖动平移。
    func toggleTextSelection() {
        if let pluginTextToggle {
            zoomState.selectsText = pluginTextToggle()
            return
        }
        textSelection.isEnabled.toggle()
        zoomState.selectsText = textSelection.isEnabled
    }

    func setPluginTextSelection(toggle: @escaping () -> Bool) {
        pluginTextToggle = toggle
        zoomState.hasSelectableText = true
        zoomState.selectsText = true
    }

    func clearPluginTextSelection() {
        pluginTextToggle = nil
        zoomState.hasSelectableText = false
        zoomState.selectsText = false
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func setImage(_ image: NSImage) {
        #if !WDROP_GPUI
            guard scrollView.imageView.poster !== image else { return }
            scrollView.imageView.resetPlayback()
        #endif
        textSelection.reset()
        // SH-12：直接重用已解码的位图，不为每种放大比例额外缓存一张图。
        image.cacheMode = .never
        scrollView.imageView.image = image
        scrollView.imageView.frame = NSRect(origin: .zero, size: image.size)
        scrollView.zoomToFit()
    }
}

/// SH-12、U-05：原生控件与顶部共用玻璃背景；只观察缩放比例和各个开关，不重复持有图片。
private struct ImagePreviewControls: View {
    @Observable
    final class State {
        var magnification: CGFloat = 1
        var showsCheckerboard = false
        /// D-111：识别到文字后才显示「选择文本」按钮。
        var hasSelectableText = false
        var selectsText = true
    }

    let state: State
    let onZoomOut: () -> Void
    let onZoomIn: () -> Void
    let onToggleActualSize: () -> Void
    let onFit: () -> Void
    let onToggleCheckerboard: () -> Void
    let onToggleTextSelection: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 4) {
                Button(action: onZoomOut) {
                    SharedSymbolImage(name: "minus.magnifyingglass")
                        .padding(5)
                        .frame(width: 32, height: 32)
                        .contentShape(.capsule)
                }
                .help(Text("Zoom Out"))
                .accessibilityLabel(Text("Zoom Out"))
                Button(action: onToggleActualSize) {
                    Text(Double(state.magnification), format: .percent.precision(.fractionLength(0)))
                        .monospacedDigit()
                        .frame(width: 56, height: 32)
                        .contentShape(.capsule)
                }
                .help(Text("Actual Size"))
                .accessibilityLabel(Text("Zoom"))
                .accessibilityValue(
                    Text(Double(state.magnification), format: .percent.precision(.fractionLength(0))))
                Button(action: onZoomIn) {
                    SharedSymbolImage(name: "plus.magnifyingglass")
                        .padding(5)
                        .frame(width: 32, height: 32)
                        .contentShape(.capsule)
                }
                .help(Text("Zoom In"))
                .accessibilityLabel(Text("Zoom In"))
            }
            Divider()
                .frame(height: 18)
            Button(action: onFit) {
                Text("Fit to Window")
                    .frame(minWidth: 82, minHeight: 32)
                    .contentShape(.capsule)
            }
            .help(Text("Fit to Window"))
            Divider()
                .frame(height: 18)
            Button(action: onToggleCheckerboard) {
                SharedSymbolImage(name: "checkerboard.rectangle")
                    .foregroundStyle(
                        state.showsCheckerboard ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.primary)
                    )
                    .padding(5)
                    .frame(width: 32, height: 32)
                    .contentShape(.capsule)
            }
            .help(Text("Transparency Grid"))
            .accessibilityLabel(Text("Transparency Grid"))
            .accessibilityAddTraits(state.showsCheckerboard ? .isSelected : [])
            if state.hasSelectableText {
                Button(action: onToggleTextSelection) {
                    SharedSymbolImage(name: "text.viewfinder")
                        .foregroundStyle(
                            state.selectsText ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.primary)
                        )
                        .padding(5)
                        .frame(width: 32, height: 32)
                        .contentShape(.capsule)
                }
                .help(Text("Select Text"))
                .accessibilityLabel(Text("Select Text"))
                .accessibilityAddTraits(state.selectsText ? .isSelected : [])
            }
        }
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(.primary)
        .buttonStyle(.borderless)
        .controlSize(.regular)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background { QuickLookGlassSurface() }
        .fixedSize()
    }
}

/// U-05：深浅色自适应的原生透明棋盘格背景层，方便查看透明 PNG 图标与素材。
private final class CheckerboardBackgroundView: NSView {
    private static let tileSize: CGFloat = 10

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        updatePattern()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updatePattern()
    }

    private func updatePattern() {
        let isDark = effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
        let light = isDark ? NSColor(white: 0.24, alpha: 1) : NSColor(white: 0.96, alpha: 1)
        let dark = isDark ? NSColor(white: 0.17, alpha: 1) : NSColor(white: 0.86, alpha: 1)
        let side = Self.tileSize * 2
        let pattern = NSImage(size: NSSize(width: side, height: side), flipped: false) { rect in
            light.setFill()
            rect.fill()
            dark.setFill()
            NSRect(x: 0, y: 0, width: Self.tileSize, height: Self.tileSize).fill()
            NSRect(x: Self.tileSize, y: Self.tileSize, width: Self.tileSize, height: Self.tileSize).fill()
            return true
        }
        layer?.backgroundColor = NSColor(patternImage: pattern).cgColor
    }
}

/// SH-12：高精度滚动（触控板/Magic Mouse）保留系统平移，普通鼠标滚轮缩放。
final class ImagePreviewScrollView: NSScrollView {
    let imageView = PannablePreviewImageView()
    var onZoom: ((CGFloat) -> Void)?
    private(set) var fitsWindow = true
    private var previousSize = NSSize.zero
    private var showsPanCursor = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        contentView = CenteredImageClipView()
        drawsBackground = false
        // SH-12：画布已经延伸到标题区，不再由 AppKit 额外插入一段标题栏高度的滚动内边距。
        automaticallyAdjustsContentInsets = false
        borderType = .noBorder
        focusRingType = .none
        hasHorizontalScroller = true
        hasVerticalScroller = true
        autohidesScrollers = true
        scrollerStyle = .overlay
        allowsMagnification = true
        minMagnification = 0.01
        maxMagnification = 16
        imageView.imageScaling = .scaleProportionallyUpOrDown
        imageView.imageAlignment = .alignCenter
        imageView.isEditable = false
        documentView = imageView
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var acceptsFirstResponder: Bool { true }

    /// NSScrollView 默认把焦点转给文档视图；图片视图不接收焦点，焦点会落到窗口上，⌘+、⌘-、⌘0 就失效了。
    override func becomeFirstResponder() -> Bool { true }

    override func layout() {
        super.layout()
        guard bounds.size != previousSize else { return }
        previousSize = bounds.size
        if fitsWindow { zoomToFit() }
    }

    func zoomToFit() {
        fitsWindow = true
        let size = imageView.frame.size
        guard size.width > 0, size.height > 0, contentSize.width > 0, contentSize.height > 0 else { return }
        let factor = min((contentSize.width - 24) / size.width, (contentSize.height - 24) / size.height, 1)
        setMagnification(max(minMagnification, factor), centeredAt: NSPoint(x: size.width / 2, y: size.height / 2))
        onZoom?(magnification)
    }

    func zoom(by factor: CGFloat, at point: NSPoint? = nil) {
        fitsWindow = false
        let center = point ?? NSPoint(x: contentView.bounds.midX, y: contentView.bounds.midY)
        setMagnification(min(maxMagnification, max(minMagnification, magnification * factor)), centeredAt: center)
        onZoom?(magnification)
    }

    /// U-05：点击底部百分比在 100% 实际像素与适合窗口之间切换。
    func toggleActualSize() {
        if abs(magnification - 1) > 0.01 {
            fitsWindow = false
            let center = NSPoint(x: contentView.bounds.midX, y: contentView.bounds.midY)
            setMagnification(1, centeredAt: center)
            onZoom?(magnification)
        } else {
            zoomToFit()
        }
    }

    /// 图片有没有超出窗口、可以拖动的部分。
    var canPan: Bool {
        let visible = contentView.bounds.size
        return imageView.frame.width > visible.width + 0.5 || imageView.frame.height > visible.height + 0.5
    }

    /// SH-12：只在图片超出窗口的方向上平移，到边缘为止。`scroll(to:)` 自己不检查边界，要先按滚动范围限制。
    func pan(by distance: NSSize) {
        var bounds = contentView.bounds
        bounds.origin.x -= distance.width / magnification
        bounds.origin.y -= distance.height / magnification
        contentView.scroll(to: contentView.constrainBoundsRect(bounds).origin)
        reflectScrolledClipView(contentView)
    }

    /// 缩放和调整窗口大小后都会调用。能不能拖动变了，光标也跟着换。
    override func reflectScrolledClipView(_ clipView: NSClipView) {
        super.reflectScrolledClipView(clipView)
        guard canPan != showsPanCursor else { return }
        showsPanCursor = canPan
        window?.invalidateCursorRects(for: imageView)
    }

    override func magnify(with event: NSEvent) {
        fitsWindow = false
        super.magnify(with: event)
        onZoom?(magnification)
    }

    override func smartMagnify(with event: NSEvent) {
        if fitsWindow {
            zoom(by: 1 / magnification, at: contentView.convert(event.locationInWindow, from: nil))
        } else {
            zoomToFit()
        }
    }

    override func scrollWheel(with event: NSEvent) {
        if !event.hasPreciseScrollingDeltas || event.modifierFlags.contains(.option) {
            let delta = event.scrollingDeltaY
            guard delta != 0 else { return }
            let factor = exp(max(-1, min(1, delta * (event.hasPreciseScrollingDeltas ? 0.01 : 0.08))))
            zoom(by: factor, at: contentView.convert(event.locationInWindow, from: nil))
        } else {
            super.scrollWheel(with: event)
        }
    }

    override func keyDown(with event: NSEvent) {
        let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
        if modifiers.subtracting(.shift) == .command {
            switch event.charactersIgnoringModifiers {
            case "+", "=": zoom(by: 1.25)
            case "-": zoom(by: 0.8)
            case "0": zoomToFit()
            default: super.keyDown(with: event)
            }
        } else {
            super.keyDown(with: event)
        }
    }
}

/// SH-12：缩小的图片始终居中，放大后使用系统的滚动边界和滚动条。
private final class CenteredImageClipView: NSClipView {
    override func constrainBoundsRect(_ proposedBounds: NSRect) -> NSRect {
        var rect = super.constrainBoundsRect(proposedBounds)
        if let documentView {
            if rect.width > documentView.frame.width {
                rect.origin.x = (documentView.frame.width - rect.width) / 2
            }
            if rect.height > documentView.frame.height {
                rect.origin.y = (documentView.frame.height - rect.height) / 2
            }
        }
        return rect
    }
}

final class PannablePreviewImageView: AnimatedPreviewImageView {
    private var lastPoint: NSPoint?
    private(set) lazy var textSelection = ImageTextSelection(imageView: self)

    #if !WDROP_GPUI
        /// D-111：动图逐帧变化，不识别文字；播放前先标为可能是动图、实际只有一帧的图片照常识别。
        override func didConfirmStillImage(_ poster: NSImage) { textSelection.recognize(poster) }
    #endif

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    /// 图片完整显示时没有可以拖动的部分，不显示手形。
    var panCursor: NSCursor {
        (enclosingScrollView as? ImagePreviewScrollView)?.canPan == true ? .openHand : .arrow
    }

    override func resetCursorRects() { addCursorRect(bounds, cursor: panCursor) }

    override func mouseDown(with event: NSEvent) {
        guard let scroll = enclosingScrollView as? ImagePreviewScrollView else { return }
        // 文字上的按下由覆盖层处理，到这里的都是空白处：和系统一样取消选择。
        textSelection.clearSelection()
        window?.makeFirstResponder(scroll)
        if event.clickCount == 2 {
            lastPoint = nil
            scroll.smartMagnify(with: event)
        } else {
            lastPoint = event.locationInWindow
        }
    }

    override func mouseDragged(with event: NSEvent) {
        guard let scroll = enclosingScrollView as? ImagePreviewScrollView, let lastPoint else { return }
        let point = event.locationInWindow
        scroll.pan(by: NSSize(width: point.x - lastPoint.x, height: point.y - lastPoint.y))
        self.lastPoint = point
    }

    override func mouseUp(with event: NSEvent) { lastPoint = nil }
}
