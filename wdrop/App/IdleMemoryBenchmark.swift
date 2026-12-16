#if DEBUG
    import Agent
    import AgentProtocol
    import AppKit
    import Capture
    import Core
    import Darwin
    import GRDB
    import Search
    import Storage

    /// SH-11：独立优化开发构建中的实际窗口检测。正常 App 不安装，不启动后台服务。
    /// 入口：--idle-memory-benchmark <输出目录>；输出 JSON、阶段日志和释放后重开的截图。
    enum IdleMemoryBenchmark {
        private static var runner: Runner?

        static func startIfRequested() -> Bool {
            let arguments = CommandLine.arguments
            guard let index = arguments.firstIndex(of: "--idle-memory-benchmark") else { return false }
            guard Bundle.main.bundleIdentifier == "com.yepyeel.wdrop.memory-probe", index + 1 < arguments.count else {
                NSLog("Idle memory benchmark requires the isolated memory-probe bundle and an output directory")
                NSApp.terminate(nil)
                return true
            }
            let output = URL(fileURLWithPath: arguments[index + 1], isDirectory: true)
            runner = Runner(output: output, measuresAgentAccess: arguments.contains("--agent-mcp-benchmark"))
            Task { await runner?.run() }
            return true
        }

        private final class WeakImage {
            weak var image: NSImage?
            let appearedAt: ContinuousClock.Instant

            init(_ image: NSImage, appearedAt: ContinuousClock.Instant = .now) {
                self.image = image
                self.appearedAt = appearedAt
            }
        }

        private enum Surface: String, CaseIterable {
            case sheet, manager
        }

        private struct Failure: Error, CustomStringConvertible {
            let description: String
            init(_ description: String) { self.description = description }
        }

        private final class Runner {
            let output: URL
            let measuresAgentAccess: Bool
            let dataRoot = URL.temporaryDirectory.appending(
                path: "wdrop-idle-benchmark-\(UUID())", directoryHint: .isDirectory)
            var sheet: SheetController!
            var manager: ManagementWindowController!
            var status: StatusItemController!
            var idle: IdleMemoryController!
            var images: [Item] = []
            var displayed: [Item.ID: WeakImage] = [:]
            var imageReferences: [WeakImage] = []
            var lastArrow: (windowNumber: Int, selection: Item.ID?, handledAt: ContinuousClock.Instant)?
            var report: [String: Any] = [:]
            var samples: [[String: Any]] = []
            var timings: [[String: Any]] = []
            var checks: [String] = []

            init(output: URL, measuresAgentAccess: Bool) {
                self.output = output
                self.measuresAgentAccess = measuresAgentAccess
            }

            func run() async {
                let watchdog = Task { [weak self] in
                    try? await Task.sleep(for: .seconds(600))
                    guard !Task.isCancelled, let self else { return }
                    self.finish(error: Failure("检测超过 600 秒"))
                }
                do {
                    try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
                    report = [
                        "status": "running", "startedAt": Date().ISO8601Format(),
                        "os": ProcessInfo.processInfo.operatingSystemVersionString,
                        "bundleID": Bundle.main.bundleIdentifier ?? "",
                        "pid": ProcessInfo.processInfo.processIdentifier,
                        "idleSeconds": 30, "textCount": 1_000, "imageCount": 96,
                        "imagePixels": "4096x4096", "build": "Debug with -O; isolated benchmark startup",
                        "memoryUnits": "bytes", "timingUnits": "milliseconds",
                        "limitations": [
                            "Actual Sheet and management controllers; synthetic disk database; no clipboard/OCR/network/background maintenance",
                            "Phys footprint and RSS are separate metrics; neither is inferred from cache byte counts",
                            "Layout/display submission and image-view onAppear are measured; WindowServer presentation is not",
                            "Right arrow is posted only to this app window; handled timestamp is captured inside the real handler, excluding polling delay",
                            "Images are decoded from a warm OS file cache; these timings are not disk-cold launch times",
                            "Screenshots are captured after memory samples and are excluded from measured memory reductions",
                        ],
                    ]
                    try configure()
                    if measuresAgentAccess {
                        try await runAgentAccessBenchmark()
                        watchdog.cancel()
                        finish(error: nil)
                        return
                    }
                    log("Fixture ready; opening real windows")
                    sample("initial")
                    _ = try await open(.sheet, round: 0, cold: false, kind: "initial")
                    _ = try await open(.manager, round: 0, cold: false, kind: "initial")
                    // 同一个主线程回合关闭后立刻重开，真实 SwiftUI task 也必须恢复订阅。
                    let previousTotal = manager.model.result.totalCount
                    manager.close()
                    manager.show(.lastViewed)
                    _ = try manager.model.database.insert(Item(zone: .library, kind: .text, title: "Z refresh probe"))
                    try await wait("管理窗口同回合重开后没有观察到新条目") {
                        self.manager.model.result.totalCount == previousTotal + 1
                    }
                    report["textCount"] = 1_001
                    try require(true, "管理窗口同回合关闭重开后真实观察仍刷新")
                    // 无截图的短暂关闭对照；保留列表/缩略图后重新打开。
                    for surface in Surface.allCases {
                        _ = try await open(surface, round: 0, cold: false, kind: "warmup")
                        closeBoth()
                        try await Task.sleep(for: .seconds(1))
                        _ = try await open(surface, round: 0, cold: false, kind: "warm-reopen")
                    }
                    for round in 1...3 {
                        for surface in Surface.allCases {
                            try await runCycle(surface, round: round)
                        }
                    }
                    try require(
                        timings.filter { ($0["kind"] as? String) == "released-reopen" }.count == 6,
                        "完成两种界面各 3 次释放后重开")
                    watchdog.cancel()
                    finish(error: nil)
                } catch {
                    watchdog.cancel()
                    finish(error: error)
                }
            }

            private func configure() throws {
                Preferences.registerDefaults()
                // 本进程的 Bundle ID 独立，因此这些设置不会写入日常开发版或正式版。
                UserDefaults.standard.set("lastUsed", forKey: Preferences.Key.sheetDefaultTab)
                UserDefaults.standard.set("library", forKey: Preferences.Key.sheetLastTab)
                UserDefaults.standard.set("medium", forKey: Preferences.Key.sheetCardSize)
                let paths = AppPaths(root: dataRoot)
                try paths.createDirectories()
                let database = try AppDatabase.open(at: paths.database)
                let base = Date()
                for index in 0..<1_000 {
                    _ = try database.insert(
                        Item(
                            zone: .library, kind: .text, title: String(format: "Z text %04d", index),
                            searchText: String(repeating: "Synthetic local benchmark text. ", count: 30),
                            createdAt: base.addingTimeInterval(Double(-index - 1))))
                }
                if measuresAgentAccess {
                    // PRD-05 §10：本机 100,000 条样本，不打开真实用户数据。
                    try database.writer.write { db in
                        try db.execute(
                            sql: """
                                WITH RECURSIVE sample(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM sample WHERE n<98904)
                                INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly,
                                                  createdAt, lastUsedAt, useCount, syncVersion)
                                SELECT randomblob(16), 'library', 'copy', 'text', printf('Fixture %06d', n),
                                       'Synthetic local benchmark text.', 0, 0,
                                       datetime('now', '-' || n || ' seconds'), datetime('now'), 0, 0
                                FROM sample
                                """)
                    }
                    report["textCount"] = 99_904
                }
                try autoreleasepool {
                    let png = Self.png()
                    report["encodedImageBytes"] = png.count
                    for index in 0..<96 {
                        let item = try database.insert(
                            Item(
                                zone: .library, kind: .image, title: String(format: "A image %03d", index),
                                createdAt: base.addingTimeInterval(Double(index))),
                            representations: [.init(itemIndex: 0, type: "public.png", data: png)])
                        images.append(item)
                    }
                }
                let library = Library(database: database, store: ContentStore(paths: paths))
                let collections = CollectionList(database: database)
                let recorder = ClipboardRecorder(database: database, ownBundleID: AppInfo.bundleIdentifier)
                recorder.isEnabled = false
                let classification = ClassificationController(library: library)
                let agentAccess = AgentAccessController(library: library)
                let updates = UpdateState()
                let confirmation = ConfirmationController()
                sheet = SheetController(
                    library: library, recorder: recorder, collections: collections, toast: ToastController(),
                    confirmation: confirmation, updates: updates,
                    onOpenSettings: {}, onOpenManager: {})
                sheet.model.showLibrary(.all)
                sheet.model.query = "A image"
                sheet.cards.filterSelection.kind = .image
                status = StatusItemController(
                    recorder: recorder, classification: classification, sheet: sheet, updates: updates,
                    agentAccess: agentAccess,
                    onOpenManager: {}, onInstallUpdate: {})
                manager = ManagementWindowController(
                    library: library, collections: collections, confirmation: confirmation,
                    previews: sheet.cards.previews,
                    classification: classification, updates: updates, statusItem: status, recorder: recorder,
                    agentAccess: agentAccess,
                    onOpenPermissionGuide: { _ in })
                manager.model.layout = .grid
                manager.model.sortOrder = [KeyPathComparator(\.sortTitle, order: .forward)]
                idle = IdleMemoryController(
                    isInUse: { [weak self] in self?.sheet.isShown == true || self?.manager.isShown == true },
                    release: { [weak self] in
                        guard let self else { return }
                        self.sheet.releaseIdleContent()
                        self.manager.releaseIdleContent()
                        self.sheet.cards.previews.releaseIdleCaches()
                        self.log("Idle release fired")
                    })
                sheet.onVisibilityChange = { [weak self] in self?.idle.activityChanged() }
                manager.onVisibilityChange = { [weak self] in self?.idle.activityChanged() }
                PreviewDisplayProbe.didDisplay = { [weak self] id, image in
                    guard let self else { return }
                    let reference = WeakImage(image)
                    self.displayed[id] = reference
                    self.imageReferences.append(reference)
                }
                PreviewDisplayProbe.didHandleArrow = { [weak self] windowNumber, selection in
                    self?.lastArrow = (windowNumber, selection, .now)
                }
            }

            private func runCycle(_ surface: Surface, round: Int) async throws {
                log("Round \(round) \(surface.rawValue): fill cache")
                // 两个窗口都实际浏览，图片预算预热到上限附近；只保留图片弱引用。
                _ = try await open(.sheet, round: round, cold: false, kind: "warmup")
                _ = try await open(.manager, round: round, cold: false, kind: "warmup")
                for item in images {
                    if let result = await sheet.cards.previews.image(for: item) {
                        imageReferences.append(WeakImage(result.image))
                    } else {
                        throw Failure("预热图片失败")
                    }
                }
                try await Task.sleep(for: .seconds(1))
                sample("warm", surface: surface, round: round)
                let previousReleaseCount = idle.releaseCount
                let closeTime = ContinuousClock.now
                closeBoth()
                try await Task.sleep(for: .seconds(1))
                try require(idle.releaseCount == previousReleaseCount, "关闭 1 秒未提前释放")
                let before = sample("closed-before-release", surface: surface, round: round)
                let oldReferences = imageReferences
                try await wait("等待真实 30 秒闲置释放", timeout: .seconds(35)) {
                    self.idle.releaseCount > previousReleaseCount
                }
                try await wait("已显示的图片仍被隐藏视图持有", timeout: .seconds(8)) {
                    oldReferences.allSatisfy { $0.image == nil }
                }
                try await Task.sleep(for: .seconds(1))
                try require(
                    sheet.cards.items.isEmpty && sheet.cards.stackFiles.isEmpty,
                    "底部栏列表与堆已释放")
                try require(
                    manager.model.result.rows.isEmpty && manager.model.categories.isEmpty,
                    "管理窗口列表与分类已释放")
                try require(
                    sheet.cards.previews.thumbnailCacheStatistics.bytes == 0
                        && sheet.cards.previews.largePreviewCacheStatistics.bytes == 0, "图片缓存归零")
                try require(sheet.cards.isSuspended && manager.model.isContentReleased, "隐藏内容处于释放状态")
                try require(
                    sheet.model.query == "A image" && sheet.cards.filterSelection.kind == .image,
                    "底部栏保留搜索与筛选")
                try require(
                    manager.model.layout == .grid
                        && manager.model.sortOrder.first?.keyPath == \ItemRow.sortTitle
                        && manager.model.sortOrder.first?.order == .forward, "管理窗口保留视图与排序")
                var after = sample("released", surface: surface, round: round)
                after["actualClosedMilliseconds"] = Self.milliseconds(since: closeTime)
                after["oldImageWeakReferenceCount"] = oldReferences.count
                after["oldImagesStillAlive"] = oldReferences.filter { $0.image != nil }.count
                // 有符号差值保留增大的情况，不能通过无符号下溢制造下降。
                after["footprintDeltaBytes"] =
                    Int64(after["physFootprintBytes"] as? UInt64 ?? 0)
                    - Int64(before["physFootprintBytes"] as? UInt64 ?? 0)
                samples[samples.count - 1] = after
                displayed.removeAll()
                imageReferences.removeAll()
                _ = try await open(surface, round: round, cold: true, kind: "released-reopen")
                try await Task.sleep(for: .seconds(1))
                sample("reopened", surface: surface, round: round)
                // 截图在本轮全部内存采样之后，并在自己的 autoreleasepool 中生成。
                try screenshot(surface, name: "round-\(round)-\(surface.rawValue).png")
                flush()
                log("Round \(round) \(surface.rawValue): complete")
            }

            @discardableResult
            private func open(_ surface: Surface, round: Int, cold: Bool, kind: String) async throws -> [String: Any] {
                // 测量一次已关闭界面的重新打开。跨界面预热先等另一个窗口真正退场，
                // 避免 Dock 激活策略的异步切换被算进后续窗口，或让刚弹出的非激活面板失焦。
                switch surface {
                case .sheet:
                    if manager.isShown || manager.window?.isVisible == true {
                        manager.close()
                        try await wait("管理窗口退场超时") {
                            self.manager.window?.isVisible != true && self.manager.window?.isKeyWindow != true
                        }
                        try await Task.sleep(for: .milliseconds(350))
                    }
                case .manager:
                    if sheet.isShown || sheet.panel.isVisible {
                        sheet.hide()
                        try await wait("底部栏退场超时") { !self.sheet.panel.isVisible && !self.sheet.panel.isKeyWindow }
                        try await Task.sleep(for: .milliseconds(50))
                    }
                }
                let start = ContinuousClock.now
                let window: NSWindow
                switch surface {
                case .sheet:
                    sheet.show()
                    window = sheet.panel
                case .manager:
                    manager.show(.content)
                    window = manager.window!
                }
                let synchronous = Self.milliseconds(since: start)
                // 与数据等待并行观察 key 状态，交互前不人为强制整个窗口绘制。
                let keyReadiness = Task {
                    try await self.wait("\(surface.rawValue) 没有成为 key window") {
                        window.isKeyWindow && (surface == .sheet ? self.sheet.isShown : self.manager.isShown)
                    }
                    return ContinuousClock.now
                }
                defer { keyReadiness.cancel() }
                try await wait("\(surface.rawValue) 首批列表超时") {
                    surface == .sheet
                        ? self.sheet.cards.hasLoaded && self.sheet.cards.items.count == 96
                        : self.manager.model.hasLoaded && self.manager.model.result.rows.count == 1_000
                }
                let dataReady = Self.milliseconds(since: start)
                let keyReady = Self.milliseconds(since: start, at: try await keyReadiness.value)
                var interactionTimings: [String: Double] = [:]
                if surface == .sheet {
                    sheet.cards.selectFirst()
                    let target = sheet.cards.items[1].id
                    guard
                        let event = NSEvent.keyEvent(
                            with: .keyDown, location: .zero, modifierFlags: [.numericPad, .function],
                            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                            context: nil, characters: "\u{F703}", charactersIgnoringModifiers: "\u{F703}",
                            isARepeat: false, keyCode: 124)
                    else { throw Failure("无法创建本进程方向键事件") }
                    lastArrow = nil
                    let postedAt = ContinuousClock.now
                    NSApp.postEvent(event, atStart: false)
                    try await wait("底部栏没有处理本进程右方向键") {
                        self.lastArrow?.windowNumber == window.windowNumber
                            && self.lastArrow?.selection == target && self.sheet.cards.selection == target
                    }
                    let handledAt = lastArrow!.handledAt
                    interactionTimings = [
                        "rightArrowEventPostedMilliseconds": Self.milliseconds(since: start, at: postedAt),
                        "rightArrowHandledMilliseconds": Self.milliseconds(since: start, at: handledAt),
                        "rightArrowPollObservedMilliseconds": Self.milliseconds(since: start),
                        "rightArrowEventQueueMilliseconds": Self.milliseconds(since: postedAt, at: handledAt),
                        "rightArrowPollDelayMilliseconds": Self.milliseconds(since: handledAt),
                    ]
                } else {
                    interactionTimings["keyWindowAndDataMilliseconds"] = max(keyReady, dataReady)
                }
                // 布局/绘制提交另计，不作为键盘事件的测试前置工作。
                window.contentView?.layoutSubtreeIfNeeded()
                window.displayIfNeeded()
                if surface == .sheet {
                    try await wait("底部栏首张卡片布局超时") { !self.sheet.cards.cardFrames.isEmpty }
                }
                let layout = Self.milliseconds(since: start)
                let ids: [Item.ID] =
                    surface == .sheet
                    ? Array(sheet.cards.items.prefix(3).map(\.id))
                    : Array(manager.model.result.rows.prefix(3).map(\.id))
                try require(ids.count == 3, "有 3 张首屏图片可用于就绪检测")
                try await wait("\(surface.rawValue) 前三张图片视图出现超时") {
                    ids.allSatisfy { id in
                        guard let reference = self.displayed[id], reference.image != nil else { return false }
                        return !cold || reference.appearedAt >= start
                    }
                }
                // 使用真实 onAppear 时间，不把前面串行等待键盘、布局的耗时混进图片就绪时间。
                let lastImageAppeared = ids.compactMap { displayed[$0]?.appearedAt }.max()!
                let pictures = max(0, Self.milliseconds(since: start, at: lastImageAppeared))
                await Task.yield()
                window.contentView?.layoutSubtreeIfNeeded()
                window.displayIfNeeded()
                let finalDisplay = Self.milliseconds(since: start)
                try require(window.isVisible, "\(surface.rawValue) 窗口可见")
                var result: [String: Any] = [
                    "surface": surface.rawValue, "round": round, "kind": kind,
                    "showCallMilliseconds": synchronous, "firstDataMilliseconds": dataReady,
                    "keyWindowReadyMilliseconds": keyReady,
                    "layoutSubmissionMilliseconds": layout, "first3ImageViewsMilliseconds": pictures,
                    "first3ImageViewsAlreadyLoaded": lastImageAppeared < start,
                    "finalDisplaySubmissionMilliseconds": finalDisplay,
                    "windowVisible": window.isVisible,
                    "loadedRowCount": surface == .sheet ? sheet.cards.items.count : manager.model.result.rows.count,
                ]
                for (key, value) in interactionTimings { result[key] = value }
                timings.append(result)
                log(
                    "\(surface.rawValue) \(kind): call \(Int(synchronous)) ms; data \(Int(dataReady)) ms; images \(Int(pictures)) ms"
                )
                flush()
                return result
            }

            private func closeBoth() {
                sheet.hide()
                if manager.isShown { manager.close() }
            }

            @discardableResult
            private func sample(_ phase: String, surface: Surface? = nil, round: Int = 0) -> [String: Any] {
                let memory = Self.memory()
                let sample: [String: Any] = [
                    "phase": phase, "surface": surface?.rawValue ?? "", "round": round,
                    "timestamp": Date().ISO8601Format(), "physFootprintBytes": memory.footprint,
                    "residentBytes": memory.resident,
                    "thumbnailBytes": sheet.cards.previews.thumbnailCacheStatistics.bytes,
                    "thumbnailCount": sheet.cards.previews.thumbnailCacheStatistics.count,
                    "largePreviewBytes": sheet.cards.previews.largePreviewCacheStatistics.bytes,
                    "sheetRows": sheet.cards.items.count, "managerRows": manager.model.result.rows.count,
                    "releaseCount": idle.releaseCount,
                ]
                samples.append(sample)
                log(
                    "\(phase) \(surface?.rawValue ?? ""): footprint \(memory.footprint / 1_048_576) MiB; RSS \(memory.resident / 1_048_576) MiB"
                )
                flush()
                return sample
            }

            private func screenshot(_ surface: Surface, name: String) throws {
                let window = surface == .sheet ? sheet.panel : manager.window!
                guard let view = window.contentView else { throw Failure("截图缺少 contentView") }
                try autoreleasepool {
                    view.layoutSubtreeIfNeeded()
                    guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
                        throw Failure("无法创建截图位图")
                    }
                    view.cacheDisplay(in: view.bounds, to: bitmap)
                    guard let data = bitmap.representation(using: .png, properties: [:]) else {
                        throw Failure("无法编码截图")
                    }
                    try data.write(to: output.appending(path: name), options: .atomic)
                }
            }

            private func require(_ condition: Bool, _ description: String) throws {
                guard condition else { throw Failure(description) }
                checks.append(description)
            }

            private func runAgentAccessBenchmark() async throws {
                report["mode"] = "agent-mcp"
                let library = sheet.cards.library
                let peer = AgentPeer(key: "benchmark", signingIdentifier: nil, executablePath: "/benchmark")
                try library.database.noteAgentCall(
                    AgentClientRecord(
                        clientKey: peer.key, displayName: "Benchmark", signingIdentifier: nil, executablePath: nil))
                try library.database.setAgentDecision(.allowed, for: peer.key)
                let service = AgentAccessService(
                    library: library, policy: { AgentAccessPolicy(isEnabled: true) },
                    categoryNames: CategoryName.searchableNames)
                let info = AgentClientInfo(name: "Benchmark", title: nil)
                func search(_ query: String) -> AgentToolCall {
                    AgentToolCall(tool: .searchItems, arguments: ["query": .string(query)], client: info)
                }

                _ = try await open(.sheet, round: 0, cold: false, kind: "agent-warmup")
                sheet.hide()
                for query in ["synthetic", "Fixture 001000", ""] {
                    let result = await service.handle(peer, search(query))
                    try require(result.error == nil, "Agent warm-up search returned an error")
                }

                var times: [Double] = []
                for query in ["synthetic", "Fixture 001000", ""] {
                    for _ in 0..<10 {
                        let started = ContinuousClock.now
                        let result = await service.handle(peer, search(query))
                        try require(result.error == nil, "Agent search returned an error")
                        times.append(Self.milliseconds(since: started))
                    }
                }
                var concurrentSheet: [Double] = []
                let request = search("synthetic")
                for round in 1...10 {
                    sheet.hide()
                    try await wait("底部栏退场超时") { !self.sheet.panel.isVisible && !self.sheet.isShown }
                    let (started, signal) = AsyncStream<ContinuousClock.Instant>.makeStream()
                    let search = Task.detached {
                        let begin = ContinuousClock.now
                        signal.yield(begin)
                        signal.finish()
                        let result = await service.handle(peer, request)
                        return (ContinuousClock.now, result.error)
                    }
                    var events = started.makeAsyncIterator()
                    guard let began = await events.next() else { throw Failure("Agent search did not start") }
                    let wake = ContinuousClock.now
                    let measured = try await open(.sheet, round: round, cold: false, kind: "agent-search")
                    let (ended, error) = await search.value
                    try require(error == nil, "Concurrent Agent search returned an error")
                    times.append(Self.milliseconds(since: began, at: ended))
                    if ended > wake, let handled = measured["rightArrowHandledMilliseconds"] as? Double {
                        concurrentSheet.append(handled)
                    }
                }
                let searchP95 = times.sorted()[Int(ceil(Double(times.count) * 0.95)) - 1]
                report["agentSearchSamples"] = times
                report["agentSearchP95Milliseconds"] = searchP95
                report["sheetOverlappingSearchMilliseconds"] = concurrentSheet
                log("Agent search p95 = \(searchP95) ms; Sheet = \(concurrentSheet) ms")
                try require(searchP95 <= 200, "search_items p95 exceeded 200 ms")
                try require(
                    concurrentSheet.count == 10 && (concurrentSheet.max() ?? .infinity) <= 150,
                    "Sheet did not handle input within 150 ms for all ten overlapping searches")
            }

            private func wait(
                _ description: String, timeout: Duration = .seconds(10), condition: () -> Bool
            ) async throws {
                let deadline = ContinuousClock.now.advanced(by: timeout)
                while !condition() {
                    guard ContinuousClock.now < deadline else {
                        logDiagnostic(description)
                        throw Failure(description)
                    }
                    try await Task.sleep(for: .milliseconds(5))
                }
            }

            private func logDiagnostic(_ reason: String) {
                let state: [String: Any] = [
                    "reason": reason, "appActive": NSApp.isActive,
                    "activationPolicy": NSApp.activationPolicy().rawValue,
                    "sheetVisible": sheet?.panel.isVisible ?? false, "sheetKey": sheet?.panel.isKeyWindow ?? false,
                    "sheetShown": sheet?.isShown ?? false, "searchFocused": sheet?.model.isSearchFocused ?? false,
                    "sheetRows": sheet?.cards.items.count ?? -1,
                    "sheetSelectionIndex": sheet?.cards.items.firstIndex { $0.id == sheet?.cards.selection } ?? -1,
                    "sheetFirstResponder": sheet?.panel.firstResponder.map { String(describing: type(of: $0)) }
                        ?? "none",
                    "managerVisible": manager?.window?.isVisible ?? false,
                    "managerKey": manager?.window?.isKeyWindow ?? false, "managerShown": manager?.isShown ?? false,
                    "keyWindow": NSApp.keyWindow.map { String(describing: type(of: $0)) } ?? "none",
                ]
                report["failureState"] = state
                if let data = try? JSONSerialization.data(withJSONObject: state, options: [.sortedKeys]),
                    let text = String(data: data, encoding: .utf8)
                {
                    log("Diagnostic: \(text)")
                }
                flush()
            }

            private func finish(error: (any Error)?) {
                report["status"] = error == nil ? "passed" : "failed"
                report["finishedAt"] = Date().ISO8601Format()
                if let error { report["error"] = String(describing: error) }
                log(error.map { "FAIL: \($0)" } ?? "PASS: idle memory benchmark")
                flush()
                PreviewDisplayProbe.didDisplay = nil
                PreviewDisplayProbe.didHandleArrow = nil
                closeBothIfConfigured()
                try? FileManager.default.removeItem(at: dataRoot)
                NSApp.terminate(nil)
            }

            private func closeBothIfConfigured() {
                sheet?.hide()
                if manager?.isShown == true { manager?.close() }
            }

            private func flush() {
                report["samples"] = samples
                report["timings"] = timings
                report["checks"] = checks
                if let data = try? JSONSerialization.data(
                    withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
                {
                    try? data.write(to: output.appending(path: "results.json"), options: .atomic)
                }
            }

            private func log(_ message: String) {
                let line = "\(Date().ISO8601Format()) \(message)\n"
                let url = output.appending(path: "progress.log")
                if !FileManager.default.fileExists(atPath: url.path) {
                    FileManager.default.createFile(atPath: url.path, contents: nil)
                }
                if let handle = try? FileHandle(forWritingTo: url) {
                    defer { try? handle.close() }
                    _ = try? handle.seekToEnd()
                    try? handle.write(contentsOf: Data(line.utf8))
                }
            }

            private static func milliseconds(
                since start: ContinuousClock.Instant, at end: ContinuousClock.Instant = .now
            ) -> Double {
                let duration = end - start
                return Double(duration.components.seconds) * 1_000 + Double(duration.components.attoseconds) / 1e15
            }

            private static func memory() -> (footprint: UInt64, resident: UInt64) {
                var info = task_vm_info_data_t()
                var count = mach_msg_type_number_t(
                    MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
                let result = withUnsafeMutablePointer(to: &info) { pointer in
                    pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                        task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
                    }
                }
                precondition(result == KERN_SUCCESS, "task_vm_info failed")
                return (info.phys_footprint, info.resident_size)
            }

            private static func png() -> Data {
                let side = 4_096
                let bitmap = NSBitmapImageRep(
                    bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 8, samplesPerPixel: 4,
                    hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
                let bytes = bitmap.bitmapData!
                for y in 0..<side {
                    for x in 0..<side {
                        let offset = y * bitmap.bytesPerRow + x * 4
                        bytes[offset] = UInt8(truncatingIfNeeded: x)
                        bytes[offset + 1] = UInt8(truncatingIfNeeded: y)
                        bytes[offset + 2] = UInt8(truncatingIfNeeded: x ^ y)
                        bytes[offset + 3] = 255
                    }
                }
                return bitmap.representation(using: .png, properties: [:])!
            }
        }
    }
#endif
