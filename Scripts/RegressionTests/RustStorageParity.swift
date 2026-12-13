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
        guard formats == [
            .init(itemIndex: 0, type: "public.html", data: Data("<b>Rust</b>".utf8)),
            .init(itemIndex: 0, type: "public.utf8-plain-text", data: Data(note.searchText.utf8)),
            .init(itemIndex: 1, type: "public.utf8-plain-text", data: Data("另一项".utf8)),
        ], note.contentHash == ContentFingerprint.hash(formats) else { throw Mismatch("format order or hash") }
        let files = try database.files(in: stack)
        let paths = ["test file.txt", "第二项.txt"].map { root.appendingPathComponent($0).path }
        let storedPaths = files.compactMap(\.lastKnownPath)
        guard storedPaths == paths else { throw Mismatch("stack order: \(storedPaths) vs \(paths)") }
        guard stack.contentHash == ContentFingerprint.hash(filePaths: paths) else { throw Mismatch("stack fingerprint") }
        for (item, path) in zip(files, paths) {
            guard let bookmark = item.bookmark,
                try FileBookmark.resolve(bookmark).url.resolvingSymlinksInPath().path == URL(fileURLWithPath: path).resolvingSymlinksInPath().path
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
        print("Swift accepted GRDB v1–v19, UUIDs, representations, bookmarks, file and folder hashes, and collections")
    }
}
