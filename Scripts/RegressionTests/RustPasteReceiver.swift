import AppKit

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

    func applicationDidFinishLaunching(_ notification: Notification) {
        window.title = "wdrop Sheet paste fixture"
        window.contentView = text
        text.string = "left|right"
        text.setSelectedRange(NSRange(location: 4, length: 1))
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(text)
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

    func poll() {
        let focused = NSApp.isActive && window.isKeyWindow && window.firstResponder === text
        if !ready && focused {
            ready = true
            report("ready", "\(ProcessInfo.processInfo.processIdentifier)\n\(board.name.rawValue)")
        }
        let file = root.appendingPathComponent("command")
        guard let command = try? String(contentsOf: file, encoding: .utf8) else { return }
        try! FileManager.default.removeItem(at: file)
        switch command {
        case "activate":
            NSApp.activate(ignoringOtherApps: true)
            window.makeKeyAndOrderFront(nil)
        case "paste":
            guard focused, text.selectedRange() == NSRange(location: 4, length: 1),
                text.readSelection(from: board, type: .string)
            else {
                report("result", "wrong focus, selection or board")
                return
            }
            deliveries += 1
            report("result", "\(deliveries)\n\(text.string)\n\(text.selectedRange().location)")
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
