import AppKit
import CoreGraphics
import Foundation

// Inspect only the process that the bundle test launched.
guard (2...4).contains(CommandLine.arguments.count), let pid = Int(CommandLine.arguments[1]) else { exit(2) }
let target = CommandLine.arguments.dropFirst(2).first ?? "sheet"
let expectedHeight = CommandLine.arguments.dropFirst(3).first.flatMap(Int.init)
let primaryTop = NSScreen.screens.first?.frame.maxY ?? 0
let pointerDisplay = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) }
let deadline = Date().addingTimeInterval(5)
while Date() < deadline {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    for row in windows where row[kCGWindowOwnerPID as String] as? Int == pid {
        guard let bounds = row[kCGWindowBounds as String] as? [String: Double],
            let width = bounds["Width"], let height = bounds["Height"],
            let level = row[kCGWindowLayer as String] as? Int
        else { continue }
        if target == "sheet" {
            guard let frame = pointerDisplay?.frame, let x = bounds["X"], let y = bounds["Y"],
                abs(width - frame.width) <= 1, abs(x - frame.minX) <= 1,
                abs(y + height - (primaryTop - frame.minY)) <= 1,
                [280, 316, 362].contains(Int(height)), expectedHeight == nil || Int(height) == expectedHeight,
                level == NSWindow.Level.statusBar.rawValue else { continue }
        } else {
            guard width >= 760, height >= 480, level == NSWindow.Level.normal.rawValue else { continue }
        }
        print("Visible \(target) window \(Int(width)) × \(Int(height)) pt, level \(level)")
        exit(0)
    }
    Thread.sleep(forTimeInterval: 0.05)
}
FileHandle.standardError.write(Data("No visible \(target) window for the test process\n".utf8))
exit(1)
