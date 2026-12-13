import AppKit
import CoreGraphics
import Foundation

// Inspect only the process that the bundle test launched.
guard CommandLine.arguments.count == 2, let pid = Int(CommandLine.arguments[1]) else { exit(2) }
let deadline = Date().addingTimeInterval(5)
while Date() < deadline {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    for row in windows where row[kCGWindowOwnerPID as String] as? Int == pid {
        guard let bounds = row[kCGWindowBounds as String] as? [String: Double],
            let width = bounds["Width"], let height = bounds["Height"],
            width > 500, [280, 316, 362].contains(Int(height)),
            let level = row[kCGWindowLayer as String] as? Int, level == NSWindow.Level.statusBar.rawValue
        else { continue }
        print("Visible Sheet \(Int(width)) × \(Int(height)) pt, level \(level)")
        exit(0)
    }
    Thread.sleep(forTimeInterval: 0.05)
}
FileHandle.standardError.write(Data("No visible status-level Sheet for the test process\n".utf8))
exit(1)
