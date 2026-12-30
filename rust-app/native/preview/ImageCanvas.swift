import AppKit
import VisionKit

private struct PluginTextWord: Decodable {
    let text: String
    let line: Int
    let left: CGFloat
    let top: CGFloat
    let width: CGFloat
    let height: CGFloat
}

private final class PluginTextSelectionView: NSView {
    private let words: [PluginTextWord]
    private var anchor: Int?
    private var selectedWords: ClosedRange<Int>?
    var isEnabled = true

    init(words: [PluginTextWord], frame: NSRect) {
        self.words = words
        super.init(frame: frame)
        autoresizingMask = [.width, .height]
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var acceptsFirstResponder: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        guard isEnabled, let selectedWords else { return }
        NSColor.systemBlue.withAlphaComponent(0.58).setFill()
        for index in selectedWords where words.indices.contains(index) {
            NSBezierPath(roundedRect: wordRect(words[index]), xRadius: 2, yRadius: 2).fill()
        }
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard isEnabled else { return nil }
        return words.contains { wordRect($0).contains(point) } ? self : nil
    }

    override func mouseDown(with event: NSEvent) {
        guard let index = wordIndex(at: convert(event.locationInWindow, from: nil)) else {
            selectedWords = nil
            needsDisplay = true
            return
        }
        anchor = index
        selectedWords = index...index
        window?.makeFirstResponder(self)
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {
        guard let anchor, let index = wordIndex(at: convert(event.locationInWindow, from: nil)) else { return }
        selectedWords = min(anchor, index)...max(anchor, index)
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        mouseDragged(with: event)
    }

    override func keyDown(with event: NSEvent) {
        guard event.modifierFlags.contains(.command) else { return super.keyDown(with: event) }
        switch event.charactersIgnoringModifiers?.lowercased() {
        case "a": selectAllWords()
        case "c": copySelection()
        default: break
        }
    }

    var hasActiveSelection: Bool {
        guard let selectedWords else { return false }
        return selectedWords.lowerBound != selectedWords.upperBound || !words[selectedWords.lowerBound].text.isEmpty
    }

    func selectAllWords() {
        guard !words.isEmpty else { return }
        anchor = words.startIndex
        selectedWords = words.startIndex...words.index(before: words.endIndex)
        needsDisplay = true
    }

    func copySelection() {
        guard let selectedWords, hasActiveSelection else { return }
        let selected = Array(words[selectedWords])
        var text = ""
        var previous: PluginTextWord?
        for word in selected {
            if let previous {
                if previous.line != word.line {
                    text.append("\n")
                } else if previous.text.last?.isASCII == true, word.text.first?.isASCII == true,
                    previous.text.last?.isLetterOrNumber == true, word.text.first?.isLetterOrNumber == true
                {
                    text.append(" ")
                }
            }
            text.append(word.text)
            previous = word
        }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private func wordIndex(at point: NSPoint) -> Int? {
        words.indices.first { wordRect(words[$0]).contains(point) }
    }

    private func wordRect(_ word: PluginTextWord) -> NSRect {
        NSRect(
            x: word.left * bounds.width,
            y: (1 - word.top - word.height) * bounds.height,
            width: max(1, word.width * bounds.width),
            height: max(1, word.height * bounds.height))
    }
}

private extension Character {
    var isLetterOrNumber: Bool { isLetter || isNumber }
}

// VisionKit's image analysis and text selection APIs are Swift-only. The Rust host owns
// the NSView and updates its NSImageView directly for animated frames.
private final class ImageCanvasHost: NSView {
    let canvas: ImagePreviewCanvas
    private var keyMonitor: Any?
    private let sheetCommand: (@convention(block) (UInt16) -> Void)?
    private let sourceImage: NSImage
    private var pluginSelection: PluginTextSelectionView?

    init(
        parent: NSView, image: NSImage, still: Bool, systemTextRecognition: Bool,
        sheetCommand: (@convention(block) (UInt16) -> Void)?
    ) {
        self.sheetCommand = sheetCommand
        sourceImage = image
        canvas = ImagePreviewCanvas(image: image)
        super.init(frame: parent.bounds)
        autoresizingMask = [.width, .height]
        canvas.frame = bounds
        canvas.autoresizingMask = [.width, .height]
        addSubview(canvas)
        parent.addSubview(self)
        window?.acceptsMouseMovedEvents = true
        window?.makeFirstResponder(canvas.scrollView)
        if still && systemTextRecognition { canvas.scrollView.imageView.textSelection.recognize(image) }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, let window = self.window, event.window === window else { return event }
            return handle(event, in: window) ? nil : event
        }
        if sheetCommand != nil {
            let center = NotificationCenter.default
            center.addObserver(self, selector: #selector(closed), name: NSWindow.willCloseNotification, object: window)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    @objc private func closed() { sheetCommand?(53) }
    // GPUI has no AppKit Edit menu to dispatch Copy and Select All to the overlay.
    private func handle(_ event: NSEvent, in window: NSWindow) -> Bool {
        let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
        let key = event.charactersIgnoringModifiers?.lowercased()
        if modifiers.subtracting(.shift) == .command, let key, ["+", "=", "-", "0"].contains(key) {
            canvas.scrollView.keyDown(with: event)
            return true
        }
        if modifiers == .command, key == "a" || key == "c" {
            let selection = canvas.scrollView.imageView.textSelection
            guard let responder = window.firstResponder as? NSView else { return true }
            let visionOverlay = selection.overlay
            let inVision = visionOverlay.map { responder.isDescendant(of: $0) } ?? false
            let inPlugin = pluginSelection.map { responder.isDescendant(of: $0) } ?? false
            let activeVisionSelection = inVision && (visionOverlay?.hasActiveTextSelection ?? false)
            let activePluginSelection = inPlugin && (pluginSelection?.hasActiveSelection ?? false)
            if key == "a" && (inVision || inPlugin) || activeVisionSelection || activePluginSelection {
                if inPlugin {
                    if key == "a" { pluginSelection?.selectAllWords() }
                    else { pluginSelection?.copySelection() }
                } else {
                    let action = key == "a" ? #selector(NSResponder.selectAll(_:)) : #selector(NSText.copy(_:))
                    if responder.responds(to: action) { NSApp.sendAction(action, to: responder, from: self) }
                }
            }
            return true
        }
        if modifiers.isEmpty && [49, 53].contains(event.keyCode) || modifiers == .command && key == "w" {
            if let sheetCommand { sheetCommand(53) } else { window.performClose(nil) }
            return true
        }
        if let sheetCommand, modifiers.isEmpty, [123, 124].contains(event.keyCode) {
            sheetCommand(event.keyCode)
            return true
        }
        return false
    }

    func setPluginWords(_ data: Data) {
        guard let words = try? JSONDecoder().decode([PluginTextWord].self, from: data), !words.isEmpty else {
            enableSystemTextSelection()
            return
        }
        pluginSelection?.removeFromSuperview()
        let overlay = PluginTextSelectionView(words: words, frame: canvas.scrollView.imageView.bounds)
        canvas.scrollView.imageView.addSubview(overlay)
        pluginSelection = overlay
        canvas.setPluginTextSelection { [weak self] in
            guard let overlay = self?.pluginSelection else { return false }
            overlay.isEnabled.toggle()
            return overlay.isEnabled
        }
    }

    func enableSystemTextSelection() {
        pluginSelection?.removeFromSuperview()
        pluginSelection = nil
        canvas.clearPluginTextSelection()
        canvas.scrollView.imageView.textSelection.recognize(sourceImage)
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil {
            if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
            keyMonitor = nil
            NotificationCenter.default.removeObserver(self)
            canvas.scrollView.imageView.textSelection.reset()
            pluginSelection?.removeFromSuperview()
            pluginSelection = nil
            canvas.scrollView.onZoom = nil
        }
        super.viewWillMove(toWindow: newWindow)
    }
}

@_cdecl("wdrop_image_canvas_create")
func createImageCanvas(
    _ parent: NSView, _ image: NSImage, _ still: Bool, _ systemTextRecognition: Bool,
    _ sheetCommand: (@convention(block) (UInt16) -> Void)?
) -> UnsafeMutableRawPointer {
    let host = ImageCanvasHost(
        parent: parent, image: image, still: still, systemTextRecognition: systemTextRecognition,
        sheetCommand: sheetCommand)
    return Unmanaged.passRetained(host).toOpaque()
}

@_cdecl("wdrop_image_canvas_scroll")
func imageCanvasScroll(_ host: NSView) -> UnsafeMutableRawPointer {
    Unmanaged.passUnretained((host as! ImageCanvasHost).canvas.scrollView).toOpaque()
}

@_cdecl("wdrop_image_canvas_set_plugin_words")
func setImageCanvasPluginWords(_ host: NSView, _ bytes: UnsafePointer<UInt8>, _ count: Int) {
    let data = Data(bytes: bytes, count: count)
    (host as! ImageCanvasHost).setPluginWords(data)
}

@_cdecl("wdrop_image_canvas_enable_system_text_selection")
func enableImageCanvasSystemTextSelection(_ host: NSView) {
    (host as! ImageCanvasHost).enableSystemTextSelection()
}
