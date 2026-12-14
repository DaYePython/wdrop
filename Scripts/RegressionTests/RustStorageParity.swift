import AppKit
import Capture
import Core
import Foundation
import GRDB
import Storage

@main
struct RustStorageParity {
    struct Mismatch: Error, CustomStringConvertible {
        let description: String
        init(_ message: String) { description = message }
    }

    static func main() {
        do { try verify() } catch {
            FileHandle.standardError.write(Data("Storage parity failed: \(error)\n".utf8))
            exit(1)
        }
    }

    static func verify() throws {
        let root = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        let store = root.appendingPathComponent("store", isDirectory: true)
        let url = store.appendingPathComponent("wdrop.sqlite")
        guard FileManager.default.fileExists(atPath: url.path), try !AppDatabase.wouldErase(at: url) else {
            throw Mismatch("GRDB would erase the Rust-created database")
        }
        let database = try AppDatabase.open(at: url)
        let migrations = try database.writer.read { db in
            try String.fetchAll(db, sql: "SELECT identifier FROM grdb_migrations ORDER BY rowid")
        }
        guard migrations == (1...19).map({ "v\($0)" }) else { throw Mismatch("migration history") }
        let history = try database.items(in: .clipboard)
        guard history.count == 2, let note = history.first(where: { $0.kind == .richText }),
            let stack = history.first(where: \.isStack), note.searchText == "Rust → Swift\n🦀",
            note.sourceAppName == "Rust", note.sourceApp == "fixture.rust"
        else { throw Mismatch("Swift did not decode the original clipboard rows") }
        let formats = try database.representations(of: note).map(\.content)
        guard
            formats == [
                .init(itemIndex: 0, type: "public.html", data: Data("<b>Rust</b>".utf8)),
                .init(itemIndex: 0, type: "public.utf8-plain-text", data: Data(note.searchText.utf8)),
                .init(itemIndex: 1, type: "public.utf8-plain-text", data: Data("另一项".utf8)),
            ], note.contentHash == ContentFingerprint.hash(formats)
        else { throw Mismatch("format order or hash") }
        let files = try database.files(in: stack)
        let paths = ["test file.txt", "第二项.txt"].map { root.appendingPathComponent($0).path }
        let storedPaths = files.compactMap(\.lastKnownPath)
        guard storedPaths == paths else { throw Mismatch("stack order: \(storedPaths) vs \(paths)") }
        guard stack.contentHash == ContentFingerprint.hash(filePaths: paths) else {
            throw Mismatch("stack fingerprint")
        }
        for (item, path) in zip(files, paths) {
            guard let bookmark = item.bookmark,
                try FileBookmark.resolve(bookmark).url.resolvingSymlinksInPath().path
                    == URL(fileURLWithPath: path).resolvingSymlinksInPath().path
            else {
                throw Mismatch("file bookmark")
            }
        }
        let captured = ClipboardSnapshot(formats: [], fileURLs: paths.map { URL(fileURLWithPath: $0) })
        guard let copy = ClipboardEntry(captured),
            try database.saveClipboardItem(copy.item, files: copy.files).id == stack.id
        else { throw Mismatch("Swift did not reuse the Rust file stack") }
        let library = try database.items(in: .library)
        guard library.count == 2, let collection = try database.collections().first,
            collection.name == "Shared fixtures", collection.color == .blue,
            try database.collectionIDs(containingAll: library.map(\.id)) == [collection.id]
        else { throw Mismatch("collection membership") }
        for item in library {
            let original = root.appendingPathComponent(item.title)
            let (hash, bytes) = try ContentHasher.hash(of: original)
            let blob = store.appendingPathComponent("blobs/\(hash.prefix(2))/\(hash)")
            guard item.blobHash == hash, item.byteSize == bytes, try ContentHasher.hash(of: blob).hash == hash
            else { throw Mismatch("file or directory content hash") }
        }
        guard let entry = ClipboardEntry(text: "Swift → Rust\n末尾 🐦") else { throw Mismatch("Swift seed") }
        try database.saveClipboardItem(entry.item, representations: entry.representations)
        let added = try database.insert(Item(zone: .library, kind: .text, title: "Swift note"))
        try database.addItems([added.id], to: collection.id)
        let pending = store.appendingPathComponent("clipboard-pending")
        let at = Date(timeIntervalSince1970: 1_800_000_000.125)
        let snapshot = ClipboardSnapshot(
            formats: [
                .init(itemIndex: 0, type: "public.html", data: Data("<b>Queued</b>".utf8)),
                .init(itemIndex: 0, type: "public.utf8-plain-text", data: Data("Queued".utf8)),
            ], sourceApp: "fixture.swift", sourceAppName: "Swift")
        let reversed = ClipboardSnapshot(formats: [], fileURLs: paths.reversed().map { URL(fileURLWithPath: $0) })
        guard let rich = ClipboardEntry(snapshot, at: at), let stackCopy = ClipboardEntry(reversed, at: at) else {
            throw Mismatch("pending clipboard fixtures")
        }
        try stage(stackCopy, order: 1, in: pending)
        try stage(rich, order: 2, in: pending)
        let color = NSColor(srgbRed: 0, green: 1, blue: 0, alpha: 1)
        let colorData = try NSKeyedArchiver.archivedData(withRootObject: color, requiringSecureCoding: true)
        let colorSnapshot = ClipboardSnapshot(formats: [
            .init(itemIndex: 0, type: NSPasteboard.PasteboardType.color.rawValue, data: colorData)
        ])
        guard let swatch = ClipboardEntry(colorSnapshot, at: at), swatch.item.title == "#00FF00" else {
            throw Mismatch("Swift color without a plain text representation")
        }
        try stage(swatch, order: 3, in: pending)
        guard var preview = ClipboardEntry(text: "Partial text", at: at) else { throw Mismatch("preview") }
        preview.item.isPreviewOnly = true
        preview.item.isSensitive = true
        try stage(preview, order: 4, in: pending)
        // The original bookmark must survive a rename between spill and recovery.
        let original = root.appendingPathComponent("before.txt")
        try Data("rename".utf8).write(to: original)
        guard let reference = ClipboardEntry(ClipboardSnapshot(formats: [], fileURLs: [original]), at: at),
            reference.item.bookmark != nil
        else { throw Mismatch("pending file bookmark") }
        try stage(reference, order: 5, in: pending)
        try FileManager.default.moveItem(at: original, to: root.appendingPathComponent("after.txt"))
        print("Swift accepted GRDB v1–v19, UUIDs, representations, bookmarks, file and folder hashes, and collections")
    }

    // Match the private ClipboardPendingStore v1 envelope with real Codable items.
    static func stage(_ entry: ClipboardEntry, order: UInt64, in root: URL) throws {
        struct Format: Encodable {
            let itemIndex: Int
            let type: String
        }
        struct Manifest: Encodable {
            let version = 1
            let order: UInt64
            let item: Item
            let files: [Item]
            let formats: [Format]
            let bytes: Int
        }
        let directory = root.appendingPathComponent(UUID().uuidString + ".pending")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for (index, format) in entry.representations.enumerated() {
            try format.data.write(to: directory.appendingPathComponent("\(index).data"))
        }
        let manifest = Manifest(
            order: order, item: entry.item, files: entry.files,
            formats: entry.representations.map { Format(itemIndex: $0.itemIndex, type: $0.type) },
            bytes: entry.representations.reduce(0) { $0 + $1.data.count })
        try JSONEncoder().encode(manifest).write(to: directory.appendingPathComponent("manifest.json"))
    }
}
