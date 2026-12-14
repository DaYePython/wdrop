import Core
import Foundation
import GRDB
import ImageIO
import Storage
import Testing
import UniformTypeIdentifiers

@testable import Agent
@testable import AgentProtocol

@MainActor
@Suite struct AgentReadTests {
    @Test func searchSchemaListsTheSupportedItemKinds() throws {
        let schema = AgentTool.searchItems.definition["inputSchema"]
        let kinds = try #require(schema?["properties"]?["kind"]?["enum"]?.array)
        #expect(kinds == ItemKind.allCases.map { AgentJSON.string($0.rawValue) })
    }

    @Test func excludingALegacySessionSourceStillHidesTheMigratedItem() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        try fixture.allow()
        let legacy = Item.agentSourceIdentifier(for: "helper:123:1:0")
        let item = try fixture.database.insert(
            Item(
                zone: .shelf, kind: .text, title: "Migrated note",
                sourceApp: Item.agentSourceIdentifier(for: "runtime:node")))
        try await fixture.database.writer.write { db in
            try db.execute(sql: "UPDATE item SET legacyAgentSource = ? WHERE id = ?", arguments: [legacy, item.id])
        }
        fixture.policy.excludedApps = [legacy]
        let service = fixture.service()
        #expect(ids(await fixture.call(service, .searchItems)).isEmpty)
        #expect(await fixture.get(service, item).error == .notFound)
    }

    @Test func defaultsAndStoredDecisionControlEveryRequest() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        let service = fixture.service()
        let clipboard = try fixture.database.insert(Item(zone: .clipboard, kind: .text, title: "Clipboard"))
        let shelf = try fixture.database.insert(Item(zone: .shelf, kind: .text, title: "Shelf"))
        fixture.policy.isEnabled = false
        let disabled = await fixture.call(service, .searchItems)
        #expect(disabled.error == .unavailable)
        #expect(try fixture.database.agentClient(fixture.peer.key) == nil)

        fixture.policy.isEnabled = true
        let unapproved = await fixture.get(service, shelf)
        #expect(unapproved.error == .approvalRequired)
        try fixture.allow()
        let read = await fixture.get(service, shelf)
        #expect(read.error == nil)
        let deniedClipboard = await fixture.get(service, clipboard)
        #expect(deniedClipboard.error == .zoneNotAllowed)
        let write = await fixture.call(service, .addToShelf, ["text": "fixture"])
        #expect(write.error == .writeNotAllowed)

        try fixture.database.setAgentDecision(.denied, for: fixture.peer.key)
        let revoked = await fixture.get(service, shelf)
        #expect(revoked.error == .accessDenied)
    }

    @Test func reopenedLibraryAppliesTheApprovedScopeToReadsAndWrites() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        let service = fixture.service()
        let note = try fixture.database.insert(Item(zone: .library, kind: .text, title: "Approved note"))
        #expect(await fixture.get(service, note).error == .approvalRequired)
        try fixture.allow()
        try fixture.database.updateAgentAccess(for: fixture.peer.key) { access in
            access.readZones = [.library]
            access.mayWrite = false
        }
        let reopened = Library.open(at: fixture.library.store.paths)
        let restored = AgentAccessService(
            library: reopened,
            policy: {
                var policy = AgentAccessPolicy(isEnabled: true)
                policy.mayWrite = true
                return policy
            })
        let hidden = try reopened.database.insert(Item(zone: .shelf, kind: .text, title: "Outside scope"))
        #expect(await fixture.get(restored, note).error == nil)
        #expect(await fixture.get(restored, hidden).error == .zoneNotAllowed)
        #expect(await fixture.call(restored, .addToShelf, ["text": "blocked"]).error == .writeNotAllowed)
        let stale = Item(zone: .library, kind: .text, title: "Missing")
        #expect(await fixture.get(restored, stale).error == .notFound)
        try reopened.database.setAgentDecision(.denied, for: fixture.peer.key)
        #expect(await fixture.get(service, note).error == .accessDenied)
    }

    @Test func hiddenItemsAreFilteredBeforePagingAndCannotBeReadByID() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        try fixture.allow()
        fixture.policy.excludedApps = ["test.ignored"]
        fixture.policy.zones.insert(.clipboard)
        let service = fixture.service()
        let now = Date.now
        var sensitive = Item(zone: .library, kind: .text, title: "needle sensitive")
        sensitive.isSensitive = true
        sensitive = try fixture.database.insert(sensitive)
        var deleted = Item(zone: .shelf, kind: .text, title: "needle undo")
        deleted.deletedAt = now
        deleted = try fixture.database.insert(deleted)
        let ignored = try fixture.database.insert(
            Item(zone: .library, kind: .text, title: "needle ignored", sourceApp: "test.IGNORED"))
        var oldClipboard = Item(zone: .clipboard, kind: .text, title: "needle old, moved to front")
        oldClipboard.addedAt = now.addingTimeInterval(-25 * 3600)
        oldClipboard = try fixture.database.insert(oldClipboard)

        var restrictedChild = Item(zone: .library, kind: .file, title: "needle hidden member")
        restrictedChild.isSensitive = true
        let visibleChild = Item(zone: .library, kind: .file, title: "needle sibling")
        let stack = try fixture.database.insert(
            Item(zone: .library, kind: .file, title: "needle stack with aggregate text"),
            files: [restrictedChild, visibleChild])
        let visible = try fixture.database.insert(Item(zone: .library, kind: .text, title: "needle allowed"))

        let page = await fixture.call(service, .searchItems, ["query": "needle", "limit": .integer(1)])
        #expect(ids(page) == [visible.id])
        #expect(page.data["next_cursor"] == nil)
        for item in [sensitive, deleted, ignored, stack, restrictedChild, visibleChild] {
            let result = await fixture.get(service, item)
            #expect(result.error == .notFound)
            let exported = await fixture.call(service, .exportItemFile, ["id": .string(item.id.uuidString)])
            #expect(exported.error == .notFound)
        }
        let clipboard = await fixture.get(service, oldClipboard)
        #expect(clipboard.error == .zoneNotAllowed)
        sensitive.isSensitive = false
        try fixture.database.update(sensitive)
        let restored = await fixture.get(service, sensitive)
        #expect(restored.error == nil)
    }

    @Test func searchFiltersAndPageBoundaryKeepVisibleOrder() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        try fixture.allow()
        let service = fixture.service()
        let now = Date.now.addingTimeInterval(-10)
        var original = Item(
            zone: .library, kind: .text, title: "First", sourceApp: "com.fixture", sourceAppName: "Fixture",
            createdAt: now)
        original.category = "invoice"
        let older = try fixture.database.insert(original)
        original.id = UUID()
        let newer = try fixture.database.insert(original)
        let first = await fixture.call(
            service, .searchItems, ["category": "发票", "source_app": "fixture", "limit": .integer(1)])
        #expect(ids(first) == [newer.id])
        let cursor = try #require(first.data["next_cursor"])
        _ = try fixture.database.insert(Item(zone: .shelf, kind: .text, title: "Arrived later"))
        let second = await fixture.call(service, .searchItems, ["cursor": cursor, "limit": .integer(1)])
        #expect(ids(second) == [older.id])
        #expect(second.data["next_cursor"] == nil)
    }

    @Test func fileExportIsIndependentAndNeverChangesUsage() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        try fixture.allow()
        let service = fixture.service()
        let source = fixture.folder.appending(path: "original.txt")
        try Data("original data".utf8).write(to: source)
        let item = try fixture.library.addFiles([source], to: .shelf, as: .copy)
        let before = try #require(try fixture.database.item(id: item.id))
        let read = await fixture.get(service, item)
        #expect(read.error == nil)
        #expect(read.data["text"] == nil)
        let exported = await fixture.call(service, .exportItemFile, ["id": .string(item.id.uuidString)])
        let path = try #require(exported.data["path"]?.string)
        #expect(path.hasPrefix(fixture.library.store.paths.outbox.path + "/"))
        #expect(!path.contains("/blobs/"))
        #expect(exported.data["expires_at"] != nil)
        try Data("agent edited".utf8).write(to: URL(filePath: path))
        let stored = try #require(fixture.library.currentURL(of: item))
        #expect(try String(contentsOf: stored, encoding: .utf8) == "original data")
        #expect(try fixture.database.item(id: item.id) == before)

        let external = try fixture.library.addFiles([source], to: .shelf, as: .reference)
        let original = await fixture.call(service, .exportItemFile, ["id": .string(external.id.uuidString)])
        let originalPath = try #require(original.data["path"]?.string)
        #expect(URL(filePath: originalPath).resolvingSymlinksInPath() == source.resolvingSymlinksInPath())
        #expect(original.data["expires_at"] == nil)

        let reference = try fixture.library.addFiles([stored], to: .shelf, as: .reference)
        let refused = await fixture.call(service, .exportItemFile, ["id": .string(reference.id.uuidString)])
        #expect(refused.error == .fileUnavailable)

        let directory = fixture.folder.appending(path: "folder")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        try FileManager.default.createSymbolicLink(at: directory.appending(path: "escape"), withDestinationURL: stored)
        let linked = try fixture.library.addFiles([directory], to: .shelf, as: .copy)
        let unsafe = await fixture.call(service, .exportItemFile, ["id": .string(linked.id.uuidString)])
        #expect(unsafe.error == .needsUser)
        let externalFolder = try fixture.library.addFiles([directory], to: .shelf, as: .reference)
        let unsafeReference = await fixture.call(
            service, .exportItemFile, ["id": .string(externalFolder.id.uuidString)])
        #expect(unsafeReference.error == .needsUser)
        #expect(try FileManager.default.contentsOfDirectory(atPath: fixture.library.store.paths.outbox.path).count == 1)
    }

    @Test func jpegPhotoPreviewIsResizedAndExportKeepsOriginalBytes() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        try fixture.allow()
        let service = fixture.service()
        let canvas = try #require(
            CGContext(
                data: nil, width: 2_000, height: 20, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        canvas.setFillColor(red: 0.2, green: 0.5, blue: 0.7, alpha: 1)
        canvas.fill(CGRect(x: 0, y: 0, width: 2_000, height: 20))
        let photo = try #require(canvas.makeImage())
        let bytes = try #require(CFDataCreateMutable(nil, 0))
        let encoder = try #require(CGImageDestinationCreateWithData(bytes, UTType.jpeg.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(encoder, photo, nil)
        try #require(CGImageDestinationFinalize(encoder))
        let original = bytes as Data
        let item = try fixture.database.insert(
            Item(zone: .library, kind: .image, title: "Photo"),
            representations: [.init(itemIndex: 0, type: UTType.jpeg.identifier, data: original)])

        let response = await fixture.get(service, item)
        let preview = try #require(response.image)
        #expect(preview.mimeType == "image/jpeg")
        let decoder = try #require(CGImageSourceCreateWithData(preview.data as CFData, nil))
        #expect(CGImageSourceGetType(decoder) as String? == UTType.jpeg.identifier)
        #expect(CGImageSourceCreateImageAtIndex(decoder, 0, nil)?.width == 1_600)

        let exported = await fixture.call(service, .exportItemFile, ["id": .string(item.id.uuidString)])
        let path = try #require(exported.data["path"]?.string)
        #expect(try Data(contentsOf: URL(filePath: path)) == original)
    }

    @Test func imageOCRCanMatchButIsNeverReturnedAndTextPagesUseCharacters() async throws {
        let fixture = try AgentServiceFixture()
        defer { fixture.remove() }
        try fixture.allow()
        let service = fixture.service()
        let colors = CGColorSpaceCreateDeviceRGB()
        let canvas = try #require(
            CGContext(
                data: nil, width: 2_000, height: 10, bitsPerComponent: 8, bytesPerRow: 0,
                space: colors, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        let source = try #require(canvas.makeImage())
        let bytes = try #require(CFDataCreateMutable(nil, 0))
        let encoder = try #require(CGImageDestinationCreateWithData(bytes, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(encoder, source, nil)
        #expect(CGImageDestinationFinalize(encoder))
        var image = Item(zone: .library, kind: .image, title: "Image")
        image.recognizedText = "ocronlysecret"
        image = try fixture.database.insert(
            image, representations: [.init(itemIndex: 0, type: UTType.png.identifier, data: bytes as Data)])

        let search = await fixture.call(service, .searchItems, ["query": "ocronlysecret"])
        #expect(ids(search) == [image.id])
        #expect(!String(describing: search.data).contains("ocronlysecret"))
        let preview = await fixture.get(service, image)
        #expect(!String(describing: preview.data).contains("ocronlysecret"))
        #expect(preview.image?.mimeType == "image/png")
        let png = try #require(preview.image?.data)
        let decoder = try #require(CGImageSourceCreateWithData(png as CFData, nil))
        #expect(CGImageSourceCreateImageAtIndex(decoder, 0, nil)?.width == 1_600)
        let properties = CGImageSourceCopyPropertiesAtIndex(decoder, 0, nil) as? [CFString: Any]
        #expect(properties?[kCGImagePropertyHasAlpha] as? Bool == true)
        let saved = await fixture.call(service, .exportItemFile, ["id": .string(image.id.uuidString)])
        let path = try #require(saved.data["path"]?.string)
        #expect(try Data(contentsOf: URL(filePath: path)) == bytes as Data)

        let text = try fixture.database.insert(
            Item(zone: .shelf, kind: .text, title: "Text", searchText: "clipped"),
            representations: [.init(itemIndex: 0, type: UTType.utf8PlainText.identifier, data: Data("A👩‍💻BCD".utf8))])
        let section = await fixture.call(
            service, .getItem, ["id": .string(text.id.uuidString), "offset": .integer(1), "max_chars": .integer(2)])
        #expect(section.data["text"] == "👩‍💻B")
        #expect(section.data["next_offset"] == .integer(3))

        let rows = try await fixture.database.writer.read { db in try AgentActivityRecord.fetchAll(db) }
        #expect(rows.contains { $0.tool == "search_items" && $0.itemIDs == [image.id] && $0.outcome == "ok" })
        #expect(!String(describing: rows).contains("ocronlysecret"))
        #expect(!String(describing: rows).contains("👩‍💻"))
    }

    @Test func perAgentLimitsExpireAndDoNotBlockAnotherAgent() async {
        let rate = AgentRateLimiter()
        let now = ContinuousClock.now
        for _ in 0..<10 {
            let attempt = await rate.retryAfter(for: "a", exporting: true, now: now)
            #expect(attempt == nil)
        }
        let exportsCapped = await rate.retryAfter(for: "a", exporting: true, now: now)
        #expect(exportsCapped != nil)
        for _ in 10..<60 {
            let attempt = await rate.retryAfter(for: "a", exporting: false, now: now)
            #expect(attempt == nil)
        }
        let totalCapped = await rate.retryAfter(for: "a", exporting: false, now: now)
        #expect(totalCapped != nil)
        let other = await rate.retryAfter(for: "b", exporting: true, now: now)
        #expect(other == nil)
        let later = await rate.retryAfter(for: "a", exporting: true, now: now + .seconds(60))
        #expect(later == nil)
    }

    private func ids(_ result: AgentToolResult) -> [UUID] {
        (result.data["items"]?.array ?? []).compactMap { $0["id"]?.string.flatMap(UUID.init(uuidString:)) }
    }
}
