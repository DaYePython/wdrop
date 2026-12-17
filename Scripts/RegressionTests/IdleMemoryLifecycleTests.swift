import AppKit
import Core
import GRDB
import Search
import Storage

/// SH-11：闲置计时、结果释放、重开恢复及迟到结果回归；授权引导的卡片隐藏后卸载（Issue #13）。
/// 不读取用户数据，唯一显示的窗口是全透明的。
@main
enum IdleMemoryLifecycleTests {
    private static var checks = 0

    static func main() async throws {
        _ = NSApplication.shared
        await idleTimer()
        try await listsReleaseAndRestore()
        try await lateThumbnailCannotRefill()
        sameTabKeepsSearch()
        await permissionOnboarding()
        diskAccessCard()
        await hiddenGuideUnmountsCard()
        print("PASS: \(checks) idle memory lifecycle checks")
    }

    private static func idleTimer() async {
        var sheetOpen = true
        var managerOpen = false
        var releases = 0
        let controller = IdleMemoryController(
            delay: .milliseconds(40), isInUse: { sheetOpen || managerOpen }, release: { releases += 1 })
        controller.activityChanged()
        try? await Task.sleep(for: .milliseconds(70))
        expect(releases == 0, "底部栏打开时不释放")
        sheetOpen = false
        controller.activityChanged()
        // 只让倒计时的任务开始等待。这里再睡一小段会和倒计时赛跑：CI 机器慢时两个定时器一起晚到，先后不定
        await Task.yield()
        managerOpen = true
        controller.activityChanged()
        try? await Task.sleep(for: .milliseconds(70))
        expect(releases == 0, "倒计时内打开管理窗口会取消释放")
        managerOpen = false
        controller.activityChanged()
        await eventually { releases == 1 }
        expect(controller.releaseCount == 1, "两个界面都关闭后执行一次释放")
        try? await Task.sleep(for: .milliseconds(70))
        expect(releases == 1, "闲置期间不重复释放")
        sheetOpen = true
        controller.activityChanged()
        sheetOpen = false
        controller.activityChanged()
        await eventually { releases == 2 }
        expect(controller.releaseCount == 2, "重新打开再关闭后重新计时")
    }

    private static func listsReleaseAndRestore() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-idle-test-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let library = Library(database: database, store: ContentStore(paths: AppPaths(root: root)))
        _ = try database.insert(Item(zone: .library, kind: .text, title: "invoice A"))
        let cards = SheetCards(library: library)
        cards.filterSelection.kind = .text
        let filter = SheetCards.Filter(
            tab: .library, libraryView: .all, query: "invoice", filters: cards.filterSelection)
        let oldCards = Task { await cards.observe(filter) }
        let oldFacets = Task { await cards.observeFacets(filter) }
        await eventually { cards.hasLoaded && !cards.facets.kinds.isEmpty }
        expect(cards.items.count == 1, "底部栏已加载列表和筛选数量")
        cards.suspend()
        expect(cards.items.isEmpty && cards.facets.kinds.isEmpty && cards.selectedIDs.isEmpty, "释放底部栏条目、数量和选择")
        expect(cards.filterSelection.kind == .text && cards.isSuspended, "释放保留筛选且停止观察")
        cards.resume()
        _ = try database.insert(Item(zone: .library, kind: .text, title: "invoice B"))
        await oldCards.value
        await oldFacets.value
        expect(cards.items.isEmpty && cards.facets.kinds.isEmpty, "重开后旧观察结果不能把内容重新填回")
        let freshCards = Task { await cards.observe(filter) }
        await eventually { cards.hasLoaded }
        expect(cards.items.count == 2, "重新加载包含闲置期间新增条目")
        freshCards.cancel()
        await freshCards.value

        let collections = CollectionList(database: database)
        let actions = ItemActions(
            library: library, confirmation: ConfirmationController(), progressToast: ProgressToastController())
        let manager = ManagementModel(
            library: library, collections: collections, actions: actions, previews: cards.previews)
        manager.isWindowOpen = true
        manager.section = .library
        manager.query = "invoice"
        manager.sortOrder = [KeyPathComparator(\ItemRow.sortTitle, order: .forward)]
        manager.showMore()
        let oldManager = Task { await manager.observe(manager.request!) }
        await eventually { manager.hasLoaded }
        manager.isWindowOpen = false
        manager.releaseIdleContent()
        expect(manager.result.rows.isEmpty && !manager.hasLoaded && manager.isContentReleased, "管理窗口释放列表")
        expect(manager.query == "invoice" && manager.section == .library, "管理窗口保留位置和搜索")
        expect(
            manager.sortOrder.first?.keyPath == \ItemRow.sortTitle && manager.sortOrder.first?.order == .forward,
            "管理窗口保留排序")
        expect(manager.limit == ManagementModel.pageSize, "闲置后从第一页恢复")
        manager.isWindowOpen = true
        _ = try database.insert(Item(zone: .library, kind: .text, title: "invoice C"))
        await oldManager.value
        expect(manager.result.rows.isEmpty, "重开后旧管理观察不能回填")
        let freshManager = Task { await manager.observe(manager.request!) }
        await eventually { manager.hasLoaded }
        expect(manager.result.rows.map(\.item.title) == ["invoice A", "invoice B", "invoice C"], "重开按保留的搜索和排序加载最新结果")
        freshManager.cancel()
        await freshManager.value
    }

    private static func lateThumbnailCannotRefill() async throws {
        let database = try AppDatabase.inMemory()
        let root = URL.temporaryDirectory.appending(path: "wdrop-idle-image-\(UUID())")
        defer { try? FileManager.default.removeItem(at: root) }
        let library = Library(database: database, store: ContentStore(paths: AppPaths(root: root)))
        let bitmap = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 32, pixelsHigh: 32, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let item = try database.saveClipboardItem(
            Item(zone: .clipboard, kind: .image, title: "Generated image"),
            representations: [
                .init(itemIndex: 0, type: "public.png", data: bitmap.representation(using: .png, properties: [:])!)
            ])
        let loader = PreviewLoader(library: library)
        weak let image = await loader.image(for: item)?.image
        expect(image != nil && loader.thumbnailCacheStatistics.bytes > 0, "缩略图已被缓存持有")
        loader.releaseIdleCaches()
        expect(image == nil && loader.thumbnailCacheStatistics.bytes == 0, "闲置后缓存对象实际释放")
        expect(await loader.image(for: item) == nil, "休眠期间不启动新缩略图请求")
        loader.resumeLoading()
        let blocker = DatabaseBlocker()
        let hold = blocker.hold(database)
        await blocker.waitUntilHeld()
        var started = false
        let pending = Task {
            started = true
            return await loader.image(for: item)
        }
        while !started { await Task.yield() }
        loader.releaseIdleCaches()
        loader.resumeLoading()
        blocker.release()
        await hold.value
        let stale = await pending.value
        expect(stale == nil && loader.thumbnailCacheStatistics.bytes == 0, "释放后立刻重开，旧缩略图结果不能回填")
        let fresh = await loader.image(for: item)
        expect(fresh != nil && loader.thumbnailCacheStatistics.bytes > 0, "重开后新请求正常生成缩略图")
        await sharedImageLoads(library: library, item: item)
    }

    private static func sharedImageLoads(library: Library, item: Item) async {
        let loader = PreviewLoader(library: library)
        for cancellation in 0...2 {
            loader.releaseIdleCaches()
            loader.resumeLoading()
            let blocker = DatabaseBlocker()
            let hold = blocker.hold(library.database)
            await blocker.waitUntilHeld()
            let previousStarts = loader.imageLoadStartCount
            var started = 0
            let first = Task {
                started += 1
                return await loader.image(for: item)
            }
            let second = Task {
                started += 1
                return await loader.image(for: item)
            }
            while started < 2 { await Task.yield() }
            expect(
                loader.activeImageLoadCount == 1 && loader.imageLoadStartCount == previousStarts + 1,
                "同 key 的两个调用方只启动一次解码")
            if cancellation >= 1 { first.cancel() }
            if cancellation == 2 { second.cancel() }
            if cancellation == 2 {
                await eventually { loader.activeImageLoadCount == 0 }
                expect(loader.activeImageLoadCount == 0, "全部调用方取消后不等数据库或解码结束才移除加载")
            }
            blocker.release()
            await hold.value
            let firstResult = await first.value
            let secondResult = await second.value
            switch cancellation {
            case 0:
                expect(firstResult != nil && firstResult?.image === secondResult?.image, "两个调用方得到同一个图片对象")
            case 1:
                expect(firstResult == nil && secondResult != nil, "取消一个调用方不影响另一个等待者")
            default:
                expect(
                    firstResult == nil && secondResult == nil && loader.thumbnailCacheStatistics.bytes == 0,
                    "全部调用方取消后不填入缓存")
            }
            expect(loader.activeImageLoadCount == 0, "完成后移除进行中任务，不永久持有图片")
        }

        loader.releaseIdleCaches()
        loader.resumeLoading()
        let blocker = DatabaseBlocker()
        let hold = blocker.hold(library.database)
        await blocker.waitUntilHeld()
        var oldStarted = false
        let old = Task {
            oldStarted = true
            return await loader.image(for: item)
        }
        while !oldStarted { await Task.yield() }
        loader.releaseIdleCaches()
        expect(loader.activeImageLoadCount == 0, "闲置释放移除进行中记录")
        loader.resumeLoading()
        var newStarted = false
        let new = Task {
            newStarted = true
            return await loader.image(for: item)
        }
        while !newStarted { await Task.yield() }
        expect(loader.activeImageLoadCount == 1, "同 key 重开拥有新任务")
        blocker.release()
        await hold.value
        let oldResult = await old.value
        let newResult = await new.value
        expect(oldResult == nil && newResult != nil, "旧任务返回不能删除或污染新代任务")
        expect(loader.activeImageLoadCount == 0 && loader.thumbnailCacheStatistics.count == 1, "新代完成后仅图片缓存持有结果")
    }

    private static func sameTabKeepsSearch() {
        let model = SheetModel()
        let collection = UUID()
        model.showLibrary(.collection(collection))
        model.query = "invoice"
        model.isSearchFocused = true
        model.resetForPresentation(opening: .library)
        expect(model.query == "invoice" && model.libraryView == .collection(collection), "同标签重开保留搜索和集合")
        expect(!model.isSearchFocused, "保留搜索但不抢输入焦点")
        model.resetForPresentation(opening: .clipboard)
        expect(model.query.isEmpty && model.libraryView == .all, "换标签重置搜索和库视图")
    }

    /// OB-01–03：只记录请求打开的地址，不调用系统设置，不更改实际授权。
    private static func permissionOnboarding() async {
        let suite = "wdrop-onboarding-\(UUID())"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        var urls: [URL] = []
        let guide = PermissionGuideController { url in
            urls.append(url)
            return true
        }
        guide.panel.alphaValue = 0
        guide.panel.ignoresMouseEvents = true
        guide.isAccessibilityTrusted = { false }
        func begin() -> OnboardingModel { OnboardingModel(guide: guide, defaults: defaults) }

        let skipped = begin()
        expect(skipped.step == .permission(.accessibility), "未获辅助功能授权时先引导自动粘贴")
        skipped.advance()
        expect(skipped.step == .permission(.fullDiskAccess), "跳过自动粘贴仍可选择完全磁盘访问权限")
        skipped.advance()
        expect(skipped.step == .tips && !skipped.automaticPasteEnabled && urls.isEmpty, "两步均跳过不打开系统设置，不误报自动粘贴")

        var returns = 0
        let model = begin()
        expect(model.openSettings { returns += 1 }, "打开辅助功能设置")
        expect(urls.last?.query == "Privacy_Accessibility", "自动粘贴只打开辅助功能")
        guide.dismissCard()
        expect(model.step == .permission(.accessibility) && returns == 1, "关闭辅助功能引导回到原步骤")
        guide.isAccessibilityTrusted = { true }
        expect(model.openSettings { returns += 1 }, "可以重试授权")
        await eventually { returns == 2 }
        expect(model.step == .permission(.fullDiskAccess), "自动粘贴授权成功后进入磁盘权限页")
        expect(begin().step == .permission(.fullDiskAccess), "启动时已有辅助功能权限只显示磁盘权限页")
        expect(model.openSettings { returns += 1 }, "打开完全磁盘访问权限设置")
        expect(urls.last?.query == "Privacy_AllFiles", "磁盘权限打开独立的设置页面")
        await Task.yield()
        expect(returns == 2 && model.step == .permission(.fullDiskAccess), "辅助功能已授权不能让磁盘引导自动完成")
        expect(begin().step == .tips, "系统要求退出并重新打开时继续显示使用提示")
        guide.cancel()
        expect(returns == 3 && begin().step == .permission(.fullDiskAccess), "取消时可继续原授权步骤")
        expect(model.openSettings { returns += 1 }, "重新打开磁盘权限设置")
        guide.start(.fullDiskAccess)
        guide.dismissCard()
        expect(model.step == .tips && returns == 4, "重复打开后手动完成只回到新手提示一次")
        model.finish()
        expect(defaults.bool(forKey: Preferences.Key.hasFinishedOnboarding), "关闭引导后不再主动展示")
        expect(!defaults.bool(forKey: Preferences.Key.resumeOnboardingAtTips), "关闭引导后清除重启进度")

        let failed = PermissionGuideController { _ in false }
        failed.isAccessibilityTrusted = { true }
        let retry = OnboardingModel(guide: failed, defaults: defaults)
        expect(!retry.openSettings { returns += 1 }, "系统设置打开失败时保留引导窗口")
        expect(retry.step == .permission(.fullDiskAccess) && returns == 4, "打开失败不跳过当前步骤")
    }

    /// OB-02、OB-03：设置入口也使用相同的面板。手动完成只结束引导，不伪造授权状态。
    private static func diskAccessCard() {
        for usesPicker in [false, true] {
            let guide = PermissionGuideController(usesAppPicker: usesPicker) { _ in true }
            guide.panel.alphaValue = 0
            guide.panel.ignoresMouseEvents = true
            var results: [PermissionGuideController.Outcome] = []
            guide.start(.accessibility) { results.append($0) }
            guide.start(.fullDiskAccess) { results.append($0) }
            expect(results == [.cancelled], "切换权限结束旧引导")
            guide.follow(CGRect(x: 200, y: 400, width: 700, height: 500))
            let view = guide.panel.contentView!
            view.layoutSubtreeIfNeeded()
            let icon: AppIconDragView? = descendant(in: view)
            expect(guide.panel.isVisible && (icon == nil) == usesPicker, "仅拖拽版挂载可拖动图标")
            guide.dismissCard()
            expect(results == [.cancelled, .finished] && !guide.panel.isVisible, "完成磁盘引导收起面板，不声称已授权")
        }
    }

    /// Issue #13：卡片上的循环动画在窗口隐藏后仍会逐帧刷新，所以只能在显示期间挂载。
    /// 不打开系统设置，直接传入它的窗口位置；面板全透明，等待期间不接收鼠标。
    private static func hiddenGuideUnmountsCard() async {
        let guide = PermissionGuideController(usesAppPicker: false)
        let panel = guide.panel
        panel.alphaValue = 0
        panel.ignoresMouseEvents = true
        func icon() -> AppIconDragView? {
            panel.contentView?.layoutSubtreeIfNeeded()
            return panel.contentView.flatMap { descendant(in: $0) }
        }
        let settings = CGRect(x: 200, y: 400, width: 700, height: 500)

        expect(icon() == nil, "引导没有开始时不挂载卡片")
        guide.follow(settings)
        weak let first = icon()
        expect(panel.isVisible && first != nil, "系统设置在前台时显示卡片")
        let size = panel.frame.size
        expect(size.width == 350 + FloatingCard.shadowMargin * 2 && size.height > 100, "面板按卡片内容设置大小")

        guide.follow(nil)
        expect(!panel.isVisible, "切到其他 App 时隐藏卡片")
        await eventually { first == nil && icon() == nil }

        guide.follow(settings)
        weak let second = icon()
        expect(panel.isVisible && second != nil && panel.frame.size == size, "切回系统设置时恢复同样大小的卡片")
        guide.cancel()
        expect(!panel.isVisible, "引导结束时隐藏卡片")
        await eventually { second == nil && icon() == nil }

        // 拖动途中切走再切回：开始拖的视图已经离开窗口，拖动结束时仍要让面板恢复接收鼠标
        guide.follow(settings)
        guard let dragged = icon() else { fatalError("再次开始引导时应显示卡片") }
        panel.ignoresMouseEvents = false
        dragged.beginPassthrough()
        expect(panel.ignoresMouseEvents, "拖动期间面板不接收鼠标")
        guide.follow(nil)
        await eventually { dragged.window == nil }
        guide.follow(settings)
        expect(icon() != nil && icon() !== dragged && panel.ignoresMouseEvents, "拖动没有结束时重新显示，面板仍不接收鼠标")
        dragged.endPassthrough()
        expect(!panel.ignoresMouseEvents, "拖动结束后面板恢复接收鼠标")
        guide.cancel()
    }

    private static func descendant<V: NSView>(in view: NSView) -> V? {
        (view as? V) ?? view.subviews.lazy.compactMap { descendant(in: $0) }.first
    }

    private final class DatabaseBlocker: @unchecked Sendable {
        nonisolated private let gate = DispatchSemaphore(value: 0)
        nonisolated private let entered = DispatchSemaphore(value: 0)
        func hold(_ database: AppDatabase) -> Task<Void, Never> {
            Task.detached { [self] in
                database.writer.writeWithoutTransaction { _ in
                    entered.signal()
                    gate.wait()
                }
            }
        }
        func waitUntilHeld() async {
            await withCheckedContinuation { continuation in
                DispatchQueue.global().async { [self] in
                    entered.wait()
                    continuation.resume()
                }
            }
        }
        func release() { gate.signal() }
    }

    private static func eventually(_ condition: () -> Bool) async {
        for _ in 0..<150 {
            if condition() { return }
            try? await Task.sleep(for: .milliseconds(20))
        }
        fatalError("等待闲置/数据库结果超时")
    }

    private static func expect(_ condition: Bool, _ message: String) {
        guard condition else { fatalError(message) }
        checks += 1
    }
}
