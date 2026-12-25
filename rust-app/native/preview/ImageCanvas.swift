import AppKit
import VisionKit

// VisionKit's image analysis and text selection APIs are Swift-only. The Rust host owns
// the NSView and updates its NSImageView directly for animated frames.
private final class ImageCanvasHost: NSView {
    let canvas: ImagePreviewCanvas
    private var keyMonitor: Any?
    private let sheetCommand: (@convention(block) (UInt16) -> Void)?

    init(parent: NSView, image: NSImage, still: Bool, sheetCommand: (@convention(block) (UInt16) -> Void)?) {
        self.sheetCommand = sheetCommand
        canvas = ImagePreviewCanvas(image: image)
        super.init(frame: parent.bounds)
        autoresizingMask = [.width, .height]
        canvas.frame = bounds
        canvas.autoresizingMask = [.width, .height]
        addSubview(canvas)
        parent.addSubview(self)
        window?.acceptsMouseMovedEvents = true
        window?.makeFirstResponder(canvas.scrollView)
        if still { canvas.scrollView.imageView.textSelection.recognize(image) }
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
            if selection.isEnabled, let overlay = selection.overlay,
                let responder = window.firstResponder as? NSView, responder.isDescendant(of: overlay),
                key == "a" || overlay.hasActiveTextSelection
            {
                let action = key == "a" ? #selector(NSResponder.selectAll(_:)) : #selector(NSText.copy(_:))
                if responder.responds(to: action) { NSApp.sendAction(action, to: responder, from: self) }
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

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil {
            if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
            keyMonitor = nil
            NotificationCenter.default.removeObserver(self)
            canvas.scrollView.imageView.textSelection.reset()
            canvas.scrollView.onZoom = nil
        }
        super.viewWillMove(toWindow: newWindow)
    }
}

@_cdecl("wdrop_image_canvas_create")
func createImageCanvas(
    _ parent: NSView, _ image: NSImage, _ still: Bool,
    _ sheetCommand: (@convention(block) (UInt16) -> Void)?
) -> UnsafeMutableRawPointer {
    let host = ImageCanvasHost(parent: parent, image: image, still: still, sheetCommand: sheetCommand)
    return Unmanaged.passRetained(host).toOpaque()
}

@_cdecl("wdrop_image_canvas_scroll")
func imageCanvasScroll(_ host: NSView) -> UnsafeMutableRawPointer {
    Unmanaged.passUnretained((host as! ImageCanvasHost).canvas.scrollView).toOpaque()
}
