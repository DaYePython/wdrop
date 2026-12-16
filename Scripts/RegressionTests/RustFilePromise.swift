import AppKit

// AppKit requires an active drag session when the destination calls in a file promise.
final class Attachment: NSObject, NSFilePromiseProviderDelegate {
    let name: String

    init(_ name: String) {
        self.name = name
    }

    func filePromiseProvider(_ provider: NSFilePromiseProvider, fileNameForType type: String) -> String {
        name
    }

    func filePromiseProvider(
        _ provider: NSFilePromiseProvider, writePromiseTo url: URL,
        completionHandler: @escaping (Error?) -> Void
    ) {
        do {
            try Data(name.utf8).write(to: url, options: .withoutOverwriting)
            completionHandler(nil)
        } catch {
            completionHandler(error)
        }
    }
}

@MainActor
final class Source: NSView, NSDraggingSource {
    let attachments = [Attachment("first.txt"), Attachment("second.txt")]
    var started = false

    override func mouseDragged(with event: NSEvent) {
        guard !started else { return }
        started = true
        let items = attachments.map { attachment in
            let provider = NSFilePromiseProvider(fileType: "public.plain-text", delegate: attachment)
            let item = NSDraggingItem(pasteboardWriter: provider)
            item.setDraggingFrame(NSRect(x: 30, y: 30, width: 32, height: 32), contents: NSApp.applicationIconImage)
            return item
        }
        beginDraggingSession(with: items, event: event, source: self)
    }

    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        .copy
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 100, y: 530, width: 280, height: 100),
                      styleMask: [.titled], backing: .buffered, defer: false)
window.title = "wdrop attachment fixture"
let source = Source(frame: window.contentView!.bounds)
window.contentView = source
window.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)
let receiver = Int(CommandLine.arguments[1])!
let stop = CommandLine.arguments[2]
let top = NSScreen.screens[0].frame.maxY
let original = CGEvent(source: nil)!.location
func send(_ kind: CGEventType, x: CGFloat, y: CGFloat, owner: Int) {
    let point = CGPoint(x: x, y: top - y)
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    let target = windows.first { entry in
        guard let bounds = entry[kCGWindowBounds as String] as? [String: CGFloat],
              let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary) else { return false }
        return rect.contains(point) && (entry[kCGWindowLayer as String] as? Int ?? 1) == 0
    }
    guard target?[kCGWindowOwnerPID as String] as? Int == owner else {
        fatalError("Fixture window is obscured")
    }
    CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)!.post(tap: .cghidEventTap)
}
let pid = Int(ProcessInfo.processInfo.processIdentifier)
let deadline = Date().addingTimeInterval(15)
var step = 0
let timer = Timer(timeInterval: 0.07, repeats: true) { _ in
    MainActor.assumeIsolated {
        if FileManager.default.fileExists(atPath: stop) { app.terminate(nil) }
        if Date() > deadline { exit(2) }
        switch step {
        case 0...6: break
        case 7: send(.leftMouseDown, x: 150, y: 580, owner: pid)
        case 8...14: send(.leftMouseDragged, x: step.isMultiple(of: 2) ? 250 : 150, y: 580, owner: pid)
        case 15...18: send(.leftMouseDragged, x: 260, y: 300, owner: receiver)
        case 19: send(.leftMouseUp, x: 260, y: 300, owner: receiver)
        case 20: CGWarpMouseCursorPosition(original)
        default: break
        }
        step += 1
    }
}
RunLoop.main.add(timer, forMode: .common)
app.run()
