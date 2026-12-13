import Core
import Foundation
import GRDB
import Search

@main
struct RustSearchParity {
    static func seed(_ path: String, now: Date) throws -> UUID {
        guard !FileManager.default.fileExists(atPath: path) else { throw CocoaError(.fileWriteFileExists) }
        let writer = try DatabaseQueue(path: path)
        defer { try? writer.close() }
        let store = try AppDatabase(writer)
        func item(_ title: String, _ kind: ItemKind, _ age: Int, category: String? = nil) -> Item {
            var value = Item(zone: .library, kind: kind, title: title, sourceApp: "editor",
                             sourceAppName: "Editor", createdAt: now.addingTimeInterval(-Double(age) * 86_400))
            value.category = category
            return value
        }

        var note = item("Budget", .text, 1, category: "invoice_receipt")
        note.searchText = String(repeating: "a", count: 999) + "e\u{301} invoice 50%_done"
        try store.insert(note, representations: [.init(itemIndex: 0, type: "public.text", data: Data(note.searchText.utf8))])
        var receipt = item("Invoice Q4", .pdf, 2, category: "invoice_receipt")
        receipt.blobHash = "fixture"
        receipt.byteSize = 400
        receipt.sourceApp = "finder"
        receipt.sourceAppName = "Finder"
        try store.insert(receipt)
        var image = item("Scan", .image, 3)
        image.recognizedText = "Invoice 登机牌"
        image.sourceApp = nil
        image.sourceAppName = nil
        try store.insert(image)
        var stack = item("Workspace", .file, 4)
        stack.storage = .reference
        let members = [item("A", .code, 4, category: "source_code"), item("B", .code, 4, category: "source_code"),
                       item("Minutes", .document, 4, category: "meeting_notes")]
        try store.insert(stack, files: members)
        try store.insert(Item(zone: .clipboard, kind: .richText, title: "Invoice Q4", createdAt: now))
        try store.insert(Item(zone: .shelf, storage: .moved, kind: .archive, title: "Archive", createdAt: now))
        let collection = try store.createCollection(named: "Reports")
        try store.addItems([note.id, stack.id], to: collection.id)
        for day in [8, 9] {
            let old = try store.insert(item("Deleted \(day)", .link, day))
            try store.addItems([old.id], to: collection.id)
            try store.markDeleted([old.id], at: now.addingTimeInterval(Double(day) - 10))
        }
        return collection.id
    }

    static func main() throws {
        let path = CommandLine.arguments[1]
        let now = Date(timeIntervalSince1970: Date().timeIntervalSince1970.rounded(.down))
        let collection = try seed(path, now: now)
        var config = Configuration()
        config.readonly = true
        let reader = try DatabaseQueue(path: path, configuration: config)
        try reader.read { db in
            // One case definition drives both readers. Swift fetches the prefix to compare Rust's offset page.
            func check(_ name: String, _ text: String = "", in scope: ItemSearch.Scope = .zone(.library),
                       filter: ItemFilter = ItemFilter(), sort: ItemSearch.Sort? = nil, offset: Int = 0, limit: Int = 50) throws {
                var request: [String: Any] = ["name": name, "query": text, "offset": offset, "limit": limit]
                switch scope {
                case .zone(let zone): request["zones"] = [zone.rawValue]
                case .zones(let zones): request["zones"] = zones.map(\.rawValue).sorted()
                case .recentlyDeleted: request["deleted"] = true
                case .collection(let id): request["collection"] = id.uuidString
                }
                request["kind"] = filter.kind?.rawValue
                request["storage"] = filter.storage?.rawValue
                request["category"] = filter.category
                request["source"] = filter.sourceApp
                request["since"] = filter.since.map { Int($0.timeIntervalSince1970) }
                request["sort"] = sort.map { String(describing: $0.field) }
                request["ascending"] = sort?.ascending
                var keys: [String: [String]] = [:]
                let search = ItemSearch(query: text, in: scope, filter: filter, sort: sort, limit: limit + offset) { term in
                    if term == "代码" { keys[term] = ["source_code"] }
                    if term == "Invoices" { keys[term] = ["invoice_receipt"] }
                    return keys[term] ?? []
                }
                request["category_keys"] = keys
                let rows = try search.fetchRows(db).dropFirst(offset)
                let facets = try search.facets(db)
                request["expected"] = [
                    "ids": rows.compactMap { $0.item.rowID }, "count": try search.count(db),
                    "previews": rows.map { [$0.item.searchText.utf8.count, $0.isTextTruncated ? 1 : 0] },
                    "kinds": facets.kinds.map { [$0.value.rawValue, $0.count] as [Any] },
                    "storages": facets.storages.map { [$0.value.rawValue, $0.count] as [Any] },
                    "categories": facets.categories.map { [$0.value, $0.count] as [Any] },
                    "sources": facets.sourceApps.map { [$0.bundleID, $0.name ?? "", $0.count] as [Any] },
                ] as [String: Any]
                print(String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self))
            }

            try check("relevance", "invoice")
            try check("mixed words", "invoice Q4", in: .zones([.library, .clipboard]))
            try check("OCR short", "登机")
            try check("OCR trigram", "登机牌")
            try check("literal wildcards", "%_")
            try check("localized category", "Invoices")
            try check("member category", "代码")
            try check("shelf", in: .zone(.shelf))
            try check("stack member", filter: ItemFilter(kind: .code, category: "source_code"))
            try check("cross-member mismatch", filter: ItemFilter(kind: .code, category: "meeting_notes"))
            try check("file copies", filter: ItemFilter(storage: .copy))
            try check("source and date", filter: ItemFilter(sourceApp: "editor", since: now.addingTimeInterval(-86_400)))
            try check("collection", in: .collection(collection))
            try check("recently deleted", in: .recentlyDeleted, sort: .init(.date, ascending: false))
            try check("ranked page", "invoice", offset: 1, limit: 1)
            try check("explicit sort over relevance", "invoice", sort: .init(.title, ascending: true))
            for field in [ItemSearch.Sort.Field.title, .source, .size, .kind, .date, .category] {
                try check("sort \(field)", sort: .init(field, ascending: field != .size))
            }
        }
    }
}
