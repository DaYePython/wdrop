import Foundation
import GRDB
import Testing

@testable import Core

/// SE-07：图片中识别出的文字单独保存，加入全文索引，只用于搜索。
struct RecognitionRecordsTests {
    private let database: AppDatabase

    init() throws {
        database = try AppDatabase.inMemory()
    }

    @discardableResult
    private func insert(
        _ title: String, kind: ItemKind = .image, zone: Zone = .clipboard, ago: TimeInterval = 0,
        configure: (inout Item) -> Void = { _ in }
    ) throws -> Item {
        var item = Item(zone: zone, kind: kind, title: title, createdAt: .now.addingTimeInterval(-ago))
        configure(&item)
        return try database.insert(item)
    }

    private func titles(matching phrase: String) throws -> [String] {
        try database.writer.read { db in
            try String.fetchAll(
                db,
                sql: """
                    SELECT item.title FROM item_fts JOIN item ON item.rowID = item_fts.rowid
                    WHERE item_fts MATCH ? ORDER BY item.rowID
                    """,
                arguments: ["\"\(phrase)\""])
        }
    }

    private func saved(_ item: Item) throws -> Item {
        try #require(try database.item(id: item.id))
    }

    /// 只有没有删除的图片等待识别，最新的在前；堆本身不算。
    @Test func onlyImagesWaitForRecognition() throws {
        let older = try insert("旧截图", ago: 60)
        let newer = try insert("新截图")
        try insert("文字", kind: .text)
        try insert("文档.pdf", kind: .pdf, zone: .library)
        try insert("已删除的截图") { $0.deletedAt = .now }
        try insert("识别过的截图") { $0.recognizedAt = .now }
        let stack = try database.insert(Item(zone: .shelf, kind: .image, title: "一堆图片"), files: [])

        #expect(try database.itemsNeedingRecognition(limit: 10).map(\.id) == [newer.id, older.id])
        #expect(try saved(stack).isStack)
    }

    @Test func recognizedTextIsSearchableButNotAnExcerpt() throws {
        let screenshot = try insert("截屏 2026-11-03")

        try database.saveRecognition("发票号码 20261102\nInvoice total $42.00", for: screenshot.id)

        let result = try saved(screenshot)
        #expect(result.recognizedText == "发票号码 20261102\nInvoice total $42.00")
        #expect(result.recognizedAt != nil)
        // PRD-03 SE-07：只用于搜索，不是正文摘录，所以不会发送给分类服务
        #expect(result.searchText.isEmpty)
        #expect(result.excerpt == nil)
        #expect(try titles(matching: "发票号码") == ["截屏 2026-11-03"])
        #expect(try titles(matching: "invoice total") == ["截屏 2026-11-03"])
        #expect(try database.itemsNeedingRecognition(limit: 10).isEmpty)
    }

    @Test func recognitionCompactsCJKSpacesAndKeepsEnglishSpacingAndLineBreaks() throws {
        let image = try insert("收入图")

        try database.saveRecognition("年 人 百 万 of high income\n家庭 收 入", for: image.id)

        #expect(try saved(image).recognizedText == "年人百万 of high income\n家庭收入")
    }

    /// 没有文字时只记下识别过；已经识别过、已删除的条目不再写入。
    @Test func savesOnlyOnce() throws {
        let blank = try insert("空白图片")
        try database.saveRecognition(nil, for: blank.id)
        try database.saveRecognition("后来的结果", for: blank.id)
        #expect(try saved(blank).recognizedText == nil)
        #expect(try saved(blank).recognizedAt != nil)

        let deleted = try insert("删掉的图片") { $0.deletedAt = .now }
        try database.saveRecognition("文字", for: deleted.id)
        #expect(try saved(deleted).recognizedAt == nil)
    }

    /// ST-05：堆中的子条目不单独显示，成员识别出的文字汇总到堆上；成员重新定位后从汇总中去掉旧的文字。
    @Test func stackMembersMakeTheStackSearchable() throws {
        var first = Item(zone: .shelf, storage: .reference, kind: .image, title: "a.png")
        first.lastKnownPath = "/tmp/a.png"
        let second = Item(zone: .shelf, kind: .image, title: "b.png")
        let stack = try database.insert(
            Item(zone: .shelf, kind: .image, title: "a.png, b.png"), files: [first, second])

        try database.saveRecognition("ORCHIDALPHA 6201", for: first.id)
        try database.saveRecognition("VIOLETBETA 8502", for: second.id)

        #expect(try saved(stack).recognizedText == "ORCHIDALPHA 6201\nVIOLETBETA 8502")
        #expect(try saved(stack).recognizedAt == nil)
        #expect(try titles(matching: "ORCHIDALPHA").contains("a.png, b.png"))

        try database.relocateReference(first.id, bookmark: Data([1]), path: "/tmp/新的 a.png", title: "a.png")

        #expect(try saved(stack).recognizedText == "VIOLETBETA 8502")
    }

    /// 汇总有上限，几百张截图组成的堆不会生成超长的索引行。
    @Test func stackTextIsLimited() {
        var file = Item(zone: .shelf, kind: .image, title: "长图.png")
        file.recognizedText = String(repeating: "字", count: 60_000)

        let text = AppDatabase.stackRecognizedText(of: [file, file])

        #expect(text?.count == AppDatabase.stackTextLimit)
        #expect(AppDatabase.stackRecognizedText(of: [Item(zone: .shelf, kind: .image, title: "无字.png")]) == nil)
    }

    /// SE-02：堆的检索内容仍以成员的名称和路径开头，正文摘录接在后面，摘录部分同样有上限。
    @Test func stackSearchTextKeepsNamesAndAddsExcerpts() {
        var long = Item(zone: .library, kind: .document, title: "长文.txt", searchText: "/tmp/长文.txt")
        long.blobHash = String(repeating: "a", count: 64)
        long.searchText += "\n" + String(repeating: "字", count: 60_000)
        var empty = Item(zone: .library, kind: .document, title: "空白.txt", searchText: "/tmp/空白.txt")
        empty.blobHash = long.blobHash

        let text = AppDatabase.stackSearchText(of: [long, empty, long])

        #expect(text.hasPrefix("长文.txt\n空白.txt\n长文.txt\n"))
        #expect(text.count == "长文.txt\n空白.txt\n长文.txt\n".count + AppDatabase.stackTextLimit)
    }

    /// 识别期间图片被重新定位：旧任务的结果不能写到新位置上。
    @Test func staleResultsAreDropped() throws {
        let snapshot = try insert("照片.png", zone: .shelf) {
            $0.storage = .reference
            $0.lastKnownPath = "/tmp/旧位置/照片.png"
        }
        try database.relocateReference(snapshot.id, bookmark: Data([1]), path: "/tmp/新位置/照片.png", title: "照片.png")

        try database.saveRecognition("旧图片的文字", for: snapshot.id, recognizedFrom: snapshot)

        #expect(try saved(snapshot).recognizedAt == nil)
        #expect(try titles(matching: "旧图片") == [])
    }

    /// 重新定位后指向的可能是另一张图片：清掉旧的文字，重新识别。
    @Test func relocatingRecognizesAgain() throws {
        let image = try insert("照片.png", zone: .shelf) {
            $0.storage = .reference
            $0.lastKnownPath = "/tmp/旧位置/照片.png"
        }
        try database.saveRecognition("旧图片的文字", for: image.id)

        try database.relocateReference(image.id, bookmark: Data([1]), path: "/tmp/新位置/照片.png", title: "照片.png")

        #expect(try saved(image).recognizedText == nil)
        #expect(try saved(image).recognizedAt == nil)
        #expect(try titles(matching: "旧图片") == [])
    }

    /// 失联时没有识别到文字的引用图片，恢复后重新排队；已经识别出文字的不再重复。
    @Test(arguments: [nil, "已有的文字"])
    func recoveredReferencesAreRecognizedAgain(existing: String?) throws {
        let image = try insert("外置盘上的图.png", zone: .library) {
            $0.storage = .reference
            $0.lastKnownPath = "/Volumes/外置盘/图.png"
            $0.health = .unavailable
        }
        try database.saveRecognition(existing, for: image.id)
        var checked = try saved(image)
        checked.health = .ok

        _ = try database.updateReferenceHealth(checked, checkedFrom: try saved(image))

        #expect((try saved(image).recognizedAt == nil) == (existing == nil))
    }

    /// SE-07：升级后旧图片重新识别一次，等待期间保留原文字，识别失败也不丢掉已有搜索词。
    @Test func upgradeQueuesExistingImagesWithoutClearingSearchText() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v13")
        var screenshot = Item(zone: .clipboard, kind: .image, title: "旧截图")
        screenshot.recognizedText = "套䬸限额"
        screenshot.recognizedAt = .now
        var blank = Item(zone: .library, kind: .image, title: "没有识别出文字")
        blank.recognizedAt = .now
        var deleted = screenshot
        deleted.id = UUID()
        deleted.deletedAt = .now
        var stack = screenshot
        stack.id = UUID()
        stack.isStack = true
        var text = screenshot
        text.id = UUID()
        text.kind = .text
        try queue.write { db in
            for var item in [screenshot, blank, deleted, stack, text] { try item.insert(db) }
        }

        let upgraded = try AppDatabase(queue)

        #expect(Set(try upgraded.itemsNeedingRecognition(limit: 10).map(\.id)) == [screenshot.id, blank.id])
        #expect(try upgraded.item(id: screenshot.id)?.recognizedText == "套䬸限额")
        try upgraded.saveRecognition(nil, for: screenshot.id)
        #expect(try upgraded.item(id: screenshot.id)?.recognizedText == "套䬸限额")
        try upgraded.saveRecognition("套餐限额", for: blank.id)
        let reopened = try AppDatabase(queue)
        #expect(try reopened.itemsNeedingRecognition(limit: 10).isEmpty)
        #expect(try reopened.item(id: blank.id)?.recognizedText == "套餐限额")
        try reopened.writer.write { db in
            try db.execute(sql: "INSERT INTO item_fts(item_fts, rank) VALUES ('integrity-check', 1)")
        }
    }

    /// v12 升级：用新的列重建全文索引后，原有条目仍然能搜到，之后识别出的文字也能搜到。
    @Test func upgradeRebuildsTheIndex() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v11")
        try queue.write { db in
            try db.execute(
                sql: """
                    INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly,
                        createdAt, lastUsedAt, useCount, syncVersion)
                    VALUES (?, 'clipboard', 'copy', 'text', '升级前的笔记', '季度预算草稿', 0, 0, ?, ?, 0, 0)
                    """,
                arguments: [UUID(), Date.now, Date.now])
        }

        let upgraded = try AppDatabase(queue)
        let image = try upgraded.insert(Item(zone: .clipboard, kind: .image, title: "升级后的截图"))
        try upgraded.saveRecognition("登机牌 座位 32A", for: image.id)

        let found = { (phrase: String) in
            try upgraded.writer.read { db in
                try String.fetchAll(
                    db,
                    sql:
                        "SELECT item.title FROM item_fts JOIN item ON item.rowID = item_fts.rowid WHERE item_fts MATCH ?",
                    arguments: ["\"\(phrase)\""])
            }
        }
        #expect(try found("预算草") == ["升级前的笔记"])
        #expect(try found("登机牌") == ["升级后的截图"])
        try upgraded.writer.write { db in
            try db.execute(sql: "INSERT INTO item_fts(item_fts, rank) VALUES ('integrity-check', 1)")
        }
    }

    /// SE-02 升级：已经提取过的成员不会再进提取队列，v12 用保存的摘录补上已有堆的汇总，按正文能找到整个堆。
    @Test func upgradeAddsExcerptsToExistingStacks() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v11")
        // 旧版本的堆：检索内容只有成员的名称和路径；成员已经提取过，摘录在路径之后
        try queue.write { db in
            func insert(_ title: String, _ searchText: String, in stack: Int64? = nil) throws {
                let isMember = stack != nil
                try db.execute(
                    sql: """
                        INSERT INTO item (id, zone, storage, kind, title, searchText, lastKnownPath, bookmark,
                            isStack, parentRowID, extractedAt, isSensitive, isPreviewOnly, createdAt, lastUsedAt,
                            useCount, syncVersion)
                        VALUES (?, 'library', 'reference', 'document', ?, ?, ?, ?, ?, ?, ?, 0, 0, ?, ?, 0, 0)
                        """,
                    arguments: [
                        UUID(), title, searchText, isMember ? "/tmp/\(title)" : nil, isMember ? Data([1]) : nil,
                        !isMember, stack, isMember ? Date.now : nil, Date.now, Date.now,
                    ])
            }
            try insert("两份文档", "预算.docx\n/tmp/预算.docx\n纪要.pdf\n/tmp/纪要.pdf")
            let stack = db.lastInsertedRowID
            try insert("预算.docx", "/tmp/预算.docx\nLEGACYALPHA 季度预算", in: stack)
            try insert("纪要.pdf", "/tmp/纪要.pdf", in: stack)
        }

        let upgraded = try AppDatabase(queue)

        let stack = try upgraded.writer.read { db in
            try #require(try Item.filter(Item.Columns.parentRowID == nil).fetchOne(db))
        }
        // 短词按子串匹配这段检索内容，长词走全文索引
        #expect(stack.searchText == "预算.docx\n/tmp/预算.docx\n纪要.pdf\n/tmp/纪要.pdf\nLEGACYALPHA 季度预算")
        let stacks = try upgraded.writer.read { db in
            try String.fetchAll(
                db,
                sql: """
                    SELECT item.title FROM item_fts JOIN item ON item.rowID = item_fts.rowid
                    WHERE item_fts MATCH ? AND item.parentRowID IS NULL
                    """,
                arguments: ["\"legacyalpha\""])
        }
        #expect(stacks == ["两份文档"])
        #expect(try upgraded.itemsNeedingExtraction(limit: 10).isEmpty)
        try upgraded.writer.write { db in
            try db.execute(sql: "INSERT INTO item_fts(item_fts, rank) VALUES ('integrity-check', 1)")
        }
    }
}
