import Core
import Foundation
import Storage
import Testing
import UniformTypeIdentifiers

@testable import Extraction

/// 图片中的文字在后台识别后写回数据库（SE-07）。识别本身由测试替换，不运行 Vision。
final class TextRecognitionServiceTests {
    private let root: URL
    private let files: URL
    private let library: Library

    init() throws {
        root = URL.temporaryDirectory.appending(path: "wdrop-recognition-service-\(UUID())")
        files = root.appending(path: "Files")
        try FileManager.default.createDirectory(at: files, withIntermediateDirectories: true)
        library = Library(
            database: try AppDatabase.inMemory(),
            store: ContentStore(paths: AppPaths(root: root.appending(path: "wdrop"))))
    }

    deinit {
        try? FileManager.default.removeItem(at: root)
    }

    /// 记下送去识别的图片，返回预先给定的文字。
    private final class Recognizer: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [TextRecognizer.Source] = []
        var sources: [TextRecognizer.Source] { lock.withLock { stored } }

        func recognize(_ source: TextRecognizer.Source) -> String? {
            lock.withLock { stored.append(source) }
            switch source {
            case .file(let url): return "文件中的文字 \(url.lastPathComponent.prefix(8))"
            case .data(let data): return String(data: data, encoding: .utf8).map { "剪贴板中的文字 \($0)" }
            }
        }
    }

    private func service(_ recognizer: Recognizer, isDataless: @escaping @Sendable (URL) -> Bool = { _ in false })
        -> TextRecognitionService
    {
        TextRecognitionService(library: library, isDataless: isDataless) { recognizer.recognize($0) }
    }

    private func file(_ name: String) throws -> URL {
        let url = files.appending(path: name)
        try Data("图片内容 \(name)".utf8).write(to: url)
        return url
    }

    private func saved(_ item: Item) throws -> Item {
        try #require(try library.database.item(id: item.id))
    }

    /// 剪贴板中的图片读取保存的图片格式；暂存、库中的图片读取文件。其他类型不识别。
    @Test func recognizesClipboardImagesAndImageFiles() async throws {
        let clipboard = try library.database.insert(
            Item(zone: .clipboard, kind: .image, title: ""),
            representations: [
                .init(itemIndex: 0, type: UTType.utf8PlainText.identifier, data: Data("不是图片".utf8)),
                .init(itemIndex: 0, type: UTType.png.identifier, data: Data("截图".utf8)),
            ])
        let copy = try library.addFiles([try file("票据.png")], to: .library, as: .copy)
        let text = try library.addFiles([try file("说明.txt")], to: .shelf, as: .copy)
        let recognizer = Recognizer()

        await service(recognizer).processBacklog()

        #expect(try saved(clipboard).recognizedText == "剪贴板中的文字 截图")
        #expect(try saved(copy).recognizedText?.hasPrefix("文件中的文字") == true)
        #expect(try saved(text).recognizedAt == nil)
        #expect(recognizer.sources.count == 2)
        #expect(try library.database.itemsNeedingRecognition(limit: 10).isEmpty)
    }

    /// 堆本身不识别，其中的图片各自识别；文字汇总到堆上，搜索时命中整个堆。
    @Test func imagesInAStackAreRecognizedOneByOne() async throws {
        let stack = try library.addFiles([try file("a.png"), try file("b.jpg")], to: .shelf, as: .copy)

        await service(Recognizer()).processBacklog()

        let children = try library.database.files(in: stack)
        #expect(children.allSatisfy { $0.recognizedText != nil })
        #expect(try saved(stack).recognizedAt == nil)
        #expect(try saved(stack).recognizedText == children.compactMap(\.recognizedText).joined(separator: "\n"))
    }

    /// CB-03：一次复制多张图片时，每张（每个 itemIndex）都识别，跳过读不了的格式，文字按顺序汇总。
    @Test func everyImageInAClipboardRecordIsRecognized() async throws {
        let record = try library.database.insert(
            Item(zone: .clipboard, kind: .image, title: ""),
            representations: [
                .init(itemIndex: 0, type: UTType.tiff.identifier, data: Data("坏的格式".utf8)),
                .init(itemIndex: 0, type: UTType.png.identifier, data: Data("第一张".utf8)),
                .init(itemIndex: 1, type: UTType.png.identifier, data: Data("第二张".utf8)),
            ])
        let recognizer = Recognizer()

        await TextRecognitionService(
            library: library, isDataless: { _ in false },
            isReadable: { String(decoding: $0, as: UTF8.self).hasPrefix("坏") == false }
        ) { recognizer.recognize($0) }.processBacklog()

        #expect(try saved(record).recognizedText == "剪贴板中的文字 第一张\n剪贴板中的文字 第二张")
        #expect(recognizer.sources.count == 2)
    }

    /// 审查中用真实 Vision 复现的两种情况：剪贴板中一次复制的两张图片、拖进来的两张图片组成的堆，
    /// 每张图片的文字都要能用来找到条目。
    @Test(.timeLimit(.minutes(2)))
    func realImagesInRecordsAndStacksAreAllRecognized() async throws {
        let first = try TestImages.png(["ORCHIDALPHA 6201"])
        let second = try TestImages.png(["VIOLETBETA 8502"])
        let record = try library.database.insert(
            Item(zone: .clipboard, kind: .image, title: ""),
            representations: [
                .init(itemIndex: 0, type: UTType.png.identifier, data: first),
                .init(itemIndex: 1, type: UTType.png.identifier, data: second),
            ])
        let urls = [files.appending(path: "first.png"), files.appending(path: "second.png")]
        try first.write(to: urls[0])
        try second.write(to: urls[1])
        let stack = try library.addFiles(urls, to: .shelf, as: .copy)

        await TextRecognitionService(library: library).processBacklog()

        for item in [record, stack] {
            let text = try #require(try saved(item).recognizedText)
            #expect(text.contains("ORCHIDALPHA"))
            #expect(text.contains("VIOLETBETA"))
        }
    }

    /// PRD-02 §12：引用的图片还没有下载到本地时不读取，只记下识别过；没有文字时同样只记下。
    @Test func datalessReferencesAreNotRead() async throws {
        let reference = try library.addFiles([try file("云端.png")], to: .shelf, as: .reference)
        let recognizer = Recognizer()

        await service(recognizer, isDataless: { _ in true }).processBacklog()

        #expect(try saved(reference).recognizedAt != nil)
        #expect(try saved(reference).recognizedText == nil)
        #expect(recognizer.sources.isEmpty)
    }

    /// PRD-02 §12：本地可读的引用图片应读取原文件并保存 OCR 文字。
    @Test func readableReferenceImagesAreRecognized() async throws {
        let reference = try library.addFiles([try file("引用.png")], to: .library, as: .reference)
        let recognizer = Recognizer()

        await service(recognizer).processBacklog()

        #expect(try saved(reference).storage == .reference)
        #expect(try saved(reference).recognizedText == "文件中的文字引用.png")
        #expect(try saved(reference).recognizedAt != nil)
        #expect(recognizer.sources.count == 1)
        #expect(try library.database.itemsNeedingRecognition(limit: 10).isEmpty)
    }

    /// 识别到一半 App 退出或任务被取消：不能记成「没有文字」，下次继续识别。
    @Test(.timeLimit(.minutes(1)))
    func cancellationLeavesTheImageQueued() async throws {
        let image = try library.addFiles([try file("大图.png")], to: .library, as: .copy)
        let started = AsyncStream.makeStream(of: Void.self)
        let service = TextRecognitionService(
            library: library, isDataless: { _ in false },
            recognize: { _ in
                started.continuation.yield()
                try? await Task.sleep(for: .seconds(30))
                return nil
            })
        let task = Task { await service.processBacklog() }
        for await _ in started.stream { break }

        task.cancel()
        await task.value

        #expect(try saved(image).recognizedAt == nil)
        #expect(try library.database.itemsNeedingRecognition(limit: 10).map(\.id) == [image.id])
    }
}
