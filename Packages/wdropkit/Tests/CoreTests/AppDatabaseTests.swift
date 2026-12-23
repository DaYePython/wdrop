import Foundation
import GRDB
import Testing

@testable import Core

struct AppDatabaseTests {
    private static func makeDirectory() throws -> URL {
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    @Test func opensInWALMode() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let database = try AppDatabase.open(at: directory.appending(path: "test.sqlite"))
        let journalMode = try database.writer.read { db in
            try String.fetchOne(db, sql: "PRAGMA journal_mode")
        }

        #expect(journalMode == "wal")
    }

    @Test func previewReadsTheFirstMatchingRepresentationInPasteboardOrder() throws {
        let database = try AppDatabase.inMemory()
        let formats: [Representation.Content] = [
            .init(itemIndex: 1, type: "public.rtf", data: Data("later item".utf8)),
            .init(itemIndex: 1, type: "public.png", data: Data("later item image".utf8)),
            .init(itemIndex: 0, type: "public.html", data: Data("unrelated".utf8)),
            .init(itemIndex: 0, type: "public.rtf", data: Data("first RTF".utf8)),
            .init(itemIndex: 0, type: "public.tiff", data: Data("first image".utf8)),
            .init(itemIndex: 0, type: "public.png", data: Data("second image".utf8)),
            .init(itemIndex: 0, type: "public.rtf", data: Data("second RTF".utf8)),
        ]
        let item = try database.insert(
            Item(zone: .clipboard, kind: .richText, title: "Mixed formats"), representations: formats)

        #expect(try database.firstRepresentationData(of: item.id, type: "public.rtf") == formats[3].data)
        #expect(
            try database.firstRepresentationData(
                of: item.id,
                matchingType: {
                    $0 == "public.tiff" || $0 == "public.png"
                }) == formats[4].data)
        #expect(try database.firstRepresentationData(of: item.id, type: "public.jpeg") == nil)
        #expect(try database.firstRepresentationData(of: item.id, matchingType: { _ in false }) == nil)
        #expect(
            try database.representations(of: item).map(\.content) == Array(formats[2...]) + Array(formats.prefix(2)))
    }

    @Test func deletedCardCannotReadFormatsFromAReusedRowID() throws {
        let database = try AppDatabase.inMemory()
        let format: Representation.Content = .init(itemIndex: 0, type: "public.png", data: Data([42]))
        let oldItem = try database.insert(Item(zone: .clipboard, kind: .image, title: "Old"))
        try database.deletePermanently([oldItem.id])
        let newItem = try database.insert(
            Item(zone: .clipboard, kind: .image, title: "New"), representations: [format])
        try #require(oldItem.rowID == newItem.rowID)
        #expect(try database.firstRepresentationData(of: oldItem.id, type: format.type) == nil)
        #expect(try database.firstRepresentationData(of: oldItem.id, matchingType: { _ in true }) == nil)
        #expect(try database.firstRepresentationData(of: newItem.id, type: format.type) == format.data)
    }

    @Test func appliesEveryMigration() throws {
        let database = try AppDatabase.inMemory()

        let (completed, tables, columns) = try database.writer.read { db in
            (
                try AppDatabase.migrator.hasCompletedMigrations(db),
                try ["item", "representation", "item_fts", "siteIcon", "itemCollection", "collectionItem"].filter {
                    try db.tableExists($0)
                },
                try Set(db.columns(in: "item").map(\.name))
            )
        }

        #expect(completed)
        #expect(tables == ["item", "representation", "item_fts", "siteIcon", "itemCollection", "collectionItem"])
        // PRD-00 §8.2 的字段（`representations` 在单独的表里），加上剪贴板去重、大小上限、堆、正文摘录、分类队列、
        // 链接标题、重命名、放进来的时间和旧 Agent 来源用到的几列
        #expect(
            columns == [
                "rowID", "id", "zone", "storage", "kind", "title", "searchText",
                "category", "categorySource", "categoryConfidence", "categoryModel",
                "bookmark", "lastKnownPath", "blobHash", "byteSize", "originalPath", "parentRowID",
                "sourceApp", "sourceAppName", "sourceURL", "health", "isSensitive", "contentHash", "isPreviewOnly",
                "isStack", "extractedAt", "recognizedText", "recognizedAt", "classifiedAt", "categorySuggestion",
                "linkFetchedAt", "sensitivityOverride",
                "isRenamed", "classificationRequest", "classificationForcesRequest", "createdAt", "addedAt",
                "lastUsedAt",
                "useCount", "expiresAt", "deletedAt", "syncVersion", "legacyAgentSource",
            ])
    }

    /// v2：升级前已有的堆（有子条目的条目）补上堆的标记，其他条目不变。
    @Test func migrationMarksExistingStacks() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v1")
        try queue.write { db in
            let columns =
                "id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion"
            let values =
                "?, 'clipboard', 'reference', 'file', ?, '', 0, 0, '2026-10-28 00:00:00', '2026-10-28 00:00:00', 0, 0"
            for title in ["堆", "单个文件"] {
                try db.execute(sql: "INSERT INTO item (\(columns)) VALUES (\(values))", arguments: [UUID(), title])
            }
            try db.execute(
                sql: "INSERT INTO item (\(columns), parentRowID) VALUES (\(values), 1)", arguments: [UUID(), "子文件"])
        }

        let database = try AppDatabase(queue)

        let stacks = try database.writer.read { db in
            try String.fetchAll(db, sql: "SELECT title FROM item WHERE isStack = 1")
        }
        #expect(stacks == ["堆"])
    }

    /// JV-10、JV-21：新增请求字段不能清空已有条目或把旧条目自动加入队列。
    @Test func classificationQueueMigrationPreservesV8Data() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v8")
        let id = UUID()
        try queue.write { db in
            try db.execute(
                sql: """
                    INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly,
                        createdAt, lastUsedAt, useCount, syncVersion, category, categorySource)
                    VALUES (?, 'library', 'copy', 'text', '保留手动分类', '原内容', 0, 0,
                        '2026-10-28 00:00:00', '2026-10-28 00:00:00', 0, 0, 'other', 'manual')
                    """, arguments: [id])
        }
        let upgraded = try AppDatabase(queue)
        let item = try #require(try upgraded.item(id: id))
        #expect(item.title == "保留手动分类")
        #expect(item.categorySource == .manual)
        #expect(item.category == "other")
        #expect(item.classificationRequest == nil)
        #expect(!item.classificationForcesRequest)
        // D-46：v10 的放进来时间为空时按 createdAt 判断，旧条目不会因升级变成新条目
        #expect(item.addedAt == nil)
    }

    /// PRD-00 §13：重新打开已有的数据库时不重复迁移，数据保持不变。
    /// UP-06：装回旧版本时不打开新版本留下的数据库，里面的内容不动。
    /// 现在的迁移之后还有一个没执行的迁移，相当于用户装了新版本。
    private static var migratorWithPendingMigration: DatabaseMigrator {
        var migrator = AppDatabase.migrator
        migrator.registerMigration("pending") { _ in }
        return migrator
    }

    private static func backups(in directory: URL) throws -> [URL] {
        try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
    }

    /// 只执行到旧版本的数据库，打开时有待执行的迁移。
    private static func makeOldDatabase(at url: URL) throws {
        let queue = try DatabaseQueue(path: url.path(percentEncoded: false))
        try AppDatabase.migrator.migrate(queue, upTo: "v11")
        try queue.close()
    }

    private static func appliedMigrations(at url: URL) throws -> [String] {
        let queue = try DatabaseQueue(path: url.path(percentEncoded: false))
        defer { try? queue.close() }
        return try queue.read { try AppDatabase.migrator.appliedMigrations($0) }
    }

    @Test func backupKeepsTheDataBeforeMigrating() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let backups = directory.appending(path: "backups")
        let database = try AppDatabase.open(at: directory.appending(path: "test.sqlite"))
        try database.insert(Item(zone: .library, kind: .text, title: "留下来"))
        let pool = try #require(database.writer as? DatabasePool)

        try AppDatabase.backUpBeforeMigrating(pool, migrator: Self.migratorWithPendingMigration, to: backups)

        let files = try Self.backups(in: backups)
        #expect(files.map(\.pathExtension) == ["sqlite"])
        let backup = try DatabaseQueue(path: files[0].path(percentEncoded: false))
        defer { try? backup.close() }
        let title = try backup.read { try String.fetchOne($0, sql: "SELECT title FROM item") }
        #expect(title == "留下来")
    }

    @Test func opensOldDatabaseAfterBackingItUp() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "test.sqlite")
        let backups = directory.appending(path: "backups")
        try Self.makeOldDatabase(at: url)

        _ = try AppDatabase.open(at: url, backups: backups)

        let files = try Self.backups(in: backups)
        #expect(files.count == 1)
        #expect(files[0].lastPathComponent.hasSuffix("-v11.sqlite"))
        #expect(try Self.appliedMigrations(at: files[0]).last == "v11")
        #expect(try Self.appliedMigrations(at: url).last != "v11")
    }

    @Test func doesNotBackUpWithoutPendingMigrations() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "test.sqlite")
        let backups = directory.appending(path: "backups")

        _ = try AppDatabase.open(at: url, backups: backups)  // 新建
        _ = try AppDatabase.open(at: url, backups: backups)  // 已经是最新

        #expect(!FileManager.default.fileExists(atPath: backups.path(percentEncoded: false)))
    }

    @Test func failedBackupLeavesTheDatabaseUnmigrated() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "test.sqlite")
        let backups = directory.appending(path: "backups")
        try Self.makeOldDatabase(at: url)
        try Data().write(to: backups)  // 这里是文件，建不了文件夹

        #expect(throws: (any Error).self) {
            try AppDatabase.open(at: url, backups: backups)
        }
        #expect(try Self.appliedMigrations(at: url).last == "v11")
    }

    @Test func keepsOnlyTheNewestBackups() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let now = Date.now
        for day in 1...5 {
            let file = directory.appending(path: "\(day).sqlite")
            try Data().write(to: file)
            try FileManager.default.setAttributes(
                [.creationDate: now.addingTimeInterval(TimeInterval(-day) * 86_400)],
                ofItemAtPath: file.path(percentEncoded: false))
        }

        AppDatabase.pruneBackups(in: directory, now: now)

        let names = try Self.backups(in: directory).map(\.lastPathComponent).sorted()
        #expect(names == ["1.sqlite", "2.sqlite", "3.sqlite"])
    }

    @Test func removesExpiredBackupsAndLeftovers() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let now = Date.now
        for (name, days) in [("recent.sqlite", 29.0), ("expired.sqlite", 31.0), ("half.sqlite.partial", 0.0)] {
            let file = directory.appending(path: name)
            try Data().write(to: file)
            try FileManager.default.setAttributes(
                [.creationDate: now.addingTimeInterval(-days * 86_400)],
                ofItemAtPath: file.path(percentEncoded: false))
        }

        AppDatabase.pruneBackups(in: directory, now: now)

        #expect(try Self.backups(in: directory).map(\.lastPathComponent) == ["recent.sqlite"])
    }

    @Test func refusesDatabaseFromNewerVersion() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "test.sqlite")
        let database = try AppDatabase.open(at: url)
        try database.insert(Item(zone: .library, kind: .text, title: "留下来"))
        try database.writer.write { db in
            try db.execute(sql: "INSERT INTO grdb_migrations (identifier) VALUES ('future')")
        }

        #expect(throws: AppDatabase.NewerVersionError.self) {
            try AppDatabase.open(at: url)
        }
        let count = try database.writer.read { try Int.fetchOne($0, sql: "SELECT COUNT(*) FROM item") }
        #expect(count == 1)
    }

    @Test func reopeningKeepsData() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "test.sqlite")

        let item = try AppDatabase.open(at: url).insert(Item(zone: .library, kind: .text, title: "留下来"))
        let reopened = try AppDatabase.open(at: url)

        let completedMigrations = try reopened.writer.read { db in
            try AppDatabase.migrator.hasCompletedMigrations(db)
        }

        #expect(try reopened.item(id: item.id)?.title == "留下来")
        #expect(completedMigrations)
    }

    /// CB-15、D-36：v5 数据升级不丢记录；手动敏感状态要持久保存，重启后去重仍尊重用户的选择。
    @Test func migrationAndReopeningPreserveSensitivityChoices() throws {
        let directory = try Self.makeDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appending(path: "test.sqlite")
        let id = UUID()
        do {
            let queue = try DatabaseQueue(path: url.path())
            try AppDatabase.migrator.migrate(queue, upTo: "v5")
            try queue.write { db in
                try db.execute(
                    sql: """
                        INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive, contentHash,
                            isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
                        VALUES (?, 'clipboard', 'copy', 'text', '保留原内容', '保留原内容', 0, 'same-content',
                            0, '2026-10-28 00:00:00', '2026-10-28 00:00:00', 0, 0)
                        """, arguments: [id])
            }
        }
        do {
            let migrated = try AppDatabase.open(at: url)
            let item = try #require(try migrated.item(id: id))
            #expect(item.title == "保留原内容")
            #expect(item.sensitivityOverride == nil)
            try migrated.setSensitive(false, for: [id])
        }

        let reopened = try AppDatabase.open(at: url)
        var incoming = Item(zone: .clipboard, kind: .text, title: "保留原内容")
        incoming.contentHash = "same-content"
        incoming.isSensitive = true
        let saved = try reopened.saveClipboardItem(incoming)

        #expect(saved.id == id)
        #expect(saved.sensitivityOverride == false)
        #expect(!saved.isSensitive)
    }

    /// v20：已有 OCR 文字中的中文间隔被清理，并同步更新全文索引。
    @Test func v20MigrationCompactsChineseOCRWhitespace() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v19")
        let id = UUID()
        try queue.write { db in
            try db.execute(
                sql: """
                    INSERT INTO item (
                        id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly,
                        createdAt, lastUsedAt, useCount, syncVersion, recognizedText, recognizedAt
                    ) VALUES (?, 'clipboard', 'copy', 'image', '收入图', '', 0, 0,
                        '2026-10-28 00:00:00', '2026-10-28 00:00:00', 0, 0, ?, '2026-10-28 00:00:00')
                    """,
                arguments: [id, "年 人 百 万 的 高 收 人 家 庭"])
        }

        let database = try AppDatabase(queue)
        let item = try #require(try database.item(id: id))
        #expect(item.recognizedText == "年人百万的高收入家庭")
        let indexed = try database.writer.read {
            try Int.fetchOne(
                $0, sql: "SELECT COUNT(*) FROM item_fts WHERE item_fts MATCH ?", arguments: ["\"年人百万\""])
        }
        #expect(indexed == 1)
    }

    /// v19：从带数据的 v18 数据库升级时正确回填 itemRepSize、保持触发器一致性，且元数据更新不触发无效 FTS 重建。
    @Test func v19MigrationBackfillsItemRepSizeAndPreservesFTSIntegrity() throws {
        let queue = try DatabaseQueue()
        try AppDatabase.migrator.migrate(queue, upTo: "v18")
        let id1 = UUID()
        let id2 = UUID()
        try queue.write { db in
            try db.execute(
                sql: """
                    INSERT INTO item (id, zone, storage, kind, title, searchText, sourceAppName, isSensitive,
                        isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
                    VALUES (?, 'clipboard', 'copy', 'text', 'Alpha Note', 'Hello World', NULL, 0, 0,
                        '2026-10-28 00:00:00', '2026-10-28 00:00:00', 0, 0),
                           (?, 'library', 'copy', 'richText', 'Beta Doc', 'Second Entry', 'Safari', 0, 0,
                        '2026-10-28 00:01:00', '2026-10-28 00:01:00', 0, 0)
                    """, arguments: [id1, id2])
            try db.execute(
                sql: """
                    INSERT INTO representation (itemRowID, itemIndex, position, type, data)
                    VALUES (1, 0, 0, 'public.utf8-plain-text', ?),
                           (1, 0, 1, 'public.html', ?),
                           (2, 0, 0, 'public.utf8-plain-text', ?)
                    """, arguments: [Data(repeating: 65, count: 120), Data(), Data(repeating: 66, count: 500)])
        }

        let database = try AppDatabase(queue)

        func verifyRepSizesMatchTruth() throws {
            let (mismatches, orphans) = try database.writer.read { db in
                let mismatches =
                    try Int.fetchOne(
                        db,
                        sql: """
                            SELECT COUNT(*) FROM (
                                SELECT itemRowID, SUM(length(data)) AS total FROM representation GROUP BY itemRowID
                            ) truth
                            LEFT JOIN itemRepSize rs USING (itemRowID)
                            WHERE COALESCE(rs.totalBytes, 0) != truth.total
                            """) ?? -1
                let orphans =
                    try Int.fetchOne(
                        db,
                        sql: "SELECT COUNT(*) FROM itemRepSize WHERE itemRowID NOT IN (SELECT rowID FROM item)") ?? -1
                return (mismatches, orphans)
            }
            #expect(mismatches == 0)
            #expect(orphans == 0)
        }

        try verifyRepSizesMatchTruth()
        let initialSize1 = try database.writer.read {
            try Int64.fetchOne($0, sql: "SELECT totalBytes FROM itemRepSize WHERE itemRowID = 1")
        }
        let initialSize2 = try database.writer.read {
            try Int64.fetchOne($0, sql: "SELECT totalBytes FROM itemRepSize WHERE itemRowID = 2")
        }
        #expect(initialSize1 == 120)
        #expect(initialSize2 == 500)

        // 插入、更新、删除与级联删除后 `itemRepSize` 始终与真实值一致。
        try database.writer.write { db in
            try db.execute(
                sql:
                    "INSERT INTO representation (itemRowID, itemIndex, position, type, data) VALUES (1, 1, 0, 'public.rtf', ?)",
                arguments: [Data(repeating: 67, count: 80)])
            try db.execute(
                sql: "UPDATE representation SET data = ? WHERE itemRowID = 1 AND itemIndex = 0 AND position = 0",
                arguments: [Data(repeating: 68, count: 220)])
            try db.execute(sql: "DELETE FROM representation WHERE itemRowID = 1 AND itemIndex = 1 AND position = 0")
        }
        try verifyRepSizesMatchTruth()
        let updatedSize1 = try database.writer.read {
            try Int64.fetchOne($0, sql: "SELECT totalBytes FROM itemRepSize WHERE itemRowID = 1")
        }
        #expect(updatedSize1 == 220)

        try database.deletePermanently([id2])
        try verifyRepSizesMatchTruth()

        // FTS5 守卫：批量元数据更新不破坏索引，NULL ↔ 非 NULL 与仅大小写变化仍正确同步。
        try database.markUsed([(id1, .now)], movesToFront: false)
        try database.rename(id1, to: "alpha note")
        try database.writer.write { db in
            try db.execute(sql: "UPDATE item SET sourceAppName = 'XcodeUnique' WHERE id = ?", arguments: [id1])
        }
        let foundAfterNullToText = try database.writer.read {
            try Int.fetchOne($0, sql: "SELECT COUNT(*) FROM item_fts WHERE item_fts MATCH '\"xcodeunique\"'")
        }
        #expect(foundAfterNullToText == 1)

        try database.writer.write { db in
            try db.execute(sql: "UPDATE item SET sourceAppName = NULL WHERE id = ?", arguments: [id1])
            try db.execute(sql: "INSERT INTO item_fts(item_fts, rank) VALUES ('integrity-check', 1)")
        }
        let foundAfterTextToNull = try database.writer.read {
            try Int.fetchOne($0, sql: "SELECT COUNT(*) FROM item_fts WHERE item_fts MATCH '\"xcodeunique\"'")
        }
        #expect(foundAfterTextToNull == 0)
    }

    /// v19 索引在 `ANALYZE` 后必须被 SQLite 真正选中，且主列表查询不退化为临时排序。
    @Test func v19IndexesAreChosenAfterAnalyze() throws {
        let database = try AppDatabase.inMemory()
        try database.writer.write { db in
            let insert = try db.makeStatement(
                sql: """
                    INSERT INTO item (id, zone, storage, kind, title, searchText, category, categorySource, blobHash,
                        isSensitive, isPreviewOnly, createdAt, lastUsedAt, useCount, deletedAt, isStack,
                        extractedAt, linkFetchedAt, syncVersion)
                    VALUES (?, ?, 'copy', ?, ?, ?, ?, 'jev', ?, 0, 0, ?, ?, 0, ?, ?, ?, ?, 0)
                    """)
            for index in 1...1_200 {
                let zone = index % 3 == 0 ? "library" : "clipboard"
                let kind = index % 10 == 0 ? "link" : "text"
                let deleted: String? = (zone == "library" && index % 12 == 0) ? "2026-12-01 00:00:00" : nil
                let isStack = zone == "library" && deleted == nil && index % 200 == 0
                let blob: String? = index % 5 == 0 ? "blob-\(index)" : nil
                let extracted: String? = (blob != nil && index % 100 == 0) ? nil : "2026-12-01 00:00:00"
                let linkFetched: String? = (kind == "link" && index % 100 == 0) ? nil : "2026-12-01 00:00:00"
                let created = String(format: "2026-12-%02d 12:%02d:00", (index % 28) + 1, index % 60)
                try insert.execute(
                    arguments: [
                        UUID(), zone, kind, "Item \(index)", "Body \(index)",
                        index % 2 == 0 ? "source_code" : "report_doc", blob, created, created, deleted, isStack,
                        extracted, linkFetched,
                    ])
            }
            try db.execute(sql: "ANALYZE")
        }

        func plan(_ sql: String, arguments: StatementArguments = []) throws -> [String] {
            try database.writer.read { db in
                try Row.fetchAll(db, sql: "EXPLAIN QUERY PLAN " + sql, arguments: arguments).map { $0["detail"] }
            }
        }

        let activeList = try plan(
            "SELECT * FROM item WHERE item.parentRowID IS NULL AND item.zone = ? AND item.deletedAt IS NULL ORDER BY item.createdAt DESC, item.rowID DESC LIMIT 500",
            arguments: ["clipboard"])
        #expect(activeList.joined().contains("item_on_active_zone_createdAt"))
        #expect(!activeList.joined().contains("TEMP B-TREE"))

        let deletedList = try plan(
            "SELECT * FROM item WHERE item.parentRowID IS NULL AND item.zone = ? AND item.deletedAt IS NOT NULL ORDER BY item.deletedAt DESC, item.rowID DESC LIMIT 500",
            arguments: ["library"])
        #expect(deletedList.joined().contains("item_on_recentlyDeleted"))
        #expect(!deletedList.joined().contains("TEMP B-TREE"))

        let sidebarActive = try plan(
            "SELECT COUNT(*) FROM item WHERE parentRowID IS NULL AND zone = 'library' AND deletedAt IS NULL")
        #expect(sidebarActive.joined().contains("COVERING INDEX item_on_active_zone_createdAt"))

        let sidebarDeleted = try plan(
            "SELECT COUNT(*) FROM item WHERE parentRowID IS NULL AND zone = 'library' AND deletedAt IS NOT NULL")
        #expect(sidebarDeleted.joined().contains("COVERING INDEX item_on_recentlyDeleted"))

        let pendingExtraction = try plan(
            "SELECT COUNT(*) FROM item WHERE extractedAt IS NULL AND deletedAt IS NULL AND (NOT isStack) AND ((blobHash IS NOT NULL) OR (bookmark IS NOT NULL))"
        )
        #expect(pendingExtraction.joined().contains("item_on_pendingExtraction"))

        let pendingLink = try plan(
            "SELECT COUNT(*) FROM item WHERE (kind = ?) AND (linkFetchedAt IS NULL) AND (deletedAt IS NULL) AND (NOT isSensitive)",
            arguments: ["link"])
        #expect(pendingLink.joined().contains("item_on_pendingLink"))

        let categoryNonStack = try plan(
            "SELECT item.category, COUNT(*) FROM item WHERE item.zone = ? AND item.deletedAt IS NULL AND item.parentRowID IS NULL AND item.isStack = 0 AND item.category IS NOT NULL GROUP BY item.category",
            arguments: ["library"])
        #expect(categoryNonStack.joined().contains("COVERING INDEX item_on_category_active"))

        let categoryStack = try plan(
            "SELECT DISTINCT parent.rowID FROM item parent WHERE parent.zone = ? AND parent.deletedAt IS NULL AND parent.parentRowID IS NULL AND parent.isStack = 1",
            arguments: ["library"])
        #expect(categoryStack.joined().contains("COVERING INDEX item_on_active_stack"))
    }

    /// SH-20：`withRepresentationSnapshot` 单次 SQL 内联小表示，大 BLOB 延迟到显式选中才读取。
    @Test func representationSnapshotInlinesSmallBlobsAndDefersLargeBlobs() throws {
        let database = try AppDatabase.inMemory()
        let bigImage = Data(repeating: 0xAA, count: 128 * 1_024)
        let smallText = Data("inline hello".utf8)
        let item = try database.insert(
            Item(zone: .clipboard, kind: .richText, title: "Mixed"),
            representations: [
                .init(itemIndex: 0, type: "public.tiff", data: bigImage),
                .init(itemIndex: 0, type: "public.utf8-plain-text", data: smallText),
            ])

        final class Counter: @unchecked Sendable { var queries = 0 }
        let counter = Counter()
        try database.writer.write { db in
            db.trace { event in
                if case .statement(let statement) = event, statement.sql.contains("FROM \"representation\"") {
                    counter.queries += 1
                }
            }
        }

        // 只读取内联小文本时只需 1 次 representation 查询。
        let loadedText: String? = try database.withRepresentationSnapshot(of: item.id) { _, metadata, loadData in
            #expect(metadata.map(\.byteCount) == [bigImage.count, smallText.count])
            let textMeta = try #require(metadata.first { $0.type == "public.utf8-plain-text" })
            let data = try #require(try loadData(textMeta.itemIndex, textMeta.position))
            return try #require(String(data: data, encoding: .utf8))
        }
        #expect(loadedText == "inline hello")
        #expect(counter.queries == 1)

        // 显式读取超过内联阈值的大 BLOB 时触发第二次按主键读取并还原完整字节。
        counter.queries = 0
        let loadedBig: Data? = try database.withRepresentationSnapshot(of: item.id) { _, metadata, loadData in
            let imageMeta = try #require(metadata.first { $0.type == "public.tiff" })
            return try #require(try loadData(imageMeta.itemIndex, imageMeta.position))
        }
        #expect(loadedBig == bigImage)
        #expect(counter.queries == 2)

        // 已删除条目即使 rowID 被复用也不能读到新条目的表示。
        try database.deletePermanently([item.id])
        _ = try database.insert(
            Item(zone: .clipboard, kind: .text, title: "Reused"),
            representations: [.init(itemIndex: 0, type: "public.utf8-plain-text", data: Data("other".utf8))])
        let stale: Int? = try database.withRepresentationSnapshot(of: item.id) { _, metadata, _ in metadata.count }
        #expect(stale == nil)
    }

    /// CB-15、CB-30：磁盘缩略图对账只保留有效、未删除、非敏感图片条目的内容指纹。
    @Test func activeImageContentHashesExcludeSensitiveDeletedAndNonImages() throws {
        let database = try AppDatabase.inMemory()
        var kept = Item(zone: .clipboard, kind: .image, title: "Active Image")
        kept.contentHash = "hash-active"
        kept = try database.insert(kept)

        var sensitive = Item(zone: .clipboard, kind: .image, title: "Sensitive Image")
        sensitive.isSensitive = true
        sensitive.contentHash = "hash-sensitive"
        sensitive = try database.insert(sensitive)

        var deleted = Item(zone: .library, kind: .image, title: "Deleted Image")
        deleted.contentHash = "hash-deleted"
        deleted = try database.insert(deleted)
        try database.markDeleted([deleted.id])

        var text = Item(zone: .clipboard, kind: .text, title: "Text")
        text.contentHash = "hash-text"
        _ = try database.insert(text)

        #expect(try database.activeImageContentHashes() == ["hash-active"])
        #expect(try database.isImageEligibleForDiskThumbnail(id: kept.id, contentHash: "hash-active"))
        #expect(try !database.isImageEligibleForDiskThumbnail(id: kept.id, contentHash: "wrong-hash"))
        #expect(try !database.isImageEligibleForDiskThumbnail(id: sensitive.id, contentHash: "hash-sensitive"))
        #expect(try !database.isImageEligibleForDiskThumbnail(id: deleted.id, contentHash: "hash-deleted"))
    }
}
