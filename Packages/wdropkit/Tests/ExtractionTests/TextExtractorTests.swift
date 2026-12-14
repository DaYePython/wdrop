import AppKit
import Core
import CoreText
import Foundation
import Storage
import Testing
import UniformTypeIdentifiers

@testable import Extraction

/// 正文摘录（PRD-03 §5.2）。每个测试使用自己的临时目录。
final class TextExtractorTests {
    private let directory: URL

    init() throws {
        directory = URL.temporaryDirectory.appending(path: "wdrop-extraction-\(UUID())")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    deinit {
        try? FileManager.default.removeItem(at: directory)
    }

    private func file(_ name: String, _ data: Data) throws -> URL {
        let url = directory.appending(path: name)
        try data.write(to: url)
        return url
    }

    private func extract(_ url: URL, limit: Int = TextExtractor.defaultLimit) -> TextExtractor.Result {
        TextExtractor.extract(from: url, type: TextExtractor.type(forFileName: url.lastPathComponent), limit: limit)
    }

    /// 每页一行文字的 PDF，文字用 Core Text 绘制，PDFKit 能读出来。
    private func pdf(_ name: String, pages: [String]) throws -> URL {
        let url = directory.appending(path: name)
        var box = CGRect(x: 0, y: 0, width: 612, height: 792)
        let context = try #require(CGContext(url as CFURL, mediaBox: &box, nil))
        for text in pages {
            context.beginPDFPage(nil)
            let line = CTLineCreateWithAttributedString(
                NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 14)]))
            context.textPosition = CGPoint(x: 72, y: 700)
            CTLineDraw(line, context)
            context.endPDFPage()
        }
        context.closePDF()
        return url
    }

    /// Scripts/test-rust-extraction.sh opens this same temporary database in GPUI.
    @Test func extractedLibraryForRust() async throws {
        let root =
            ProcessInfo.processInfo.environment["WDROP_EXTRACTION_FIXTURE"]
            .map { URL(fileURLWithPath: $0, isDirectory: true) } ?? directory
        let store = root.appending(path: "Library")
        try FileManager.default.createDirectory(at: store, withIntermediateDirectories: false)
        let library = Library.open(at: AppPaths(root: store))
        if let error = library.databaseError { throw error }
        let report = try pdf("report.pdf", pages: ["Solstice report", "Second page", "Third page", "ExcludedPage"])
        let note = try file("notes.txt", Data((String(repeating: "段落", count: 600) + "\n星河纪要").utf8))
        let image = try file("image.png", TestImages.png(["Quarterly budget review"]))
        for url in [report, note, image] {
            _ = try library.addFiles([url], to: .library, as: .copy)
        }
        await ExtractionService(library: library).processBacklog()
        await TextRecognitionService(library: library).processBacklog()
        #expect(try library.database.itemsNeedingExtraction(limit: 1).isEmpty)
        #expect(try library.database.itemsNeedingRecognition(limit: 1).isEmpty)
    }

    // MARK: - PDF

    @Test func pdfTakesTheFirstThreePages() throws {
        let url = try pdf("报告.pdf", pages: ["page one", "page two", "page three", "page four"])

        let result = extract(url)

        let text = try #require(result.text)
        #expect(text.contains("page one") && text.contains("page three"))
        #expect(!text.contains("page four"))
        #expect(result.pageCount == 4)
    }

    @Test func pdfKeepsChineseText() throws {
        let result = extract(try pdf("发票.pdf", pages: ["发票号码 12345"]))
        #expect(result.text?.contains("发票号码") == true)
    }

    @Test func damagedPDFHasNoText() throws {
        let result = extract(try file("坏的.pdf", Data("not a pdf".utf8)))
        #expect(result == TextExtractor.Result())
    }

    // MARK: - 文本

    @Test func plainTextStopsAtTheLimit() throws {
        let url = try file("错误日志.log", Data(String(repeating: "日志报错 ", count: 2_000).utf8))

        let text = try #require(extract(url, limit: 100).text)

        // 第 100 个字是空格，不以空白结尾
        #expect(text.count == 99)
        #expect(!text.hasSuffix(" "))
        #expect(text.hasPrefix("日志报错 日志报错"))
        #expect(try #require(extract(url, limit: 98).text).count == 98)
    }

    /// 只读文件开头时可能切开最后一个字。
    @Test func cutInTheMiddleOfACharacterStillDecodes() throws {
        // 每个汉字 3 个字节；limit 5 时读 20 个字节，最后一个字只读到 2 个字节
        let url = try file("a.txt", Data(String(repeating: "汉", count: 10).utf8))
        #expect(extract(url, limit: 5).text == "汉汉汉汉汉")
    }

    @Test func otherEncodingsAreDetected() throws {
        let text = String(repeating: "发票号码：一二三四五六七八九十。合同协议与付款记录。\n", count: 20)
        let gbk = CFStringConvertEncodingToNSStringEncoding(CFStringEncoding(CFStringEncodings.GB_18030_2000.rawValue))
        let url = try file("gbk.txt", try #require(text.data(using: String.Encoding(rawValue: gbk))))

        #expect(extract(url).text?.hasPrefix("发票号码") == true)
    }

    @Test func markdownAndCodeAreText() throws {
        #expect(extract(try file("README.md", Data("# 标题\n\n正文".utf8))).text == "# 标题\n正文")
        #expect(extract(try file("main.swift", Data("print(\"hi\")".utf8))).text == "print(\"hi\")")
    }

    /// 内容库中的文件按指纹存放，没有扩展名，按条目的文件名判断类型。
    @Test func fileWithoutExtensionUsesTheGivenType() throws {
        let url = try file("e3b0c44298fc", Data("会议纪要".utf8))
        #expect(TextExtractor.extract(from: url, type: .plainText).text == "会议纪要")
    }

    // MARK: - 文档

    @Test func richTextDocuments() throws {
        let text = NSAttributedString(string: "合同协议 contract")
        let range = NSRange(location: 0, length: text.length)
        let rtf = try text.data(from: range, documentAttributes: [.documentType: NSAttributedString.DocumentType.rtf])
        let docx = try text.data(
            from: range, documentAttributes: [.documentType: NSAttributedString.DocumentType.officeOpenXML])

        #expect(extract(try file("a.rtf", rtf)).text == "合同协议 contract")
        #expect(extract(try file("a.docx", docx)).text == "合同协议 contract")
    }

    @Test func htmlSkipsScriptsAndStyles() throws {
        let html =
            "<html><head><style>p { color: red }</style></head><body><p>会议纪要</p><script>alert(1)</script></body></html>"
        let text = try #require(extract(try file("a.html", Data(html.utf8))).text)
        #expect(text == "会议纪要")
    }

    @Test func otherFilesHaveNoText() throws {
        #expect(extract(try file("a.zip", Data([0x50, 0x4b, 0x03, 0x04]))).text == nil)
        #expect(extract(try file("a.png", Data([0x89, 0x50, 0x4e, 0x47]))).text == nil)
        #expect(extract(try file("empty.txt", Data())).text == nil)
    }

    @Test func whitespaceIsCollapsed() {
        #expect(TextExtractor.tidy("  a  \t b\n\n\n c  ", limit: 100) == "a b\nc")
        #expect(TextExtractor.tidy(" \n ", limit: 100) == nil)
    }
}
