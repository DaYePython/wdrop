import Core
import Foundation
import Testing

@testable import Search

/// Sheet 中的搜索（SE-02、SE-04、SE-05）。
struct ItemSearchTests {
    private let database: AppDatabase

    init() throws {
        database = try AppDatabase.inMemory()
    }

    @discardableResult
    private func insert(
        _ title: String, text: String = "", app: String? = nil, zone: Zone = .clipboard, daysAgo: Double = 0
    ) throws -> Item {
        try database.insert(
            Item(
                zone: zone, kind: .text, title: title, searchText: text, sourceAppName: app,
                createdAt: .now.addingTimeInterval(-daysAgo * 86_400)))
    }

    private func titles(_ query: String, in scope: ItemSearch.Scope = .zone(.clipboard)) throws -> [String] {
        guard let search = ItemSearch(query, in: scope, limit: 50) else { return [] }
        return try database.items(matching: search).map(\.title)
    }

    /// SE-05、SE-07：放大补识别的文字同时进入两字子串匹配和长词全文索引。
    @Test func imageRecognitionMatchesShortAndLongQueries() throws {
        let image = try database.insert(Item(zone: .clipboard, kind: .image, title: "截图"))
        try database.saveRecognition("套䬸限额\n套餐限额", for: image.id)

        #expect(try titles("套餐") == ["截图"])
        #expect(try titles("套餐限额") == ["截图"])
    }

    @Test func imageRecognitionIgnoresSpacesBetweenChineseCharacters() throws {
        let image = try database.insert(Item(zone: .clipboard, kind: .image, title: "收入图"))
        try database.saveRecognition("年 人 百 万 的 高 收 人 家 庭", for: image.id)

        #expect(try database.item(id: image.id)?.recognizedText == "年人百万的高收入家庭")
        #expect(try titles("百万") == ["收入图"])
        #expect(try titles("高收入") == ["收入图"])
    }

    @Test func blankQueryIsNotASearch() {
        #expect(ItemSearch("  ", in: .zone(.clipboard), limit: 50) == nil)
    }

    @Test func searchesTitleTextAndSourceApp() throws {
        try insert("周报", text: "明天下午的会议纪要")
        try insert("地址", app: "企业微信")
        try insert("无关")

        #expect(try titles("会议纪") == ["周报"])
        #expect(try titles("企业微信") == ["地址"])
    }

    /// SE-07：图片中识别出的文字能搜到图片，长词走全文索引，1–2 个字的词走子串匹配。
    @Test func findsImagesByRecognizedText() throws {
        let screenshot = try database.insert(Item(zone: .clipboard, kind: .image, title: "截屏"))
        try database.saveRecognition("登机牌 座位 32A\nBoarding pass", for: screenshot.id)
        try insert("无关")

        #expect(try titles("登机牌") == ["截屏"])
        #expect(try titles("boarding") == ["截屏"])
        #expect(try titles("座位") == ["截屏"])
        #expect(try titles("32") == ["截屏"])
    }

    /// 本地引用图片保存的 OCR 文字参与和副本图片相同的搜索。
    @Test func findsReferencedImagesByRecognizedText() throws {
        let image = try database.insert(
            Item(zone: .library, storage: .reference, kind: .image, title: "本地引用图"))
        try database.saveRecognition("年 人 百 万", for: image.id)

        #expect(try titles("百万", in: .zone(.library)) == ["本地引用图"])
        #expect(try titles("年人百万", in: .zone(.library)) == ["本地引用图"])
    }

    /// SE-02、ST-05：堆中文件的正文摘录命中整个堆，子条目不单独出现；长词和短词都一样。
    @Test func findsStacksByTheirFilesText() throws {
        let files = ["预算.docx", "纪要.pdf"].map { name in
            var file = Item(zone: .library, kind: .document, title: name, searchText: "/tmp/\(name)")
            file.blobHash = String(repeating: "a", count: 64)
            return file
        }
        try database.insert(Item(zone: .library, kind: .document, title: "两份文档"), files: files)
        try database.saveExtraction("第四季度预算草稿", for: files[0].id)
        try database.saveExtraction("ORCHIDALPHA meeting", for: files[1].id)

        #expect(try titles("预算草稿", in: .zone(.library)) == ["两份文档"])
        #expect(try titles("orchidalpha", in: .zone(.library)) == ["两份文档"])
        #expect(try titles("季度", in: .zone(.library)) == ["两份文档"])
    }

    /// SE-07、ST-05：堆中图片的文字命中整个堆，子条目不单独出现；长词和短词都一样。
    @Test func findsStacksByTheirImagesText() throws {
        let files = [
            Item(zone: .shelf, kind: .image, title: "a.png"), Item(zone: .shelf, kind: .image, title: "b.png"),
        ]
        try database.insert(Item(zone: .shelf, kind: .image, title: "两张截图"), files: files)
        try database.saveRecognition("ORCHIDALPHA 6201", for: files[0].id)
        try database.saveRecognition("VIOLETBETA 8502", for: files[1].id)

        #expect(try titles("ORCHIDALPHA", in: .zone(.shelf)) == ["两张截图"])
        #expect(try titles("violetbeta", in: .zone(.shelf)) == ["两张截图"])
        #expect(try titles("62", in: .zone(.shelf)) == ["两张截图"])
    }

    /// SE-05：1–2 个字的词用子串匹配，按时间倒序；英文不区分大小写。
    @Test func shortTermsUseSubstringMatching() throws {
        try insert("旧的会议", daysAgo: 2)
        try insert("新的会议", daysAgo: 1)
        try insert("AB test")

        #expect(try titles("会议") == ["新的会议", "旧的会议"])
        #expect(try titles("ab") == ["AB test"])
    }

    @Test func allTermsMustMatch() throws {
        try insert("会议纪要 周一")
        try insert("会议纪要 周五")

        #expect(try titles("会议纪要 周五") == ["会议纪要 周五"])
    }

    /// SE-04：同样相关时，越新的条目越靠前。
    @Test func newerItemsRankHigher() throws {
        try insert("invoice old", daysAgo: 90)
        try insert("invoice new", daysAgo: 1)

        #expect(try titles("invoice") == ["invoice new", "invoice old"])
    }

    @Test func staysInsideTheScope() throws {
        try insert("发票 剪贴板")
        try insert("发票 库", zone: .library)
        let deleted = try insert("发票 已删除", zone: .library)
        try database.markDeleted([deleted.id])

        #expect(try titles("发票") == ["发票 剪贴板"])
        #expect(try titles("发票", in: .zone(.library)) == ["发票 库"])
        #expect(try titles("发票", in: .recentlyDeleted) == ["发票 已删除"])
    }

    @Test func quotesAndWildcardsAreLiteral() throws {
        try insert("100% \"done\"")
        try insert("100 done")

        #expect(try titles("0%") == ["100% \"done\""])
        #expect(try titles("\"done\"") == ["100% \"done\""])
    }

    /// SE-02、ST-25：父堆改名后，长词全文搜索和短词子串搜索仍能找到成员的新名称。
    @Test(arguments: ["XYQUANTUMRECEIPT", "报销票据"])
    func renamedMemberRemainsSearchableInsideRenamedStack(_ name: String) throws {
        let files = ["alpha.txt", "beta.txt"].map { name in
            var file = Item(zone: .library, storage: .reference, kind: .file, title: name)
            file.lastKnownPath = "/documents/\(name)"
            return file
        }
        let stack = try database.insert(
            Item(zone: .library, storage: .reference, kind: .file, title: "Original group"), files: files)
        let file = try #require(try database.files(in: stack).first)
        try database.rename(stack.id, to: "ArchiveFolder")
        try database.rename(file.id, to: name)
        for query in [name, String(name.prefix(2)), "alpha.txt", "ArchiveFolder"] {
            #expect(try titles(query, in: .zone(.library)) == ["ArchiveFolder"])
        }
        let deletion = try database.deleteReversibly([file.id])
        #expect(try titles(name, in: .zone(.library)).isEmpty)
        #expect(try titles(name, in: .recentlyDeleted) == [name])
        try database.undoDeletion(deletion)
        #expect(try titles(name, in: .zone(.library)) == ["ArchiveFolder"])
        try database.rename(file.id, to: file.title, isRenamed: false)
        #expect(try titles(name, in: .zone(.library)).isEmpty)
        #expect(try titles("alpha.txt", in: .zone(.library)) == ["ArchiveFolder"])
    }

    @Test func relocatedMemberIsSearchableInsideRenamedStack() throws {
        let file = Item(zone: .library, storage: .reference, kind: .file, title: "old.txt")
        let stack = try database.insert(
            Item(zone: .library, storage: .reference, kind: .file, title: "Original group"), files: [file])
        let member = try #require(try database.files(in: stack).first)
        try database.rename(stack.id, to: "ArchiveFolder")
        try database.relocateReference(
            member.id, bookmark: Data(), path: "/documents/XY-RELOCATED.txt", title: "XY-RELOCATED.txt")
        for query in ["XY-RELOCATED", "XY"] {
            #expect(try titles(query, in: .zone(.library)) == ["ArchiveFolder"])
        }
    }
}
