import Foundation
import GRDB

/// 整个 App 共用的数据库：表结构、迁移，以及条目的增删改查。
public struct AppDatabase: Sendable {
    /// 读写数据库的入口。正式运行时是 `DatabasePool`（WAL 模式），测试中可以换成内存数据库。
    public let writer: any DatabaseWriter

    public init(_ writer: any DatabaseWriter) throws {
        self.writer = writer
        try Self.migrator.migrate(writer)
    }

    /// 数据库中有这个版本不认识的迁移（UP-06）：用户装回了旧版本。
    public struct NewerVersionError: Error {}

    /// 打开磁盘上的数据库文件，不存在时创建。传入 `backups` 时迁移前先备份到这里（UP-07）。
    public static func open(at url: URL, backups: URL? = nil) throws -> AppDatabase {
        var configuration = Configuration()
        configuration.maximumReaderCount = 4
        configuration.prepareDatabase { db in
            // 临时排序树和 CTE 留在内存中，避免高频筛选/排序触发临时文件磁盘 I/O。
            try db.execute(sql: "PRAGMA temp_store = MEMORY")
        }
        let pool = try DatabasePool(path: url.path(percentEncoded: false), configuration: configuration)
        // UP-06：GRDB 只是跳过不认识的迁移，旧版本的代码会直接读写新的表结构，所以这里拒绝打开
        guard try !pool.read(migrator.hasBeenSuperseded) else { throw NewerVersionError() }
        if let backups {
            try backUpBeforeMigrating(pool, migrator: migrator, to: backups)
            pruneBackups(in: backups)
        }
        let database = try AppDatabase(pool)
        try? pool.writeWithoutTransaction { db in
            try db.execute(sql: "PRAGMA optimize")
        }
        return database
    }

    /// D-97：界面闲置时异步释放 SQLite 读连接及各连接的页缓存与语句缓存，不阻塞主线程与后台写入。
    public func releaseIdleMemory() {
        (writer as? DatabasePool)?.releaseMemoryEventually()
    }

    #if DEBUG
        /// 调试版：数据库中的迁移和现在的代码不一致（如切回旧的分支、修改了还没发布的迁移）时，
        /// 打开时 GRDB 会清空数据库（`eraseDatabaseOnSchemaChange`）。文件不存在时返回 false。
        public static func wouldErase(at url: URL) throws -> Bool {
            let path = url.path(percentEncoded: false)
            guard FileManager.default.fileExists(atPath: path) else { return false }
            let queue = try DatabaseQueue(path: path)
            defer { try? queue.close() }
            return try queue.read { try migrator.hasSchemaChanges($0) }
        }
    #endif

    /// 只在内存中的数据库，用于测试和预览。
    public static func inMemory() throws -> AppDatabase {
        try AppDatabase(DatabaseQueue())
    }

    /// 每个版本的表结构变化都在这里注册为一次迁移，升级不丢数据（PRD-00 §13）。
    /// 已经发布的迁移不能再修改，只能追加新的迁移。
    static var migrator: DatabaseMigrator {
        var migrator = DatabaseMigrator()
        #if DEBUG
            // 开发期间修改了还没发布的迁移时，清空开发用的数据库重新建表，不用手动删除文件
            migrator.eraseDatabaseOnSchemaChange = true
        #endif

        migrator.registerMigration("v1") { db in
            try createItemTable(db)
            try createRepresentationTable(db)
            try createFullTextIndex(db)
        }
        // M2：区分文件组成的堆和其他条目；已有的堆按是否有子条目补上标记
        migrator.registerMigration("v2") { db in
            try db.alter(table: "item") { t in
                t.add(column: "isStack", .boolean).notNull().defaults(to: false)
            }
            try db.execute(
                sql:
                    "UPDATE item SET isStack = 1 WHERE rowID IN (SELECT parentRowID FROM item WHERE parentRowID IS NOT NULL)"
            )
        }
        // M3：文件的正文摘录在后台提取（SE-02）；已有的文件都还没有提取，由后台补上
        migrator.registerMigration("v3") { db in
            try db.alter(table: "item") { t in
                t.add(column: "extractedAt", .datetime)
            }
        }
        // M3：自动分类的队列由查询得出（PRD-03 §5.5），记下处理完的时间和低置信度时的建议
        migrator.registerMigration("v4") { db in
            try db.alter(table: "item") { t in
                t.add(column: "classifiedAt", .datetime)
                t.add(column: "categorySuggestion", .text)
            }
        }
        // CB-09：获取链接标题的队列由查询得出，记下获取过的时间；网站图标按域名缓存，同一个网站只获取一次
        migrator.registerMigration("v5") { db in
            try db.alter(table: "item") { t in
                t.add(column: "linkFetchedAt", .datetime)
            }
            try db.create(table: "siteIcon") { t in
                t.primaryKey("host", .text)
                // 缩小后的 PNG；网站没有可用的图标时为空，过一段时间再试
                t.column("data", .blob).notNull()
                t.column("fetchedAt", .datetime).notNull()
            }
        }
        // CB-15、D-36：区分自动识别和用户手动标记；旧记录再次复制时补上识别结果，不覆盖手动选择。
        migrator.registerMigration("v6") { db in
            try db.alter(table: "item") { t in
                t.add(column: "sensitivityOverride", .boolean)
            }
        }
        // ST-24：库中的集合，一个条目可以属于多个集合
        migrator.registerMigration("v7") { db in
            try createCollectionTables(db)
        }
        // ST-25：用户重命名过的条目，自动的标题更新不再覆盖
        migrator.registerMigration("v8") { db in
            try db.alter(table: "item") { t in
                t.add(column: "isRenamed", .boolean).notNull().defaults(to: false)
            }
        }
        migrator.registerMigration("v9") { db in
            try db.alter(table: "item") { t in
                t.add(column: "classificationRequest", .text)
                t.add(column: "classificationForcesRequest", .boolean).notNull().defaults(to: false)
            }
        }
        migrator.registerMigration("v10") { db in
            try db.alter(table: "item") { t in
                t.add(column: "addedAt", .datetime)
            }
        }
        // JV-11：分类服务每月的用量
        migrator.registerMigration("v11") { db in
            try createClassificationUsageTable(db)
        }
        // SE-07：图片中识别出的文字单独保存并加入全文索引；已有的图片由后台补上。
        // SE-02：已有的堆补上成员的正文摘录，在重建索引之前写入
        migrator.registerMigration("v12") { db in
            try db.alter(table: "item") { t in
                t.add(column: "recognizedText", .text)
                t.add(column: "recognizedAt", .datetime)
            }
            try addExcerptsToStackSearchText(db)
            try recreateFullTextIndexWithRecognizedText(db)
            try createRecognitionBacklogIndex(db)
        }
        // ST-24、D-87：集合的颜色
        migrator.registerMigration("v13") { db in
            try addCollectionColor(db)
        }
        // CB-17：已落盘捕获的完成凭据，和保存/去重同事务提交，防止异常退出后覆盖用户后续操作。
        // 仅保存捕获 UUID；临时文件删除后清理，启动时按现存临时记录对账。
        migrator.registerMigration("v14") { db in
            try db.create(table: "clipboardSaveReceipt") { t in
                t.primaryKey("captureID", .blob)
            }
        }
        // SE-07：小截图增加放大识别，已有图片重新排队一次。保留旧文字，补识别期间仍可搜索。
        migrator.registerMigration("v15") { db in
            try db.execute(
                sql: """
                    UPDATE item SET recognizedAt = NULL
                    WHERE kind = 'image' AND isStack = 0 AND deletedAt IS NULL AND recognizedAt IS NOT NULL
                    """)
        }
        // MC-52、MC-70：本机 Agent 授权和活动记录。
        migrator.registerMigration("v16") { db in
            try createAgentAccessTables(db)
        }
        // MC-55：空值沿用全局权限，升级保留既有 Agent 的授权决定。
        migrator.registerMigration("v17") { db in
            try db.alter(table: "agentClient") { $0.add(column: "access", .text) }
        }
        migrator.registerMigration("v18") { db in
            try migrateSessionAgentRecords(db)
        }
        // 性能优化（不改变任何业务表字段）：
        // 1. FTS5 更新触发器增加 NULL 安全的字节变化守卫，元数据更新不再触发无效分词；
        // 2. 物化每个条目的 representation 字节数（itemRepSize），消除列表大小与剪贴板容量清理的相关子查询；
        // 3. 为高频查询（blobHash、活动/最近删除列表与侧边栏计数、后台提取/链接队列、侧边栏分类、集合归属、表示查询）补齐经查询计划验证的覆盖/部分索引。
        migrator.registerMigration("v19") { db in
            try optimizePerformanceSchema(db)
        }
        // SE-07：修正 OCR 在中文字符之间插入空格的问题；更新条目时由现有 FTS 触发器同步索引。
        migrator.registerMigration("v20") { db in
            var lastRowID: Int64 = 0
            while true {
                let rows = try Row.fetchAll(
                    db,
                    sql: """
                        SELECT rowID, recognizedText FROM item
                        WHERE rowID > ? AND recognizedText IS NOT NULL
                        ORDER BY rowID LIMIT 1_000
                        """,
                    arguments: [lastRowID])
                guard !rows.isEmpty else { break }
                for row in rows {
                    let rowID: Int64 = row["rowID"]
                    let text: String = row["recognizedText"]
                    lastRowID = rowID
                    let normalized = normalizeRecognizedText(text)
                    guard normalized != text else { continue }
                    try db.execute(
                        sql: "UPDATE item SET recognizedText = ? WHERE rowID = ?", arguments: [normalized, rowID])
                }
            }
        }
        return migrator
    }

    /// 条目表（PRD-00 §8.2）。
    private static func createItemTable(_ db: Database) throws {
        try db.create(table: "item") { t in
            t.primaryKey("rowID", .integer)
            t.column("id", .blob).notNull().unique()
            t.column("zone", .text).notNull()
            t.column("storage", .text).notNull()
            t.column("kind", .text).notNull()
            t.column("title", .text).notNull()
            t.column("searchText", .text).notNull()

            t.column("category", .text)
            t.column("categorySource", .text)
            t.column("categoryConfidence", .double)
            t.column("categoryModel", .text)

            t.column("bookmark", .blob)
            t.column("lastKnownPath", .text)
            t.column("blobHash", .text)
            t.column("byteSize", .integer)
            t.column("originalPath", .text)
            // 删除堆时，堆中的子条目一起删除（ST-05）
            t.column("parentRowID", .integer).references("item", onDelete: .cascade).indexed()

            t.column("sourceApp", .text)
            t.column("sourceAppName", .text)
            t.column("sourceURL", .text)

            t.column("health", .text)
            t.column("isSensitive", .boolean).notNull()
            t.column("contentHash", .text)
            t.column("isPreviewOnly", .boolean).notNull()

            t.column("createdAt", .datetime).notNull()
            t.column("lastUsedAt", .datetime).notNull()
            t.column("useCount", .integer).notNull()
            t.column("expiresAt", .datetime)
            t.column("deletedAt", .datetime)
            t.column("syncVersion", .integer).notNull()
        }
        // Sheet 按区域列出条目，最新的在前（CB-20）
        try db.create(index: "item_on_zone_createdAt", on: "item", columns: ["zone", "createdAt"])
        // 清理过期的暂存条目（ST-11）和到期的最近删除（ST-23）
        try db.create(index: "item_on_expiresAt", on: "item", columns: ["expiresAt"])
        try db.create(index: "item_on_deletedAt", on: "item", columns: ["deletedAt"])
        // 剪贴板去重时按内容指纹查找（CB-05）
        try db.create(index: "item_on_contentHash", on: "item", columns: ["contentHash"])
    }

    /// 剪贴板内容的多种格式（CB-03）。单条内容不超过 20 MB（CB-06），直接存在数据库里。
    private static func createRepresentationTable(_ db: Database) throws {
        try db.create(table: "representation") { t in
            t.column("itemRowID", .integer).notNull().references("item", onDelete: .cascade)
            t.column("itemIndex", .integer).notNull()
            t.column("position", .integer).notNull()
            t.column("type", .text).notNull()
            t.column("data", .blob).notNull()
            t.primaryKey(["itemRowID", "itemIndex", "position"])
        }
    }

    /// 全文索引（SE-02、SE-05）：FTS5 trigram 分词，外部内容表，不重复保存文字（V-5）。
    ///
    /// 用触发器和条目表保持同步。不用 GRDB 的 `synchronize(withTable:)`：它在条目的任何一列变化时都重建这一行的索引，
    /// 更新使用次数等字段时也要重新分词。这里只在被索引的列变化时才更新索引。
    private static func createFullTextIndex(_ db: Database) throws {
        try db.execute(
            sql: """
                CREATE VIRTUAL TABLE item_fts USING fts5(
                    title, searchText, sourceAppName,
                    content='item', content_rowid='rowID', tokenize='trigram'
                );
                CREATE TRIGGER item_fts_after_insert AFTER INSERT ON item BEGIN
                    INSERT INTO item_fts(rowid, title, searchText, sourceAppName)
                    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName);
                END;
                CREATE TRIGGER item_fts_after_delete AFTER DELETE ON item BEGIN
                    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName)
                    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName);
                END;
                CREATE TRIGGER item_fts_after_update AFTER UPDATE OF title, searchText, sourceAppName ON item BEGIN
                    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName)
                    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName);
                    INSERT INTO item_fts(rowid, title, searchText, sourceAppName)
                    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName);
                END;
                """)
    }

    /// SE-07：全文索引增加 `recognizedText` 一列。FTS5 表不能加列，删掉重建后从条目表重新生成索引（`rebuild`）；
    /// 升级时只做一次。
    private static func recreateFullTextIndexWithRecognizedText(_ db: Database) throws {
        try db.execute(
            sql: """
                DROP TRIGGER item_fts_after_insert;
                DROP TRIGGER item_fts_after_delete;
                DROP TRIGGER item_fts_after_update;
                DROP TABLE item_fts;
                CREATE VIRTUAL TABLE item_fts USING fts5(
                    title, searchText, sourceAppName, recognizedText,
                    content='item', content_rowid='rowID', tokenize='trigram'
                );
                CREATE TRIGGER item_fts_after_insert AFTER INSERT ON item BEGIN
                    INSERT INTO item_fts(rowid, title, searchText, sourceAppName, recognizedText)
                    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName, new.recognizedText);
                END;
                CREATE TRIGGER item_fts_after_delete AFTER DELETE ON item BEGIN
                    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName, recognizedText)
                    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName, old.recognizedText);
                END;
                CREATE TRIGGER item_fts_after_update
                AFTER UPDATE OF title, searchText, sourceAppName, recognizedText ON item BEGIN
                    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName, recognizedText)
                    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName, old.recognizedText);
                    INSERT INTO item_fts(rowid, title, searchText, sourceAppName, recognizedText)
                    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName, new.recognizedText);
                END;
                INSERT INTO item_fts(item_fts) VALUES ('rebuild');
                """)
    }

    /// v19：补充性能优化所需的触发器守卫、物化大小表与经查询计划验证的高频部分/覆盖索引。
    private static func optimizePerformanceSchema(_ db: Database) throws {
        try db.execute(
            sql: """
                DROP TRIGGER item_fts_after_update;
                CREATE TRIGGER item_fts_after_update
                AFTER UPDATE OF title, searchText, sourceAppName, recognizedText ON item
                WHEN CAST(OLD.title AS BLOB) IS NOT CAST(NEW.title AS BLOB)
                    OR CAST(OLD.searchText AS BLOB) IS NOT CAST(NEW.searchText AS BLOB)
                    OR CAST(OLD.sourceAppName AS BLOB) IS NOT CAST(NEW.sourceAppName AS BLOB)
                    OR CAST(OLD.recognizedText AS BLOB) IS NOT CAST(NEW.recognizedText AS BLOB)
                BEGIN
                    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName, recognizedText)
                    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName, old.recognizedText);
                    INSERT INTO item_fts(rowid, title, searchText, sourceAppName, recognizedText)
                    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName, new.recognizedText);
                END;

                CREATE TABLE itemRepSize (
                    itemRowID INTEGER PRIMARY KEY NOT NULL REFERENCES item(rowID) ON DELETE CASCADE,
                    totalBytes INTEGER NOT NULL DEFAULT 0
                ) WITHOUT ROWID;
                INSERT INTO itemRepSize (itemRowID, totalBytes)
                SELECT itemRowID, SUM(length(data)) FROM representation GROUP BY itemRowID;
                CREATE TRIGGER representation_size_after_insert AFTER INSERT ON representation BEGIN
                    INSERT INTO itemRepSize (itemRowID, totalBytes) VALUES (new.itemRowID, length(new.data))
                    ON CONFLICT(itemRowID) DO UPDATE SET totalBytes = totalBytes + excluded.totalBytes;
                END;
                CREATE TRIGGER representation_size_after_delete AFTER DELETE ON representation BEGIN
                    UPDATE itemRepSize SET totalBytes = totalBytes - length(old.data) WHERE itemRowID = old.itemRowID;
                    DELETE FROM itemRepSize WHERE itemRowID = old.itemRowID AND totalBytes <= 0;
                END;
                CREATE TRIGGER representation_size_after_update AFTER UPDATE OF data, itemRowID ON representation BEGIN
                    UPDATE itemRepSize SET totalBytes = totalBytes - length(old.data) WHERE itemRowID = old.itemRowID;
                    DELETE FROM itemRepSize WHERE itemRowID = old.itemRowID AND totalBytes <= 0;
                    INSERT INTO itemRepSize (itemRowID, totalBytes) VALUES (new.itemRowID, length(new.data))
                    ON CONFLICT(itemRowID) DO UPDATE SET totalBytes = totalBytes + excluded.totalBytes;
                END;

                CREATE INDEX item_on_blobHash ON item(blobHash) WHERE blobHash IS NOT NULL;
                CREATE INDEX item_on_active_zone_createdAt
                    ON item(parentRowID, zone, deletedAt, createdAt DESC, rowID DESC)
                    WHERE parentRowID IS NULL AND deletedAt IS NULL;
                CREATE INDEX item_on_recentlyDeleted
                    ON item(parentRowID, zone, deletedAt DESC, rowID DESC)
                    WHERE parentRowID IS NULL AND deletedAt IS NOT NULL;
                CREATE INDEX item_on_pendingExtraction
                    ON item(deletedAt, isStack, createdAt DESC)
                    WHERE extractedAt IS NULL AND deletedAt IS NULL;
                CREATE INDEX item_on_pendingLink
                    ON item(kind, isSensitive, createdAt DESC, rowID DESC)
                    WHERE linkFetchedAt IS NULL AND deletedAt IS NULL;
                CREATE INDEX item_on_category_active
                    ON item(zone, isStack, parentRowID, deletedAt, category)
                    WHERE parentRowID IS NULL AND deletedAt IS NULL AND category IS NOT NULL;
                CREATE INDEX item_on_active_stack
                    ON item(isStack, zone, parentRowID, deletedAt, category)
                    WHERE isStack = 1 AND parentRowID IS NULL AND deletedAt IS NULL;
                CREATE INDEX item_on_categorySource
                    ON item(categorySource, createdAt DESC, rowID DESC)
                    WHERE categorySource IS NOT NULL;
                CREATE INDEX item_on_classificationRequest ON item(zone) WHERE classificationRequest IS NOT NULL;
                CREATE INDEX item_on_child_facets
                    ON item(parentRowID, deletedAt, kind, category)
                    WHERE parentRowID IS NOT NULL;
                CREATE INDEX representation_on_itemRowID_type
                    ON representation(itemRowID, type, itemIndex, position);
                CREATE INDEX collectionItem_on_itemRowID_addedAt
                    ON collectionItem(itemRowID, addedAt DESC, collectionRowID DESC);
                """)
    }
}

// MARK: - 条目

extension AppDatabase {
    /// 写入新条目和它的剪贴板格式，返回带有 `rowID` 的条目。
    @discardableResult
    public func insert(_ item: Item, representations: [Representation.Content] = []) throws -> Item {
        try writer.write { db in
            try Self.insert(item, representations: representations, in: db)
        }
    }

    /// 写入一个堆和其中的文件（ST-05）。
    @discardableResult
    public func insert(_ stack: Item, files: [Item]) throws -> Item {
        try writer.write { db in
            try Self.insert(stack, files: files, in: db)
        }
    }

    package static func insert(_ stack: Item, files: [Item], in db: Database) throws -> Item {
        var stack = stack
        stack.isStack = true
        let saved = try stack.inserted(db)
        for var file in files {
            file.parentRowID = saved.rowID
            try file.insert(db)
        }
        return saved
    }

    package static func insert(_ item: Item, representations: [Representation.Content], in db: Database) throws -> Item
    {
        let item = try item.inserted(db)
        guard let rowID = item.rowID else { return item }
        for representation in Representation.make(representations, itemRowID: rowID) {
            try representation.insert(db)
        }
        return item
    }

    /// 条目保存的剪贴板格式，按写入剪贴板的顺序排列（CB-03）。
    public func representations(of item: Item) throws -> [Representation] {
        try writer.read { db in
            try Representation.filter(Representation.Columns.itemRowID == item.rowID)
                .order(Representation.Columns.itemIndex, Representation.Columns.position)
                .fetchAll(db)
        }
    }

    /// 按稳定的条目 UUID 在同一只读事务中定位条目并读取其剪贴板格式，避免 SQLite 复用已删除的整数 rowID。
    public func itemAndRepresentations(id: Item.ID) throws -> (item: Item, representations: [Representation])? {
        try writer.read { db in
            guard let item = try Item.filter(Item.Columns.id == id).fetchOne(db),
                let rowID = item.rowID
            else { return nil }
            let representations = try Representation.filter(Representation.Columns.itemRowID == rowID)
                .order(Representation.Columns.itemIndex, Representation.Columns.position)
                .fetchAll(db)
            return (item, representations)
        }
    }

    /// 某个区域中没有删除的条目，最新的在前；数据库变化时给出新的结果（Sheet 卡片区用）。
    public func observeItems(in zone: Zone, limit: Int) -> AsyncValueObservation<[Item]> {
        ValueObservation.trackingConstantRegion { db in
            try Item.all().visible(in: zone).limit(limit).fetchAll(db)
        }
        .removeDuplicates()
        .values(in: writer)
    }

    /// 「最近删除」中的条目；数据库变化时给出新的结果。
    public func observeRecentlyDeletedItems(limit: Int) -> AsyncValueObservation<[Item]> {
        ValueObservation.trackingConstantRegion { db in
            try Item.all().recentlyDeleted().limit(limit).fetchAll(db)
        }
        .removeDuplicates()
        .values(in: writer)
    }

    /// 保存已有条目的全部字段。
    public func update(_ item: Item) throws {
        try update([item])
    }

    /// PRD-02 §9：存储方式转换时，整堆的文件和父条目在同一事务中更新。
    public func update(_ items: [Item]) throws {
        try writer.write { db in
            for item in items {
                try item.update(db)
            }
        }
    }

    /// JV-20、SE-02、PRD-02 §9：耗时转换完成后，只合并存储字段，保留期间产生的分类、摘录和使用记录。
    /// 显式指定区域时才修改区域；整堆仍在同一个事务中提交。
    public func updateStorage(_ items: [Item], zone: Zone?, at date: Date = .now) throws {
        try writer.write { db in try Self.updateStorage(items, zone: zone, at: date, in: db) }
    }

    package static func updateStorage(_ items: [Item], zone: Zone?, at date: Date = .now, in db: Database) throws {
        let rowIDs = Set(items.compactMap(\.rowID))
        for converted in items {
            guard var current = try Item.filter(Item.Columns.id == converted.id).fetchOne(db) else {
                throw RecordError.recordNotFound(
                    databaseTableName: Item.databaseTableName, key: ["id": converted.id.databaseValue])
            }
            var columns = ["storage", "blobHash", "byteSize", "originalPath", "bookmark", "health"]
            // D-90：堆中的文件跟着堆，单独转换的成员（父条目不在这一批中）自己进入库
            if zone == .library, current.zone != .library, current.parentRowID.map({ !rowIDs.contains($0) }) ?? true {
                current.addedAt = current.addedAt ?? current.createdAt
                current.createdAt = date
                columns.append(contentsOf: ["addedAt", "createdAt"])
            }
            current.storage = converted.storage
            current.blobHash = converted.blobHash
            current.byteSize = converted.byteSize
            current.originalPath = converted.originalPath
            current.bookmark = converted.bookmark
            current.health = converted.health
            if let zone {
                current.zone = zone
                columns.append("zone")
            }
            try current.update(db, columns: columns)
        }
        try Self.detachIncompatibleMembers(items.map(\.id), in: db)
    }

    /// CB-33、ST-23：在同一事务中更改条目及其子条目的区域，撤销钉住时也使用此操作。
    /// 不覆盖条目在此期间新增的使用记录等字段；文件的复制由 Storage 负责。
    /// D-90：进入库的条目按 `date` 排序，原来的时间记在 `addedAt`；堆中的文件跟着堆，时间不变。
    @discardableResult
    public func move(_ ids: [Item.ID], to zone: Zone, at date: Date = .now) throws -> Int {
        try writer.write { db in try Self.move(ids, to: zone, at: date, in: db) }
    }

    package static func move(_ ids: [Item.ID], to zone: Zone, at date: Date = .now, in db: Database) throws -> Int {
        if zone == .library {
            _ = try Item.filter(ids.contains(Item.Columns.id) && Item.Columns.zone != Zone.library.rawValue)
                .updateAll(
                    db, Item.Columns.addedAt.set(to: Item.Columns.addedAt ?? Item.Columns.createdAt),
                    Item.Columns.createdAt.set(to: date))
        }
        let count = try Self.withChildren(of: ids).updateAll(db, Item.Columns.zone.set(to: zone.rawValue))
        try Self.detachIncompatibleMembers(ids, in: db)
        return count
    }

    public func item(id: Item.ID) throws -> Item? {
        try writer.read { db in
            try Item.filter(Item.Columns.id == id).fetchOne(db)
        }
    }

    /// SH-12：独立快速查看只观察当前条目，不为了保持预览而保留整份卡片列表。
    public func observeItem(id: Item.ID) -> AsyncValueObservation<Item?> {
        ValueObservation.trackingConstantRegion { db in
            try Item.filter(Item.Columns.id == id).fetchOne(db)
        }
        .removeDuplicates()
        .values(in: writer)
    }

    /// D-88：为正在显示的长文本卡片读取一条正文，在数据库队列上计数，只交回字数。
    public func observeSearchTextCharacterCount(of item: Item) -> AsyncValueObservation<Int?> {
        let id = item.id
        let rowID = item.rowID
        return ValueObservation.trackingConstantRegion { db in
            let text = Item.select(Item.Columns.searchText, as: String.self)
                .filter(Item.Columns.id == id)
            // 按主键限制观察范围，同时核对稳定 ID，防止整数主键被其他条目复用。
            let request = rowID.map { text.filter(key: $0) } ?? text
            return try request.fetchOne(db)?.count
        }
        .removeDuplicates()
        .values(in: writer)
    }

    /// 堆中的文件，按放入的顺序（ST-05）。
    public func files(in stack: Item) throws -> [Item] {
        try writer.read { db in
            // ST-13：空堆移除后 rowID 可能被其他条目复用，旧卡片只能按稳定的 id 查找自己的成员。
            let parent = Item.select(Item.Columns.rowID).filter(Item.Columns.id == stack.id)
            return try Item.filter(parent.contains(Item.Columns.parentRowID)).order(Item.Columns.rowID).fetchAll(db)
        }
    }

    /// SH-20：文件堆卡片预览只需成员数量与首个文件，无需把整个堆的全部成员完整解码到内存。
    public func stackPreviewInfo(of stackID: Item.ID) throws -> (count: Int, firstFile: Item)? {
        try writer.read { db in
            guard
                let parentRowID = try Int64.fetchOne(
                    db, sql: "SELECT rowID FROM item WHERE id = ? AND isStack = 1", arguments: [stackID])
            else { return nil }
            let count = try Item.filter(Item.Columns.parentRowID == parentRowID).fetchCount(db)
            guard count > 0,
                let first = try Item.filter(Item.Columns.parentRowID == parentRowID)
                    .order(Item.Columns.rowID).fetchOne(db)
            else { return nil }
            return (count, first)
        }
    }

    /// 记录一次使用（粘贴、复制）：更新最后使用时间和次数（ST-11）。`movesToFront` 为 true 时同时把条目移到最前（CB-24）。
    public func markUsed(_ id: Item.ID, at date: Date = .now, movesToFront: Bool) throws {
        try markUsed([(id, date)], movesToFront: movesToFront)
    }

    /// CB-24、CB-25：多选粘贴/复制在单个写事务中批量更新使用时间与次数，只改元数据列，不触发全文索引重建。
    public func markUsed(_ entries: [(id: Item.ID, date: Date)], movesToFront: Bool) throws {
        guard !entries.isEmpty else { return }
        try writer.write { db in
            for (id, date) in entries {
                guard
                    let row = try Row.fetchOne(
                        db,
                        sql: "SELECT rowID, parentRowID, createdAt, addedAt FROM item WHERE id = ?",
                        arguments: [id])
                else { continue }
                let rowID: Int64 = row["rowID"]
                let parentRowID: Int64? = row["parentRowID"]
                let createdAt: Date = row["createdAt"]
                let addedAt: Date? = row["addedAt"]
                if movesToFront {
                    // D-46：移到最前不是新放进来，关闭分类期间的条目不能因为粘贴一次就自动发送
                    try db.execute(
                        sql: """
                            UPDATE item SET lastUsedAt = ?, useCount = useCount + 1, addedAt = ?, createdAt = ?
                            WHERE rowID = ?
                            """,
                        arguments: [date, addedAt ?? createdAt, date, rowID])
                } else {
                    try db.execute(
                        sql: "UPDATE item SET lastUsedAt = ?, useCount = useCount + 1 WHERE rowID = ?",
                        arguments: [date, rowID])
                }
                // ST-11、ST-13：使用展开后的子文件也算使用了它所在的堆，不能被闲置清理误删。
                if let parentRowID,
                    let parent = try Row.fetchOne(
                        db,
                        sql: "SELECT createdAt, addedAt, lastUsedAt FROM item WHERE rowID = ?",
                        arguments: [parentRowID])
                {
                    let parentLastUsedAt: Date = parent["lastUsedAt"]
                    let newParentLastUsedAt = max(parentLastUsedAt, date)
                    if movesToFront {
                        let parentCreatedAt: Date = parent["createdAt"]
                        let parentAddedAt: Date? = parent["addedAt"]
                        try db.execute(
                            sql: """
                                UPDATE item SET lastUsedAt = ?, useCount = useCount + 1, addedAt = ?, createdAt = ?
                                WHERE rowID = ?
                                """,
                            arguments: [newParentLastUsedAt, parentAddedAt ?? parentCreatedAt, date, parentRowID])
                    } else {
                        try db.execute(
                            sql: "UPDATE item SET lastUsedAt = ?, useCount = useCount + 1 WHERE rowID = ?",
                            arguments: [newParentLastUsedAt, parentRowID])
                    }
                }
            }
        }
    }

    /// ST-25：重命名条目，只改 wdrop 中的显示名。撤销时用 `isRenamed` 恢复原来的状态。
    public func rename(_ id: Item.ID, to title: String, isRenamed: Bool = true) throws {
        try writer.write { db in
            _ = try Item.filter(Item.Columns.id == id).updateAll(
                db, Item.Columns.title.set(to: title), Item.Columns.isRenamed.set(to: isRenamed))
            if let parent = try Row.fetchOne(
                db, sql: "SELECT parentRowID FROM item WHERE id = ?", arguments: [id])?["parentRowID"] as Int64?
            {
                try Self.refreshStacks([parent], in: db)
            }
        }
    }

    /// ST-26：替换文字类条目的内容和保存的格式。`source` 提供类型、标题、全文和指纹，用户手动的敏感标记优先（D-36）；
    /// 撤销时传入原来的条目和格式。分类不变：内容变了也不会自动重新发送（D-46），需要时用户手动重新分类（JV-21）。
    public func replaceContent(
        of id: Item.ID, with source: Item, representations: [Representation.Content]
    ) throws {
        try writer.write { db in
            guard var item = try Item.filter(Item.Columns.id == id).fetchOne(db), let rowID = item.rowID else {
                throw RecordError.recordNotFound(
                    databaseTableName: Item.databaseTableName, key: ["id": id.databaseValue])
            }
            item.kind = source.kind
            item.title = source.title
            item.isRenamed = source.isRenamed
            item.searchText = source.searchText
            item.contentHash = source.contentHash
            item.isPreviewOnly = source.isPreviewOnly
            item.isSensitive = item.sensitivityOverride ?? source.isSensitive
            // 链接改了之后，原来的网页标题不再适用
            item.linkFetchedAt = source.linkFetchedAt
            try item.update(
                db,
                columns: [
                    "kind", "title", "isRenamed", "searchText", "contentHash", "isPreviewOnly", "isSensitive",
                    "linkFetchedAt",
                ])
            try Representation.filter(Representation.Columns.itemRowID == rowID).deleteAll(db)
            for representation in Representation.make(representations, itemRowID: rowID) {
                try representation.insert(db)
            }
        }
    }

    /// 某个区域中没有删除的条目，最新的在前。
    public func items(in zone: Zone) throws -> [Item] {
        try writer.read { db in
            try Item.all().visible(in: zone).fetchAll(db)
        }
    }

    /// 「最近删除」中的条目，最近删除的在前。
    public func recentlyDeletedItems() throws -> [Item] {
        try writer.read { db in
            try Item.all().recentlyDeleted().fetchAll(db)
        }
    }

    /// 标记为已删除，只记录删除时间，期间可以恢复；堆中的子条目跟着一起处理。返回改动的条目数。
    ///
    /// 库中的条目进入「最近删除」，保留 30 天（ST-23）。剪贴板和暂存中的条目立即从列表中消失，
    /// 撤销期过后由清理彻底删除（CB-34、ST-14，见 `trimClipboardHistory`）。
    @discardableResult
    public func markDeleted(_ ids: [Item.ID], at date: Date = .now) throws -> Int {
        try deleteReversibly(ids, at: date).count
    }

    /// 恢复标记为已删除的条目：从「最近删除」恢复（MW-02），或撤销删除。返回改动的条目数。
    @discardableResult
    public func restore(_ ids: [Item.ID]) throws -> Int {
        try writer.write { db in
            try Self.withChildren(of: ids).updateAll(db, Item.Columns.deletedAt.set(to: nil))
        }
    }

    /// 彻底删除，不能恢复；堆中的子条目由外键一起删除。内容库中的文件由 Storage 清理。返回删除的顶层条目数。
    @discardableResult
    public func deletePermanently(_ ids: [Item.ID]) throws -> Int {
        try writer.write { db in
            let parents = try Item.filter(ids.contains(Item.Columns.id)).fetchAll(db).compactMap(\.parentRowID)
            let count = try Item.filter(ids.contains(Item.Columns.id)).deleteAll(db)
            try Self.refreshStacks(parents, in: db)
            return count
        }
    }

    /// 这些条目，以及以它们为堆的子条目。
    static func withChildren(of ids: [Item.ID]) -> QueryInterfaceRequest<Item> {
        let parents = Item.select(Item.Columns.rowID).filter(ids.contains(Item.Columns.id))
        return Item.filter(ids.contains(Item.Columns.id) || parents.contains(Item.Columns.parentRowID))
    }
}
