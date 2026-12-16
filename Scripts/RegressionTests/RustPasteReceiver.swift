import AppKit

@MainActor
final class DropField: NSView {
    var receive: ((String) -> Void)?

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        receive == nil ? [] : .copy
    }

    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        draggingEntered(sender)
    }

    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        receive != nil
    }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        guard let receive, let value = sender.draggingPasteboard.string(forType: .string),
              value == "Shelf drag fixture" else { return false }
        receive(value)
        return true
    }
}

// A disposable AppKit receiver. Only this process consumes the named fixture board.
@MainActor
final class Receiver: NSObject, NSApplicationDelegate {
    let root = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
    let window = NSWindow(
        contentRect: NSRect(x: 100, y: 520, width: 460, height: 110),
        styleMask: [.titled], backing: .buffered, defer: false)
    let text = NSTextView()
    let board = NSPasteboard.withUniqueName()
    var timer: Timer?
    var ready = false
    var deliveries = 0
    var eventMonitor: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        window.title = "wdrop Sheet paste fixture"
        window.contentView = text
        text.string = "left|right"
        text.setSelectedRange(NSRange(location: 4, length: 1))
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(text)
        if ProcessInfo.processInfo.environment["WDROP_PASTE_NATIVE"] != nil {
            eventMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                if event.keyCode == 9 && event.modifierFlags.contains(.command) {
                    MainActor.assumeIsolated { self?.pasteFixture() }
                    return nil
                }
                return event
            }
        }
        NSApp.activate(ignoringOtherApps: true)
        timer = Timer.scheduledTimer(withTimeInterval: 0.01, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
    }

    func report(_ name: String, _ value: String) {
        do { try value.write(to: root.appendingPathComponent(name), atomically: true, encoding: .utf8) } catch {
            fatalError("Cannot report receiver state: \(error)")
        }
    }

    func pasteFixture() {
        guard NSApp.isActive, window.isKeyWindow, window.firstResponder === text,
            text.selectedRange() == NSRange(location: 4, length: 1),
            text.readSelection(from: board, type: .string)
        else {
            report("result", "wrong focus, selection or board")
            return
        }
        deliveries += 1
        report("result", "\(deliveries)\n\(text.string)\n\(text.selectedRange().location)")
    }

    // Only drive a drag between the test Sheet and this disposable window.
    func drag(_ command: String) {
        let args = command.split(separator: " ")
        guard args.count == 5, let sender = Int(args[2]), let x = Double(args[3]), let y = Double(args[4]),
              let top = NSScreen.screens.first?.frame.maxY, NSApp.isActive, window.isVisible else { return }
        let start = CGPoint(x: x, y: top - y)
        let end = CGPoint(x: window.frame.midX, y: top - window.frame.midY)
        let cancel = args[1] == "cancel"
        let field = DropField(frame: text.bounds)
        field.receive = cancel ? nil : { [weak self] value in self?.report("drop", value) }
        field.registerForDraggedTypes([.string])
        window.contentView = field
        let pointer = CGEvent(source: nil)!.location
        func send(_ kind: CGEventType, _ point: CGPoint, _ pid: Int) -> Bool {
            let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], 0) as? [[String: Any]] ?? []
            let owner = windows.first { entry in
                guard let bounds = entry[kCGWindowBounds as String] as? [String: CGFloat],
                      let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary),
                      let layer = entry[kCGWindowLayer as String] as? Int, [0, 25].contains(layer) else { return false }
                return rect.contains(point)
            }
            guard owner?[kCGWindowOwnerPID as String] as? Int == pid else { return false }
            CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)!.post(tap: .cghidEventTap)
            return true
        }
        guard send(.leftMouseDown, start, sender) else {
            window.contentView = text
            report("drag-end", "source obscured")
            return
        }
        let target = Int(ProcessInfo.processInfo.processIdentifier)
        Task { @MainActor in
            defer {
                window.contentView = text
                window.makeFirstResponder(text)
                CGWarpMouseCursorPosition(pointer)
            }
            for step in 1...10 {
                try? await Task.sleep(for: .milliseconds(70))
                let moving = step <= 5
                let point = moving ? CGPoint(x: start.x + CGFloat(step * 6), y: start.y) : end
                if !send(step == 10 ? .leftMouseUp : .leftMouseDragged, point, moving ? sender : target) {
                    CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: true)?.postToPid(pid_t(sender))
                    CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: false)?.postToPid(pid_t(sender))
                    CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: start, mouseButton: .left)?.postToPid(pid_t(sender))
                    self.report("drag-end", "window obscured")
                    return
                }
            }
            try? await Task.sleep(for: .milliseconds(80))
            self.report("drag-end", "done")
        }
    }

    func poll() {
        let focused = NSApp.isActive && window.isKeyWindow && window.firstResponder === text
        if !ready && focused {
            ready = true
            report("ready", "\(ProcessInfo.processInfo.processIdentifier)\n\(board.name.rawValue)")
        }
        let file = root.appendingPathComponent("command")
        guard let command = try? String(contentsOf: file, encoding: .utf8) else { return }
        try! FileManager.default.removeItem(at: file)
        if command.hasPrefix("drag "), ProcessInfo.processInfo.environment["WDROP_TEST_DRAG_OUT"] == "1" {
            drag(command)
            return
        }
        switch command {
        case "activate":
            NSApp.activate(ignoringOtherApps: true)
            window.makeKeyAndOrderFront(nil)
        case "paste":
            pasteFixture()
        case "reset":
            text.string = "left|right"
            text.setSelectedRange(NSRange(location: 4, length: 1))
            report("reset", "ready")
        case "quit":
            board.releaseGlobally()
            NSApp.terminate(nil)
        default: fatalError("Unknown fixture command")
        }
    }
}

let app = NSApplication.shared
let receiver = Receiver()
app.setActivationPolicy(.regular)
app.delegate = receiver
app.run()
