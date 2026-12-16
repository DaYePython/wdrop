import AppKit
import Core
import Search
import SwiftUI

/// 管理窗口的内容区（MW-01、D-39、U-06、U-07）：网格或列表，支持搜索、筛选、排序、多选、空格独立查看、
/// 可收起的右侧详情抽屉以及选中时的底部上下文批量操作栏。
struct ItemBrowser: View {
    @Bindable var model: ManagementModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 0) {
            VStack(spacing: 0) {
                if !model.filterSelection.isEmpty {
                    ActiveFilterStrip(model: model)
                }
                content
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .overlay(alignment: .bottom) {
                        if !model.selection.isEmpty && !model.isContentReleased {
                            SelectionActionBar(model: model)
                                .padding(.horizontal, 12)
                                .padding(.bottom, 18)
                                .transition(
                                    reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
                        }
                    }
                    .animation(
                        reduceMotion ? .easeInOut(duration: 0.16) : .spring(duration: 0.24, bounce: 0.2),
                        value: model.selection.isEmpty)
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                StatusBar(model: model)
            }

            if model.showsInspector {
                Divider()
                ItemInspector(model: model)
                    .frame(width: 268)
                    .transition(reduceMotion ? .opacity : .move(edge: .trailing).combined(with: .opacity))
            }
        }
        .animation(reduceMotion ? .easeInOut(duration: 0.18) : .snappy(duration: 0.22), value: model.showsInspector)
        .modifier(ItemBrowserToolbar(model: model))
        .background {
            CommandFHandler()
                .frame(width: 0, height: 0)
                .accessibilityHidden(true)
        }
        .task(id: model.request) {
            guard let request = model.request else { return }
            await model.observe(request)
        }
        .task(id: model.facetsRequest) {
            guard let request = model.facetsRequest else { return }
            await model.observeFacets(request)
        }
    }

    @ViewBuilder private var content: some View {
        if model.isContentReleased {
            Color.clear
        } else if model.result.rows.isEmpty {
            if model.hasLoaded {
                emptyState
            } else {
                Color.clear
            }
        } else if model.layout == .grid {
            ItemGrid(model: model)
                .modifier(SelectionCommands(model: model))
        } else {
            ItemTable(model: model)
                .modifier(SelectionCommands(model: model))
        }
    }

    @ViewBuilder private var emptyState: some View {
        let query = model.query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !query.isEmpty {
            ContentUnavailableView.search(text: query)
        } else if !model.filterSelection.isEmpty {
            ContentUnavailableView {
                Label("No Matching Items", systemImage: "line.3.horizontal.decrease.circle")
            } description: {
                Text("Try removing or changing a filter.")
            } actions: {
                Button("Clear Filters") { model.resetFilters() }
                    .buttonStyle(.borderedProminent)
            }
        } else {
            switch model.section {
            case .clipboard:
                ContentUnavailableView(
                    "No Clipboard History Yet", systemImage: "doc.on.clipboard",
                    description: Text("Things you copy will appear here."))
            case .recentlyDeleted:
                ContentUnavailableView(
                    "No Recently Deleted Items", systemImage: "trash",
                    description: Text("Items deleted from the library stay here for 30 days."))
            case .collection:
                ContentUnavailableView(
                    "This Collection Is Empty", systemImage: "folder",
                    description: Text("Right-click a card and choose Add to Collection."))
            default:
                ContentUnavailableView(
                    "Nothing Here Yet", systemImage: "archivebox",
                    description: Text("Select a card and press ⌘P to pin it to the library."))
            }
        }
    }
}

// MARK: - 筛选（U-06）

/// U-06：管理工具栏中的筛选菜单，复用与底部栏一致的分面统计与选项。
private struct ManagementFilterMenu: View {
    @Bindable var model: ManagementModel

    private var isActive: Bool { !model.filterSelection.isEmpty }
    private var showsCategory: Bool {
        if case .category = model.section { return false }
        return !model.facets.categories.isEmpty || model.filterSelection.category != nil
    }
    private var showsStorage: Bool {
        model.section != .clipboard && !model.facets.storages.isEmpty
    }

    var body: some View {
        Menu {
            Menu("Type") {
                Toggle("All Types", isOn: clearing(\.kind, \.storage))
                Divider()
                ForEach(model.facets.kinds, id: \.value) { option in
                    Toggle(isOn: choosing(\.kind, option.value)) { Text(option.value.title) }
                        .badge(option.count)
                }
                if showsStorage {
                    Section {
                        ForEach(model.facets.storages, id: \.value) { option in
                            Toggle(isOn: choosing(\.storage, option.value)) { StorageBadge.title(for: option.value) }
                                .badge(option.count)
                        }
                    } header: {
                        Text(LocalizedStringResource("filter.storage", defaultValue: "Storage"))
                    }
                }
            }
            if showsCategory {
                Menu("Category") {
                    Toggle("All Categories", isOn: clearing(\.category))
                    Divider()
                    ForEach(model.facets.categories, id: \.value) { option in
                        Toggle(isOn: choosing(\.category, option.value)) { Text(CategoryName.title(for: option.value)) }
                            .badge(option.count)
                    }
                }
            }
            Menu("Source") {
                Toggle("All Apps", isOn: clearing(\.sourceApp))
                Divider()
                ForEach(model.facets.sourceApps, id: \.bundleID) { app in
                    Toggle(isOn: choosing(\.sourceApp, app.bundleID)) {
                        Label {
                            Text(Self.appName(of: app.bundleID, recorded: app.name))
                        } icon: {
                            if let icon = Self.menuIcon(for: app.bundleID, previews: model.previews) {
                                Image(nsImage: icon)
                            }
                        }
                    }
                    .badge(app.count)
                }
            }
            Menu("Time") {
                Toggle("Any Time", isOn: clearing(\.time))
                Divider()
                ForEach(SheetCards.TimeRange.allCases, id: \.self) { range in
                    Toggle(isOn: choosing(\.time, range)) { Text(range.title) }
                }
            }
            if isActive {
                Divider()
                Button("Clear Filters", role: .destructive) { model.resetFilters() }
            }
        } label: {
            Label(
                "Filter",
                systemImage: isActive ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle"
            )
            .foregroundStyle(isActive ? Color.accentColor : .primary)
        }
        .help(Text("Filter"))
    }

    private func choosing<Value: Equatable>(
        _ keyPath: WritableKeyPath<SheetCards.FilterSelection, Value?>, _ value: Value
    ) -> Binding<Bool> {
        Binding {
            model.filterSelection[keyPath: keyPath] == value
        } set: { isOn in
            model.filterSelection[keyPath: keyPath] = isOn ? value : nil
        }
    }

    private func clearing<A, B>(
        _ first: WritableKeyPath<SheetCards.FilterSelection, A?>,
        _ second: WritableKeyPath<SheetCards.FilterSelection, B?>
    ) -> Binding<Bool> {
        Binding {
            model.filterSelection[keyPath: first] == nil && model.filterSelection[keyPath: second] == nil
        } set: { _ in
            model.filterSelection[keyPath: first] = nil
            model.filterSelection[keyPath: second] = nil
        }
    }

    private func clearing<A>(_ keyPath: WritableKeyPath<SheetCards.FilterSelection, A?>) -> Binding<Bool> {
        clearing(keyPath, keyPath)
    }

    fileprivate static func appName(of bundleID: String, recorded name: String?) -> String {
        if bundleID == Item.otherDeviceSource { return String(localized: "Other Device") }
        return name ?? bundleID
    }

    fileprivate static func menuIcon(for bundleID: String, previews: PreviewLoader) -> NSImage? {
        previews.menuAppIcon(for: bundleID)
    }
}

/// U-06：已激活筛选条件的紧凑标签条，仅在有筛选生效时显示。
private struct ActiveFilterStrip: View {
    @Bindable var model: ManagementModel

    var body: some View {
        HStack(spacing: 6) {
            if let kind = model.filterSelection.kind {
                chip(Text(kind.title)) { model.filterSelection.kind = nil }
            }
            if let storage = model.filterSelection.storage {
                chip(StorageBadge.title(for: storage)) { model.filterSelection.storage = nil }
            }
            if let category = model.filterSelection.category {
                chip(Text(CategoryName.title(for: category))) { model.filterSelection.category = nil }
            }
            if let bundleID = model.filterSelection.sourceApp {
                let name = model.facets.sourceApps.first { $0.bundleID == bundleID }?.name
                chip(Text(verbatim: ManagementFilterMenu.appName(of: bundleID, recorded: name))) {
                    model.filterSelection.sourceApp = nil
                }
            }
            if let time = model.filterSelection.time {
                chip(Text(time.title)) { model.filterSelection.time = nil }
            }
            Spacer(minLength: 8)
            Button("Clear Filters") { model.resetFilters() }
                .buttonStyle(.link)
                .font(.system(size: 11.5))
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
    }

    private func chip(_ title: Text, onRemove: @escaping () -> Void) -> some View {
        HStack(spacing: 4) {
            title
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(Color.accentColor)
            Button(action: onRemove) {
                Image(systemName: "xmark")
                    .font(.system(size: 8.5, weight: .bold))
                    .foregroundStyle(Color.accentColor.opacity(0.8))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text("Remove"))
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Color.accentColor.opacity(0.14), in: Capsule())
    }
}

// MARK: - 网格

/// 网格视图：和 Sheet 一样的卡片。点击选中，⌘ 点击、⇧ 点击多选，双击打开，空格查看（D-39）。
private struct ItemGrid: View {
    private static let spacing: CGFloat = 18

    let model: ManagementModel
    /// SH-26：和 Sheet 用同样的卡片尺寸。
    @AppStorage(Preferences.Key.sheetCardSize) private var cardSize = CardSize.medium
    /// 点击卡片后网格获得焦点，⌘A、↩、空格、⌫ 才能作用于它。
    @FocusState private var isFocused: Bool

    var body: some View {
        ScrollView {
            LazyVGrid(
                columns: [
                    GridItem(
                        .adaptive(minimum: cardSize.size.width, maximum: cardSize.size.width), spacing: Self.spacing)
                ],
                spacing: Self.spacing
            ) {
                ForEach(model.result.rows) { row in
                    ItemCard(
                        item: row.item, isSelected: model.selection.contains(row.id), number: nil,
                        previews: model.previews, isTextTruncated: row.isTextTruncated,
                        collection: model.collections.displayCollection(for: row.item, viewing: model.currentCollection)
                    )
                    .onTapGesture(count: 2) {
                        open(row.item)
                    }
                    .simultaneousGesture(
                        TapGesture().onEnded {
                            model.click(row.id, modifiers: NSEvent.modifierFlags)
                            isFocused = true
                        }
                    )
                    .contextMenu {
                        // 在选中的卡片上右键时作用于全部选中的卡片（同 Finder）
                        let ids = model.selection.contains(row.id) ? model.selection : [row.id]
                        ManagementItemMenu(items: model.items(forContextMenuOn: ids), model: model)
                            .labelStyle(.titleAndIcon)
                    }
                }
            }
            .padding(20)
            // U-07：底部留出空间，避免最后一行卡片被选中浮条完全挡住。
            .padding(.bottom, model.selection.isEmpty ? 0 : 52)
        }
        .environment(\.cardSize, cardSize)
        .environment(\.searchHighlight, model.highlight)
        // 点击卡片以外的地方取消选择
        .background {
            Color.clear
                .contentShape(Rectangle())
                .onTapGesture {
                    model.selection = []
                    isFocused = true
                }
        }
        .focusable()
        .focused($isFocused)
        .focusEffectDisabled()
        .onCommand(#selector(NSResponder.selectAll(_:))) {
            model.selectAll()
        }
        .onKeyPress(.return) {
            guard model.selectedItems.count == 1, let item = model.selectedItems.first else { return .ignored }
            open(item)
            return .handled
        }
    }

    private func open(_ item: Item) {
        if !model.isRecentlyDeleted, item.isFile || item.kind == .link {
            model.perform(.open(item))
        } else {
            model.perform(.quickLook(item))
        }
    }
}

/// 网格和列表共用的按键：⌫ / ⌘⌫ 删除选中的条目，⌘C 复制，空格打开独立「查看」窗口（U-06、D-39）。
private struct SelectionCommands: ViewModifier {
    let model: ManagementModel

    func body(content: Content) -> some View {
        content
            .onDeleteCommand {
                let items = model.selectedItems
                if !items.isEmpty { model.perform(.delete(items)) }
            }
            .onCommand(#selector(NSText.copy(_:))) {
                // MW-02：「最近删除」中的条目不能通过 ⌘C 复制，只能查看、恢复或彻底删除。
                guard !model.isRecentlyDeleted else { return }
                let items = model.selectedItems
                if !items.isEmpty { model.perform(.copy(items)) }
            }
            .onKeyPress(.space) {
                guard model.selection.count == 1 else { return .ignored }
                model.quickLookSelected()
                return .handled
            }
    }
}

// MARK: - 列表

/// 列表视图：可以按名称、类型、分类、来源、大小、时间排序（MW-01）。剪贴板的完整历史就是这张表格（CB-35）。
private struct ItemTable: View {
    @Bindable var model: ManagementModel

    var body: some View {
        Table(model.result.rows, selection: $model.selection, sortOrder: $model.sortOrder) {
            TableColumn("Name", value: \.sortTitle) { row in
                HStack(spacing: 8) {
                    ItemIcon(item: row.item, previews: model.previews)
                    Text(verbatim: row.item.displayTitle)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            .width(min: 140, ideal: 190)
            TableColumn("Type", value: \.sortKind) { row in
                Text(row.item.kind.singularTitle)
            }
            .width(min: 48, ideal: 60)
            TableColumn("Category", value: \.sortCategory) { row in
                // U-06：分类列以微胶囊呈现，提升表格扫读清晰度。
                if let category = row.item.category {
                    Text(CategoryName.title(for: category))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(Color.secondary.opacity(0.12), in: Capsule())
                        .lineLimit(1)
                }
            }
            .width(min: 64, ideal: 88)
            TableColumn("Source", value: \.sortSource) { row in
                // U-06：来源列补齐 14pt 来源 App 图标。
                if let name = sourceName(of: row.item) {
                    HStack(spacing: 6) {
                        sourceIcon(for: row.item)
                        Text(verbatim: name)
                            .lineLimit(1)
                    }
                }
            }
            .width(min: 72, ideal: 96)
            TableColumn("Size", value: \.size) { row in
                if row.size > 0 {
                    Text(row.size, format: .byteCount(style: .file))
                        .monospacedDigit()
                }
            }
            .width(min: 46, ideal: 60)
            TableColumn(dateTitle, value: \.sortDate) { row in
                Text(row.sortDate.formatted(date: .numeric, time: .shortened))
                    .monospacedDigit()
            }
            .width(min: 92, ideal: 118)
        }
        .contextMenu(forSelectionType: Item.ID.self) { ids in
            ManagementItemMenu(items: model.items(forContextMenuOn: ids), model: model)
                .labelStyle(.titleAndIcon)
        } primaryAction: { ids in
            // 双击或回车：文件/链接默认打开，其他条目打开独立查看窗口（U-06、D-39）
            let items = model.items(forContextMenuOn: ids)
            guard items.count == 1, let item = items.first else { return }
            if !model.isRecentlyDeleted, item.isFile || item.kind == .link {
                model.perform(.open(item))
            } else {
                model.perform(.quickLook(item))
            }
        }
    }

    private var dateTitle: LocalizedStringKey {
        switch model.section {
        case .clipboard: "Date Copied"
        case .recentlyDeleted: "Date Deleted"
        default: "Date Added"
        }
    }

    private func sourceName(of item: Item) -> String? {
        if item.sourceApp == Item.otherDeviceSource { return String(localized: "Other Device") }
        return item.sourceAppName
    }

    @ViewBuilder private func sourceIcon(for item: Item) -> some View {
        if item.sourceApp == Item.otherDeviceSource {
            Image(systemName: "iphone")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .frame(width: 14, height: 14)
        } else if let bundleID = item.sourceApp, !bundleID.hasPrefix(Item.agentSourcePrefix),
            let icon = model.previews.appIcon(for: bundleID)
        {
            Image(nsImage: icon)
                .resizable()
                .frame(width: 14, height: 14)
        }
    }
}

/// 列表中的小图标：图片和文件用缩略图，其他条目用类型的图标。
struct ItemIcon: View {
    /// MW-01：18 pt 的图标在 Retina 屏上需要 36 px，64 px 留有缩放余量。
    private static let clipboardImagePixelSize = 64

    let item: Item
    let previews: PreviewLoader
    @State private var image: NSImage?

    var body: some View {
        Group {
            if let image, !item.isSensitive {
                Image(nsImage: image)
                    .resizable()
                    .scaledToFit()
            } else {
                Image(systemName: item.kind.systemImage)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(width: 18, height: 18)
        .task(id: item.id) {
            guard item.isFile || item.kind == .image else { return }
            let pixelSize = item.isFile ? PreviewLoader.thumbnailPixelSize : Self.clipboardImagePixelSize
            image = await previews.image(for: item, maximumPixelSize: pixelSize)?.image
        }
    }
}

// MARK: - 右侧预览抽屉（U-06、D-39）

/// U-06、D-39：管理窗口右侧轻量详情预览面板；条目详情状态放在单选子视图内，取消选择或闲置释放时立即卸载。
private struct ItemInspector: View {
    let model: ManagementModel

    var body: some View {
        Group {
            if model.isContentReleased {
                Color.clear
            } else if let row = model.primarySelectedRow {
                ItemInspectorDetail(row: row, model: model)
                    .id(row.id)
            } else if model.selection.count > 1 {
                VStack(spacing: 8) {
                    Image(systemName: "square.stack.3d.up")
                        .font(.system(size: 26))
                        .foregroundStyle(.secondary)
                    Text("\(model.selection.count) items selected")
                        .font(.system(size: 13, weight: .semibold))
                    Text("Use the action bar below to organize or delete them together.")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                .padding(20)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                VStack(spacing: 8) {
                    Image(systemName: "sidebar.trailing")
                        .font(.system(size: 24))
                        .foregroundStyle(.tertiary)
                    Text("No Selection")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(.secondary)
                    Text("Select an item to preview it here, or press Space to open it in a window.")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.tertiary)
                        .multilineTextAlignment(.center)
                }
                .padding(20)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Color(nsColor: .controlBackgroundColor).opacity(0.45))
    }
}

/// 单选条目的预览内容与异步加载状态；随单选切换和闲置释放自动销毁，不跨状态残留图片或旧内容。
private struct ItemInspectorDetail: View {
    let row: ItemRow
    let model: ManagementModel
    @State private var loadedItem: Item?
    @State private var previewImage: PreviewLoader.Image?
    @State private var isHoveringImage = false
    @State private var showsSensitive = false

    private struct LoadKey: Equatable {
        let id: Item.ID
        let contentHash: String?
        let isSensitive: Bool
        let title: String
        let kind: ItemKind
        let category: String?
        let storage: StorageMode
        let sourceApp: String?
        let sourceAppName: String?
        let createdAt: Date
        let blobHash: String?
        let bookmark: Data?
        let lastKnownPath: String?
        let deletedAt: Date?
        let searchText: String
        let showsSensitive: Bool
    }

    private var loadKey: LoadKey {
        LoadKey(
            id: row.id, contentHash: row.item.contentHash, isSensitive: row.item.isSensitive, title: row.item.title,
            kind: row.item.kind, category: row.item.category, storage: row.item.storage,
            sourceApp: row.item.sourceApp, sourceAppName: row.item.sourceAppName, createdAt: row.item.createdAt,
            blobHash: row.item.blobHash, bookmark: row.item.bookmark, lastKnownPath: row.item.lastKnownPath,
            deletedAt: row.item.deletedAt, searchText: row.item.searchText, showsSensitive: showsSensitive)
    }

    /// 遮罩状态始终直接以最新观察到的 `row.item.isSensitive` 为准，标记为敏感后立刻遮盖。
    private var isMasked: Bool {
        row.item.isSensitive && !showsSensitive
    }

    private var displayItem: Item {
        if let loadedItem, loadedItem.id == row.id, loadedItem.contentHash == row.item.contentHash,
            loadedItem.isSensitive == row.item.isSensitive, loadedItem.title == row.item.title,
            loadedItem.category == row.item.category, loadedItem.sourceApp == row.item.sourceApp,
            loadedItem.sourceAppName == row.item.sourceAppName, loadedItem.createdAt == row.item.createdAt,
            loadedItem.deletedAt == row.item.deletedAt
        {
            return loadedItem
        }
        return row.item
    }

    var body: some View {
        let item = displayItem
        let isDeleted = model.isRecentlyDeleted || item.deletedAt != nil
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                previewSurface(for: item)
                VStack(alignment: .leading, spacing: 4) {
                    Text(
                        verbatim: isMasked ? String(localized: "Sensitive content") : item.displayTitle
                    )
                    .font(.system(size: 13.5, weight: .semibold))
                    .lineLimit(3)
                    Text(item.kind.singularTitle)
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                }
                HStack(spacing: 8) {
                    Button {
                        model.quickLook(item)
                    } label: {
                        Label("View Item", systemImage: "eye")
                            .frame(maxWidth: .infinity)
                    }
                    .controlSize(.small)
                    if isDeleted {
                        // MW-02：「最近删除」只提供查看、恢复和彻底删除，不提供复制或钉住。
                        Button {
                            model.perform(.restore([item]))
                        } label: {
                            Label("Restore", systemImage: "arrow.uturn.backward")
                                .frame(maxWidth: .infinity)
                        }
                        .controlSize(.small)
                        Button(role: .destructive) {
                            model.perform(.delete([item]))
                        } label: {
                            Image(systemName: "trash")
                        }
                        .controlSize(.small)
                        .help(Text("Delete Permanently"))
                        .accessibilityLabel(Text("Delete Permanently"))
                    } else {
                        Button {
                            model.perform(.copy([item]))
                        } label: {
                            Label("Copy", systemImage: "doc.on.doc")
                                .frame(maxWidth: .infinity)
                        }
                        .controlSize(.small)
                        if item.zone != .library {
                            Button {
                                model.perform(.pin([item]))
                            } label: {
                                Image(systemName: "pin")
                            }
                            .controlSize(.small)
                            .help(Text("Pin to Library"))
                            .accessibilityLabel(Text("Pin to Library"))
                        }
                    }
                }
                Divider()
                metadata(for: item, size: row.size)
            }
            .padding(14)
        }
        .onChange(of: row.item.isSensitive) { _, isSensitive in
            if isSensitive {
                showsSensitive = false
                previewImage = nil
            }
        }
        .task(id: loadKey) {
            if isMasked {
                loadedItem = nil
                previewImage = nil
                return
            }
            let targetID = row.id
            let database = model.database
            let full =
                await Task.detached(priority: .userInitiated) {
                    try? database.item(id: targetID)
                }.value ?? row.item
            guard !Task.isCancelled, !model.isContentReleased, model.primarySelectedRow?.id == targetID else { return }
            loadedItem = full
            if full.isFile || full.kind == .image {
                let image = await model.previews.image(for: full)
                guard !Task.isCancelled, !model.isContentReleased, model.primarySelectedRow?.id == targetID,
                    !row.item.isSensitive || showsSensitive
                else { return }
                previewImage = image
            } else {
                previewImage = nil
            }
        }
    }

    @ViewBuilder private func previewSurface(for item: Item) -> some View {
        if isMasked {
            VStack(spacing: 8) {
                Image(systemName: "eye.slash")
                    .font(.system(size: 22))
                    .foregroundStyle(.secondary)
                Text("Sensitive content")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(.secondary)
                Button("Reveal") { showsSensitive = true }
                    .controlSize(.small)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 150)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        } else if item.kind == .color, let info = ColorInfo(hex: item.searchText) {
            VStack(spacing: 0) {
                Color(red: Double(info.red) / 255, green: Double(info.green) / 255, blue: Double(info.blue) / 255)
                    .frame(height: 110)
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: info.hexString)
                    Text(verbatim: info.rgbString).foregroundStyle(.secondary)
                    Text(verbatim: info.hslString).foregroundStyle(.secondary)
                }
                .font(.system(size: 11, design: .monospaced))
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(9)
                .background(Color.primary.opacity(0.05))
            }
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        } else if item.kind == .image || item.isFile {
            ZStack {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color.primary.opacity(0.05))
                if let previewImage {
                    PreviewThumbnail(
                        image: previewImage, item: item, previews: model.previews, isHovering: isHoveringImage
                    )
                    .padding(8)
                } else {
                    Image(systemName: item.kind.systemImage)
                        .font(.system(size: 30, weight: .light))
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: 164)
            .onHover { isHoveringImage = $0 }
            .onDisappear { isHoveringImage = false }
        } else {
            ScrollView {
                Text(verbatim: String(item.searchText.prefix(4_000)))
                    .font(.system(size: 12, design: item.kind == .link ? .monospaced : .default))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
            }
            .frame(maxWidth: .infinity)
            .frame(minHeight: 120, maxHeight: 220)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
    }

    private func metadata(for item: Item, size: Int64) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            if let source = item.sourceApp == Item.otherDeviceSource
                ? String(localized: "Other Device") : item.sourceAppName
            {
                metaRow("Source", value: Text(verbatim: source))
            }
            if let category = item.category {
                metaRow("Category", value: Text(CategoryName.title(for: category)))
            }
            if item.isFile {
                metaRow("Storage", value: StorageBadge.title(for: item.storage))
            }
            if size > 0 {
                metaRow("Size", value: Text(size, format: .byteCount(style: .file)).monospacedDigit())
            } else if !item.isFile && item.kind != .image {
                metaRow("Length", value: Text("\(item.searchText.count.formatted()) characters").monospacedDigit())
            }
            metaRow(
                item.deletedAt != nil ? "Date Deleted" : "Date Added",
                value: Text((item.deletedAt ?? item.createdAt).formatted(date: .numeric, time: .shortened))
                    .monospacedDigit())
        }
    }

    private func metaRow(_ label: LocalizedStringKey, value: Text) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
            Spacer(minLength: 8)
            value
                .font(.system(size: 11.5))
                .multilineTextAlignment(.trailing)
                .lineLimit(2)
        }
    }
}

// MARK: - 菜单与上下文批量操作条

/// 右键菜单（MW-01、D-39、U-06）：作用于选中的全部条目。支持在管理窗口中打开独立查看窗口。
private struct ManagementItemMenu: View {
    let items: [Item]
    let model: ManagementModel

    var body: some View {
        let count = items.count
        if model.isRecentlyDeleted {
            if count == 1, let first = items.first {
                Button("View Item", systemImage: "eye") { model.perform(.quickLook(first)) }
            }
            Button(count == 1 ? "Restore" : "Restore \(count) Items") { model.perform(.restore(items)) }
            Divider()
            Button(
                count == 1 ? "Delete Permanently" : "Delete \(count) Items Permanently", systemImage: "trash",
                role: .destructive
            ) {
                model.perform(.delete(items))
            }
        } else if let first = items.first {
            if count == 1 {
                Button("View Item", systemImage: "eye") { model.perform(.quickLook(first)) }
                if first.isFile || first.kind == .link {
                    Button("Open") { model.perform(.open(first)) }
                }
                if first.storage == .reference {
                    Button("Show in Finder") { model.perform(.revealInFinder(first)) }
                }
            }
            Button(count == 1 ? "Copy" : "Copy \(count) Items") { model.perform(.copy(items)) }
            // ST-35、D-42：只有引用的文件在用户自己的文件夹中
            if items.allSatisfy({ $0.storage == .reference }) {
                Button(count == 1 ? "Copy Path" : "Copy \(count) Paths") { model.perform(.copyPath(items)) }
            }
            Divider()
            if items.contains(where: { $0.zone != .library }) {
                Button(count == 1 ? "Pin to Library" : "Pin \(count) Items to Library", systemImage: "pin") {
                    model.perform(.pin(items))
                }
            }
            CollectionMenu(
                items: items, collections: model.collections.collections, current: model.currentCollection,
                perform: model.perform)
            CategoryMenu(items: items, perform: model.perform)
            if count == 1 {
                // ST-26
                if first.isContentEditable {
                    Button("Edit") { model.perform(.edit(first)) }
                }
                // ST-25
                Button("Rename") { model.perform(.rename(first)) }
            }
            Divider()
            Button(
                deleteTitle(count: count, inLibrary: first.zone == .library), systemImage: "trash", role: .destructive
            ) {
                model.perform(.delete(items))
            }
        }
    }

    private func deleteTitle(count: Int, inLibrary: Bool) -> LocalizedStringKey {
        switch (count, inLibrary) {
        case (1, true): "Move to Recently Deleted"
        case (1, false): "Delete"
        case (_, true): "Move \(count) Items to Recently Deleted"
        case (_, false): "Delete \(count) Items"
        }
    }
}

/// U-07：选中条目时在底部浮现的上下文 Liquid Glass 批量操作栏，按可用宽度自适应降级，确保删除与取消选择始终可达。
struct SelectionActionBar: View {
    let model: ManagementModel

    private enum Density {
        case full
        case iconsOnly
        case overflowMenu
        case minimal
    }

    var body: some View {
        let items = model.selectedItems
        ViewThatFits(in: .horizontal) {
            bar(items: items, density: .full)
            bar(items: items, density: .iconsOnly)
            bar(items: items, density: .overflowMenu)
            bar(items: items, density: .minimal)
        }
    }

    private func bar(items: [Item], density: Density) -> some View {
        HStack(spacing: density == .full ? 8 : (density == .iconsOnly ? 4 : 3)) {
            if density == .full {
                Text("^[\(items.count) item](inflect: true) selected")
                    .font(.system(size: 12, weight: .semibold).monospacedDigit())
                    .foregroundStyle(Color.accentColor)
                    .padding(.leading, 4)
                Divider().frame(height: 16)
            } else if density != .minimal {
                Text(items.count, format: .number)
                    .font(.system(size: 12, weight: .semibold).monospacedDigit())
                    .foregroundStyle(Color.accentColor)
                    .padding(.horizontal, density == .overflowMenu ? 2 : 4)
                    .accessibilityLabel(Text("^[\(items.count) item](inflect: true) selected"))
                Divider().frame(height: 16)
            }

            if density == .overflowMenu || density == .minimal {
                overflowActions(items: items)
            } else {
                inlineActions(items: items, iconOnly: density == .iconsOnly)
            }

            if density != .minimal {
                Divider().frame(height: 16)
            }

            Button {
                model.selection = []
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(.secondary)
                    .frame(width: 24, height: 24)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .hoverHighlight(in: Circle())
            .help(Text("Clear Selection"))
            .accessibilityLabel(Text("Clear Selection"))
        }
        .padding(.horizontal, density == .full ? 12 : (density == .iconsOnly ? 8 : 6))
        .padding(.vertical, 6)
        .floatingCard(in: Capsule())
        .fixedSize()
    }

    @ViewBuilder private func inlineActions(items: [Item], iconOnly: Bool) -> some View {
        if model.isRecentlyDeleted {
            // MW-02：「最近删除」单选提供查看、恢复、彻底删除，多选提供恢复、彻底删除。
            if items.count == 1, let first = items.first {
                actionButton("View Item", systemImage: "eye", iconOnly: iconOnly) { model.perform(.quickLook(first)) }
            }
            actionButton("Restore", systemImage: "arrow.uturn.backward", iconOnly: iconOnly) {
                model.perform(.restore(items))
            }
            actionButton("Delete Permanently", systemImage: "trash", destructive: true, iconOnly: iconOnly) {
                model.perform(.delete(items))
            }
        } else {
            if items.count == 1, let first = items.first {
                actionButton("View Item", systemImage: "eye", iconOnly: iconOnly) { model.perform(.quickLook(first)) }
            }
            if model.section == .clipboard {
                actionButton("Pin to Library", systemImage: "pin", iconOnly: iconOnly) { model.perform(.pin(items)) }
            }
            Menu {
                CollectionMenuItems(
                    items: items, collections: model.collections.collections, current: model.currentCollection,
                    perform: model.perform)
            } label: {
                barLabel("Add to Collection", systemImage: "folder.badge.plus", iconOnly: iconOnly)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .hoverHighlight(in: Capsule())
            .help(Text("Add to Collection"))
            .accessibilityLabel(Text("Add to Collection"))

            if let collection = model.currentCollection {
                actionButton(
                    "Remove", systemImage: "folder.badge.minus", help: "Remove from “\(collection.name)”",
                    iconOnly: iconOnly
                ) {
                    model.perform(.removeFromCollection(items, collection))
                }
            }

            Menu {
                CategoryMenu(items: items, perform: model.perform)
            } label: {
                barLabel("Category", systemImage: "tag", iconOnly: iconOnly)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .hoverHighlight(in: Capsule())
            .help(Text("Category"))
            .accessibilityLabel(Text("Category"))

            actionButton("Delete", systemImage: "trash", destructive: true, iconOnly: iconOnly) {
                model.perform(.delete(items))
            }
        }
    }

    @ViewBuilder private func overflowActions(items: [Item]) -> some View {
        Menu {
            ManagementItemMenu(items: items, model: model)
        } label: {
            barLabel("More", systemImage: "ellipsis.circle", iconOnly: true)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .hoverHighlight(in: Capsule())
        .help(Text("More"))
        .accessibilityLabel(Text("More"))

        actionButton(
            model.isRecentlyDeleted ? "Delete Permanently" : "Delete",
            systemImage: "trash", destructive: true, iconOnly: true
        ) {
            model.perform(.delete(items))
        }
    }

    @ViewBuilder private func barLabel(
        _ title: LocalizedStringKey, systemImage: String, destructive: Bool = false, iconOnly: Bool
    ) -> some View {
        Group {
            if iconOnly {
                Image(systemName: systemImage)
                    .font(.system(size: 12.5, weight: .medium))
                    .frame(width: 26, height: 26)
            } else {
                Label(title, systemImage: systemImage)
                    .font(.system(size: 12, weight: .medium))
                    .lineLimit(1)
                    .padding(.horizontal, 8)
                    .frame(height: 26)
            }
        }
        .foregroundStyle(destructive ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
        .contentShape(Capsule())
    }

    private func actionButton(
        _ title: LocalizedStringKey, systemImage: String, help: LocalizedStringKey? = nil, destructive: Bool = false,
        iconOnly: Bool, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            barLabel(title, systemImage: systemImage, destructive: destructive, iconOnly: iconOnly)
        }
        .buttonStyle(.plain)
        .hoverHighlight(in: Capsule())
        .help(Text(help ?? title))
        .accessibilityLabel(Text(help ?? title))
    }
}

/// 网格视图的排序菜单，和列表视图的列标题共用排序。
private struct SortMenu: View {
    @Bindable var model: ManagementModel

    var body: some View {
        Menu {
            Picker("Sort By", selection: field) {
                Text("Name").tag(\ItemRow.sortTitle as PartialKeyPath<ItemRow>)
                Text(model.section == .recentlyDeleted ? "Date Deleted" : "Date Added")
                    .tag(\ItemRow.sortDate as PartialKeyPath<ItemRow>)
                Text("Size").tag(\ItemRow.size as PartialKeyPath<ItemRow>)
                Text("Type").tag(\ItemRow.sortKind as PartialKeyPath<ItemRow>)
                Text("Category").tag(\ItemRow.sortCategory as PartialKeyPath<ItemRow>)
                Text("Source").tag(\ItemRow.sortSource as PartialKeyPath<ItemRow>)
            }
            .pickerStyle(.inline)
            Picker("Order", selection: ascending) {
                Text("Ascending").tag(true)
                Text("Descending").tag(false)
            }
            .pickerStyle(.inline)
        } label: {
            Label("Sort By", systemImage: "arrow.up.arrow.down")
        }
        .help(Text("Sort By"))
    }

    private var field: Binding<PartialKeyPath<ItemRow>> {
        Binding {
            model.sortOrder.first?.keyPath ?? \ItemRow.sortDate
        } set: { keyPath in
            let order = model.sortOrder.first?.order ?? .reverse
            model.sortOrder = [Self.comparator(for: keyPath, order: order)]
        }
    }

    private var ascending: Binding<Bool> {
        Binding {
            model.sortOrder.first?.order == .forward
        } set: { isAscending in
            let keyPath = model.sortOrder.first?.keyPath ?? \ItemRow.sortDate
            model.sortOrder = [Self.comparator(for: keyPath, order: isAscending ? .forward : .reverse)]
        }
    }

    private static func comparator(for keyPath: PartialKeyPath<ItemRow>, order: SortOrder) -> KeyPathComparator<
        ItemRow
    > {
        switch keyPath {
        case \ItemRow.sortTitle: KeyPathComparator(\ItemRow.sortTitle, order: order)
        case \ItemRow.size: KeyPathComparator(\ItemRow.size, order: order)
        case \ItemRow.sortKind: KeyPathComparator(\ItemRow.sortKind, order: order)
        case \ItemRow.sortCategory: KeyPathComparator(\ItemRow.sortCategory, order: order)
        case \ItemRow.sortSource: KeyPathComparator(\ItemRow.sortSource, order: order)
        default: KeyPathComparator(\ItemRow.sortDate, order: order)
        }
    }
}

/// 底部的状态栏：条目数、选中的数量；结果比读到的多时可以显示更多。
private struct StatusBar: View {
    let model: ManagementModel

    var body: some View {
        HStack(spacing: 8) {
            Text(status)
            if model.hasMore {
                Button("Show More") { model.showMore() }
                    .buttonStyle(.link)
            }
        }
        .font(.system(size: 11))
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity)
        .padding(.vertical, 5)
        .background(.bar)
    }

    private var status: LocalizedStringKey {
        let total = model.result.totalCount
        if !model.selection.isEmpty {
            return "\(model.selection.count) of \(total) selected"
        }
        if model.hasMore {
            return "Showing \(model.result.rows.count) of \(total) items"
        }
        return "^[\(total) item](inflect: true)"
    }
}

/// 紧凑工具栏用的搜索框：配合 `.unifiedCompact` 的 24 pt 胶囊尺寸，使图标和字号与小尺寸工具栏按钮比例一致。
private struct ToolbarSearchField: View {
    @Binding var text: String
    @FocusState private var isFocused: Bool

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            TextField(text: $text, prompt: Text("Search")) {
                Text("Search")
            }
            .textFieldStyle(.plain)
            .font(.system(size: 11.5))
            .focused($isFocused)
            .onExitCommand {
                if !text.isEmpty {
                    text = ""
                } else {
                    isFocused = false
                }
            }
            if !text.isEmpty {
                Button {
                    text = ""
                    isFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 11))
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Clear"))
            }
        }
        .padding(.horizontal, 9)
        .frame(width: 210, height: 24)
        .contentShape(Capsule())
        .onTapGesture {
            isFocused = true
        }
    }
}

/// 监听管理窗口中的 ⌘F，聚焦工具栏中的搜索输入框。
private struct CommandFHandler: NSViewRepresentable {
    func makeNSView(context: Context) -> HandlerView { HandlerView() }
    func updateNSView(_ view: HandlerView, context: Context) {}

    final class HandlerView: NSView {
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            guard flags == .command, event.charactersIgnoringModifiers?.lowercased() == "f",
                let window, focusToolbarSearchField(in: window)
            else {
                return super.performKeyEquivalent(with: event)
            }
            return true
        }

        private func focusToolbarSearchField(in window: NSWindow) -> Bool {
            guard let toolbar = window.toolbar else { return false }
            for item in toolbar.items {
                guard let view = item.view, let field = firstEditableTextField(in: view) else { continue }
                window.makeFirstResponder(field)
                return true
            }
            return false
        }

        private func firstEditableTextField(in view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.isEditable { return field }
            for subview in view.subviews {
                if let match = firstEditableTextField(in: subview) { return match }
            }
            return nil
        }
    }
}

/// 管理窗口内容区的工具栏。macOS 26 起和搜索框之间留一个固定间隔（`ToolbarSpacer`）；
/// macOS 14、15 没有它，工具栏项按系统默认间距排列（D-107）。工具栏内容里的 `#available` 要 macOS 14.5，
/// 所以在视图层面分开。
private struct ItemBrowserToolbar: ViewModifier {
    @Bindable var model: ManagementModel

    func body(content: Content) -> some View {
        if #available(macOS 26, *), !LegacyUI.isForced {
            content.toolbar {
                actions
                ToolbarSpacer(.fixed)
                ToolbarItem {
                    ToolbarSearchField(text: $model.query)
                }
            }
        } else {
            content.toolbar {
                actions
                ToolbarItem {
                    ToolbarSearchField(text: $model.query)
                }
            }
        }
    }

    @ToolbarContentBuilder private var actions: some ToolbarContent {
        ToolbarItemGroup {
            // ST-27：只在库和集合中新建，新的条目放在这里
            if model.section == .library || model.currentCollection != nil {
                Button {
                    model.perform(.newText(model.currentCollection))
                } label: {
                    Label {
                        Text("New Text")
                    } icon: {
                        // .unifiedCompact 工具栏胶囊高 24 pt，较窄的图标给 16 pt 最小宽度以保持正圆外框。
                        Image(systemName: "square.and.pencil")
                            .frame(minWidth: 16)
                    }
                }
                .controlSize(.small)
                .help(Text("New Text"))
            }
            // U-06：紧凑筛选菜单（类型 / 存储方式 / 分类 / 来源 / 时间）
            ManagementFilterMenu(model: model)
                .controlSize(.small)
        }
        ToolbarItemGroup {
            if model.layout == .grid {
                SortMenu(model: model)
                    .controlSize(.small)
            }
            Picker("View", selection: $model.layout) {
                Label("Grid", systemImage: "square.grid.2x2").tag(ManagementModel.Layout.grid)
                Label("List", systemImage: "list.bullet").tag(ManagementModel.Layout.list)
            }
            .pickerStyle(.segmented)
            .controlSize(.small)
            .help(Text("View"))
            // U-06、D-39：可收起的右侧预览抽屉
            Button {
                model.showsInspector.toggle()
            } label: {
                Label {
                    Text("Preview Pane")
                } icon: {
                    Image(systemName: "sidebar.trailing")
                        .frame(minWidth: 16)
                }
            }
            .controlSize(.small)
            .help(Text(model.showsInspector ? "Hide Preview Pane" : "Show Preview Pane"))
            .accessibilityValue(Text(model.showsInspector ? "Shown" : "Hidden"))
        }
    }
}
