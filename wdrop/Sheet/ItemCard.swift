import AppKit
import Core
import GRDB
import SwiftUI

/// 一张卡片（PRD-01 §5，Q-06 方案 B「实色」）：头部是名称和时间，中间是按类型的预览，底部是补充信息。
struct ItemCard: View {
    /// 头部分两行（D-29），比底部高。
    static let headerHeight: CGFloat = 40
    private static let footerHeight: CGFloat = 30
    private static let cornerRadius: CGFloat = 14
    private static let fill = Color(
        light: .white, dark: NSColor(srgbRed: 44 / 255, green: 44 / 255, blue: 46 / 255, alpha: 1))
    private static let hairline = Color(light: NSColor(white: 0, alpha: 0.08), dark: NSColor(white: 1, alpha: 0.1))
    /// U-03：文件堆背板在深色玻璃上需要更清晰的顶边对比，避免与底部栏融成一片。
    private static let stackBackFill = Color(
        light: NSColor(white: 0.96, alpha: 1),
        dark: NSColor(srgbRed: 58 / 255, green: 58 / 255, blue: 62 / 255, alpha: 1))
    private static let stackBackHairline = Color(
        light: NSColor(white: 0, alpha: 0.14), dark: NSColor(white: 1, alpha: 0.24))

    let item: Item
    let isSelected: Bool
    /// 按住 ⌘ 时前 9 张卡片显示的序号（D-25），其他时候为 nil。
    let number: Int?
    /// U-02、PRD-01 §6.3：多选 ≥ 2 张时显示的 1-based 选择顺序，直观对应按序拼接粘贴（D-35）。
    var selectionOrder: Int? = nil
    let previews: PreviewLoader
    /// SH-20：列表只读取了全文的开头（`ItemRow`）。
    var isTextTruncated = false
    /// D-87：库中的卡片头部显示这个集合的颜色。
    var collection: ItemCollection?

    @State private var isHovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// SH-26：卡片尺寸。
    @Environment(\.cardSize) private var cardSize
    private let shape = RoundedRectangle(cornerRadius: Self.cornerRadius)

    var body: some View {
        VStack(spacing: 0) {
            CardHeader(item: item, number: number, previews: previews, collection: collection, isMasked: isMasked)
                .frame(height: Self.headerHeight)
            Self.hairline.frame(height: 0.5)
            preview
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .clipped()
                // PRD-02 §10：所在的磁盘没有连接时，卡片变灰
                .saturation(item.health == .unavailable ? 0 : 1)
                .opacity(item.health == .unavailable ? 0.45 : 1)
            if showsDedicatedStatusNotice {
                Self.hairline.frame(height: 0.5)
                CardStatusStrip(item: item)
            }
            Self.hairline.frame(height: 0.5)
            CardFooter(
                item: item, isTextTruncated: isTextTruncated, previews: previews,
                showsStatusNotice: !showsDedicatedStatusNotice
            )
            .frame(height: Self.footerHeight)
        }
        .frame(width: cardSize.size.width, height: cardSize.size.height)
        // 底色直接画成圆角，不靠 clipShape 裁：矩形的底色在 Sheet 的玻璃上会从选中卡片的底部两个角露出来
        .background(Self.fill, in: shape)
        .clipShape(shape)
        .overlay { shape.strokeBorder(Self.hairline, lineWidth: 0.5) }
        // U-03、PRD-01 §5：文件堆在主体后呈现两层微错位背板，一眼区分单文件与可展开的堆。
        .background {
            if item.isStack {
                ZStack {
                    shape
                        .fill(Self.stackBackFill)
                        .overlay { shape.strokeBorder(Self.stackBackHairline, lineWidth: 0.75) }
                        .scaleEffect(x: 0.90, y: 0.97)
                        .offset(y: -8)
                        .opacity(0.75)
                    shape
                        .fill(Self.stackBackFill)
                        .overlay { shape.strokeBorder(Self.stackBackHairline, lineWidth: 0.75) }
                        .scaleEffect(x: 0.95, y: 0.985)
                        .offset(y: -4)
                        .opacity(0.92)
                }
                .accessibilityHidden(true)
            }
        }
        // PRD-01 §8：悬停时只加深阴影，不上浮；选中时上浮，选中框轻微弹入
        .shadow(color: .black.opacity(isHovering ? 0.12 : 0.06), radius: isHovering ? 12 : 5, y: isHovering ? 6 : 2)
        .overlay {
            if isSelected {
                RoundedRectangle(cornerRadius: Self.cornerRadius + 3)
                    .strokeBorder(Color.accentColor, lineWidth: 2.5)
                    .padding(-3)
                    .transition(reduceMotion ? .opacity : .scale(scale: 1.05).combined(with: .opacity))
            }
        }
        // U-02：多选时左上角展示 1-based 选择顺序角标。
        .overlay(alignment: .topLeading) {
            if let selectionOrder {
                Text(selectionOrder, format: .number)
                    .font(.system(size: 11, weight: .bold).monospacedDigit())
                    .foregroundStyle(.white)
                    .frame(minWidth: 20, minHeight: 20)
                    .padding(.horizontal, selectionOrder >= 10 ? 4 : 0)
                    .background(Color.accentColor, in: Capsule())
                    .overlay {
                        Capsule().strokeBorder(Self.fill, lineWidth: 1.5)
                    }
                    .shadow(color: .black.opacity(0.22), radius: 3, y: 1)
                    .offset(x: -7, y: -7)
                    .transition(reduceMotion ? .opacity : .scale(scale: 0.6).combined(with: .opacity))
                    .accessibilityLabel(Text("Selected #\(selectionOrder)"))
            }
        }
        .offset(y: isSelected && !reduceMotion ? -2 : 0)
        .contentShape(shape)
        .onHover { isHovering = $0 }
        .onDisappear { isHovering = false }
        .animation(.easeOut(duration: 0.15), value: isHovering)
        .animation(.spring(duration: 0.24, bounce: 0.35), value: isSelected)
        .animation(.spring(duration: 0.22, bounce: 0.3), value: selectionOrder)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .animation(.easeOut(duration: 0.15), value: isMasked)
        // PRD-02 §10：卡片显示时检查引用的原文件
        .task(id: item.id) {
            await previews.checkHealthIfNeeded(of: item)
        }
    }
}

extension ItemCard {
    /// CB-15：敏感内容打码，鼠标悬停或选中时才显示。
    private var isMasked: Bool {
        item.isSensitive && !isHovering && !isSelected
    }

    /// SH-23、CB-06：只要存在完整性或健康提示（不论是否已分类），都用可换行的独立状态条展示，
    /// 确保 164 pt 小卡片上断盘名称、完整性提示与分类标签均完整可见。
    private var showsDedicatedStatusNotice: Bool {
        item.health == .missing || item.health == .unavailable || item.isPreviewOnly
    }

    @ViewBuilder private var preview: some View {
        if isMasked {
            SensitivePreview()
        } else {
            ItemPreview(item: item, previews: previews, isTextTruncated: isTextTruncated, isHovering: isHovering)
        }
    }
}

/// CB-15：打码后的预览，不显示任何内容。
private struct SensitivePreview: View {
    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: "eye.slash")
                .font(.system(size: 22))
                .foregroundStyle(.secondary)
            Text(verbatim: "••••••••••••")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(.tertiary)
            Text("Sensitive content")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("Sensitive content"))
    }
}

// MARK: - 头部（SH-21、SH-22）

/// D-29：左边两行，名称一行、时间一行，名称长短不同时时间不会跟着左右移动，长名称也不会挤掉时间。
/// 右边是放大的 App 图标，被头部的边缘裁掉一部分；没有来源 App 或找不到它的图标时不显示。
/// D-87：库中的条目不再按来源 App 显示：没有图标和 App 的底色，属于集合时整条头部是集合的色块。
private struct CardHeader: View {
    private static let iconSize: CGFloat = 60
    /// 图标露出来的宽度，其余部分在头部右边之外。
    private static let iconVisibleWidth: CGFloat = 42

    let item: Item
    let number: Int?
    let previews: PreviewLoader
    let collection: ItemCollection?
    /// CB-15：内容打码时，头部名称统一打码，包括来源 App 和用户起的名称。
    let isMasked: Bool
    @Environment(\.colorScheme) private var colorScheme

    private var relativeTimeRefreshInterval: TimeInterval {
        let age = abs(Date.now.timeIntervalSince(item.createdAt))
        if age < 3_600 { return 30 }
        if age < 86_400 { return 300 }
        return 3_600
    }

    var body: some View {
        HStack(spacing: 6) {
            VStack(alignment: .leading, spacing: 1) {
                nameText
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.primary)
                TimelineView(.periodic(from: .now, by: relativeTimeRefreshInterval)) { _ in
                    Text(item.createdAt, format: .relative(presentation: .named))
                        .font(.system(size: 10.5))
                        .foregroundStyle(timeStyle)
                }
            }
            .lineLimit(1)
            .truncationMode(.tail)
            Spacer(minLength: 0)
            HStack(spacing: 5) {
                if let number {
                    Text("⌘\(number)")
                        .font(.system(size: 10.5, weight: .bold).monospacedDigit())
                        .foregroundStyle(collection == nil ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.primary))
                }
                // CB-15：敏感内容，打开后也标出来
                if item.isSensitive {
                    Image(systemName: "lock.fill")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.tertiary)
                        .help(Text("Sensitive content"))
                        .accessibilityLabel(Text("Sensitive content"))
                }
                // PRD-02 §10：原文件已被删除
                if item.health == .missing {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(collection == nil ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
                        .help(Text("The original file was deleted"))
                }
                // U-03、ST-23：「最近删除」条目均来自库（无来源 App 图标），在头部右侧展示剩余天数，保留底部完整分类与元信息。
                if let deletedAt = item.deletedAt {
                    RecentlyDeletedBadge(deletedAt: deletedAt, onColoredSurface: collection != nil)
                }
                // SH-22、U-03：存储方式角标只显示在文件类条目上；剪切为唯一一份，强化辨识度。
                if item.isFile {
                    StorageBadge(storage: item.storage, onColoredSurface: collection != nil)
                }
            }
            .fixedSize()
        }
        .padding(.leading, 11)
        .padding(.trailing, hasIcon ? Self.iconVisibleWidth + 4 : 11)
        // 色块在浅色和深色模式下一样，上面的文字和角标都用浅色
        .environment(\.colorScheme, collection == nil ? colorScheme : .dark)
        // 撑满整条头部，底色才能铺满，不只是文字那一行的高度
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(alignment: .trailing) {
            ZStack(alignment: .trailing) {
                if let collection {
                    collection.color.color
                } else if let tint {
                    Color(nsColor: tint).opacity(colorScheme == .dark ? 0.26 : 0.13)
                }
                if hasIcon {
                    icon
                        .frame(width: Self.iconSize, height: Self.iconSize)
                        .offset(x: Self.iconSize - Self.iconVisibleWidth, y: 6)
                        .accessibilityHidden(true)
                }
            }
        }
        // 放大的图标不能伸到预览区里
        .clipped()
        .help(collection.map { Text(verbatim: $0.name) } ?? Text(verbatim: ""))
    }

    /// 深色模式下色块上的次要文字不够清楚，用固定的半透明白色。
    private var timeStyle: AnyShapeStyle {
        collection == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.white.opacity(0.85))
    }

    /// D-87：库中的条目不显示来源 App 的图标和底色。
    private var sourceBundleID: String? {
        guard item.zone != .library, let source = item.sourceApp, source != Item.otherDeviceSource,
            !source.hasPrefix(Item.agentSourcePrefix)
        else { return nil }
        return source
    }

    private var tint: NSColor? {
        sourceBundleID.flatMap(previews.tint(for:))
    }

    private var appIcon: NSImage? {
        sourceBundleID.flatMap(previews.appIcon(for:))
    }

    private var hasIcon: Bool {
        appIcon != nil || (item.zone != .library && item.sourceApp == Item.otherDeviceSource)
    }

    @ViewBuilder private var icon: some View {
        if let appIcon {
            Image(nsImage: appIcon).resizable()
        } else {
            Image(systemName: "iphone")
                .font(.system(size: 34))
                // 放在头部的背景里时，分层渲染的符号在浅色模式下画成了白色，看不见
                .symbolRenderingMode(.monochrome)
                .foregroundStyle(Color(nsColor: .tertiaryLabelColor))
        }
    }

    /// ST-25：重命名后显示用户起的名称，否则显示来源 App。在 wdrop 中写的文字（ST-27）没有来源 App，显示标题。
    /// SE-02、SE-06：名称和来源 App 都参与搜索，匹配时高亮；「其他设备」「未知 App」不是搜到的。
    @ViewBuilder private var nameText: some View {
        if isMasked {
            Text(verbatim: "••••••••")
                .accessibilityLabel(Text("Sensitive content"))
        } else if item.isRenamed {
            HighlightedText(item.title)
        } else if item.sourceApp == Item.otherDeviceSource {
            Text("Other Device")
        } else if let name = item.sourceAppName {
            HighlightedText(name)
        } else if item.zone == .library {
            HighlightedText(item.displayTitle)
        } else {
            Text("Unknown App")
        }
    }
}

// MARK: - 底部

private struct CardStatusStrip: View {
    let item: Item

    var body: some View {
        HStack(alignment: .top, spacing: 4) {
            Image(systemName: item.health == .missing ? "exclamationmark.triangle.fill" : "exclamationmark.circle.fill")
                .font(.system(size: 9.5, weight: .semibold))
                .padding(.top, 1.5)
            statusContent
            Spacer(minLength: 0)
        }
        .foregroundStyle(item.health == .missing ? Color.red : Color.orange)
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
        .background((item.health == .missing ? Color.red : Color.orange).opacity(0.08))
        .help(fullHelpText)
    }

    /// 断盘状态与卷名分行展示：状态文案固定单行完整可见，卷名按实际像素宽度中间省略，不受中英文或 emoji 宽度影响。
    @ViewBuilder private var statusContent: some View {
        if item.health == .unavailable {
            VStack(alignment: .leading, spacing: 1) {
                Text("Disk isn't connected")
                    .font(.system(size: 10.5, weight: .semibold))
                    .lineLimit(1)
                Text(verbatim: CardFooter.diskName(of: item))
                    .font(.system(size: 10))
                    .foregroundStyle(.orange.opacity(0.85))
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        } else {
            Group {
                if item.health == .missing {
                    Text("Original file deleted")
                } else {
                    Text("Too large, preview only")
                }
            }
            .font(.system(size: 10.5, weight: .medium))
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var fullHelpText: Text {
        if item.health == .missing {
            Text("Original file deleted")
        } else if item.health == .unavailable {
            Text("“\(CardFooter.diskName(of: item))” isn't connected")
        } else {
            Text("Too large, preview only")
        }
    }
}

private struct CardFooter: View {
    let item: Item
    let isTextTruncated: Bool
    let previews: PreviewLoader
    var showsStatusNotice = true
    @State private var fileSize: Int64?
    @State private var pixelSize: CGSize?

    var body: some View {
        Group {
            // SH-23：有分类时优先保证分类完整可见，窄卡上空间不足时由字数等次要元信息让位。
            if let category = item.category {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) {
                        CategoryChip(key: category)
                            .fixedSize()
                        Spacer(minLength: 0)
                        meta
                            .foregroundStyle(foregroundStyle)
                            .fixedSize()
                    }
                    HStack(spacing: 0) {
                        CategoryChip(key: category)
                        Spacer(minLength: 0)
                    }
                }
                .transition(.opacity)
            } else {
                HStack(spacing: 6) {
                    Spacer(minLength: 0)
                    meta
                        .foregroundStyle(foregroundStyle)
                        .layoutPriority(1)
                }
            }
        }
        .animation(.easeOut(duration: 0.3), value: item.category)
        .font(.system(size: 11).monospacedDigit())
        .lineLimit(1)
        .padding(.horizontal, 10)
        .task(id: item.id) {
            switch item.kind {
            case _ where item.isFile: fileSize = await previews.fileSize(of: item)
            case .image: pixelSize = await previews.image(for: item)?.pixelSize
            default: break
            }
        }
    }

    private var foregroundStyle: AnyShapeStyle {
        guard showsStatusNotice else { return AnyShapeStyle(.tertiary) }
        switch item.health {
        case .missing: return AnyShapeStyle(.red)
        case .unavailable: return AnyShapeStyle(.orange)
        default: return item.isPreviewOnly ? AnyShapeStyle(.orange) : AnyShapeStyle(.tertiary)
        }
    }

    @ViewBuilder private var meta: some View {
        if showsStatusNotice, item.health == .missing {
            Text("Original file deleted")
        } else if showsStatusNotice, item.health == .unavailable {
            // PRD-02 §10：显示所在的磁盘
            Text("“\(Self.diskName(of: item))” isn't connected")
        } else if showsStatusNotice, item.isPreviewOnly {
            // CB-06
            Text("Too large, preview only")
        } else if item.isFile {
            if item.kind != .folder, let fileSize {
                Text(fileSize.formatted(.byteCount(style: .file)))
            }
        } else {
            switch item.kind {
            case .text:
                if isTextTruncated {
                    FullTextCharacterCount(item: item, database: previews.database)
                        .id(item.id)
                } else {
                    Text("\(item.searchText.count) characters")
                }
            case .richText: Text("Rich Text")
            case .link: Text("Link")
            case .color: Text(verbatim: "HEX")
            case .image:
                if let pixelSize {
                    Text(verbatim: "\(Int(pixelSize.width)) × \(Int(pixelSize.height))")
                }
            default: EmptyView()
            }
        }
    }
}

/// D-88：长文本只在卡片出现时补读字数，按 Swift 字符计数，组合 emoji 算一个字。
private struct FullTextCharacterCount: View {
    let item: Item
    let database: AppDatabase
    @State private var count: Int?

    var body: some View {
        HStack(spacing: 0) {
            if let count { Text("\(count) characters") }
        }
        .task(id: item.contentHash) {
            count = nil
            do {
                for try await count in database.observeSearchTextCharacterCount(of: item) {
                    try Task.checkCancellation()
                    self.count = count
                }
            } catch {
                // 条目可能已删除；没有结果时不显示字数。
            }
        }
    }
}

extension CardFooter {
    /// `/Volumes/名称/…` 中的磁盘名称。
    fileprivate static func diskName(of item: Item) -> String {
        let components = URL(filePath: item.lastKnownPath ?? "/").pathComponents
        return components.count >= 3 && components[1] == "Volumes" ? components[2] : "?"
    }
}

/// 卡片底部的分类标签（SH-23）。按分类名搜到时高亮（SE-02、SE-06）。
private struct CategoryChip: View {
    let key: String

    var body: some View {
        Label {
            HighlightedText(String(localized: CategoryName.title(for: key)))
        } icon: {
            Image(systemName: "tag")
                .font(.system(size: 9, weight: .semibold))
        }
        .labelStyle(.titleAndIcon)
        .font(.system(size: 10.5, weight: .medium))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 7)
        .frame(height: 18)
        .background(Color.secondary.opacity(0.12), in: Capsule())
    }
}

/// U-03、ST-23：「最近删除」卡片的剩余保留天数标签；不足 3 天时用橙色提醒。
private struct RecentlyDeletedBadge: View {
    let deletedAt: Date
    var onColoredSurface = false
    @AppStorage(Preferences.Key.recentlyDeletedDays) private var recentlyDeletedDays = 30

    var body: some View {
        TimelineView(.periodic(from: .now, by: 3_600)) { context in
            let expiresAt = deletedAt.addingTimeInterval(TimeInterval(max(1, recentlyDeletedDays)) * 86_400)
            let remaining = expiresAt.timeIntervalSince(context.date)
            let days = max(0, Int(ceil(remaining / 86_400)))
            let isUrgent = days <= 3
            Group {
                if days <= 0 {
                    Text("Expires soon")
                } else {
                    Text("^[\(days) day](inflect: true) left")
                }
            }
            .font(.system(size: 10.5, weight: .medium).monospacedDigit())
            .foregroundStyle(
                onColoredSurface
                    ? AnyShapeStyle(.white)
                    : (isUrgent ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
            )
            .padding(.horizontal, 7)
            .frame(height: 18)
            .background(
                onColoredSurface
                    ? Color.white.opacity(isUrgent ? 0.28 : 0.18)
                    : (isUrgent ? Color.orange.opacity(0.16) : Color.secondary.opacity(0.12)),
                in: Capsule()
            )
        }
    }
}

/// 存储方式角标（SH-22、U-03）：引用、副本、剪切。
struct StorageBadge: View {
    let storage: StorageMode
    var onColoredSurface = false

    var body: some View {
        if storage == .moved {
            Image(systemName: Self.systemImage(for: storage))
                .font(.system(size: 9.5, weight: .bold))
                .foregroundStyle(onColoredSurface ? AnyShapeStyle(.white) : AnyShapeStyle(.orange))
                .padding(.horizontal, 4)
                .frame(height: 16)
                .background(
                    onColoredSurface ? Color.white.opacity(0.22) : Color.orange.opacity(0.18),
                    in: RoundedRectangle(cornerRadius: 4, style: .continuous)
                )
                .help(Self.title(for: storage))
                .accessibilityLabel(Self.title(for: storage))
        } else {
            Image(systemName: Self.systemImage(for: storage))
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(onColoredSurface ? AnyShapeStyle(.white.opacity(0.85)) : AnyShapeStyle(.secondary))
                .help(Self.title(for: storage))
                .accessibilityLabel(Self.title(for: storage))
        }
    }

    static func systemImage(for storage: StorageMode) -> String {
        switch storage {
        case .reference: "arrow.turn.up.right"
        case .copy: "doc.on.doc"
        case .moved: "scissors"
        }
    }

    /// 存储方式的名称。用单独的键：「Copy」作为操作时是「复制」，作为存储方式时是「副本」。
    static func title(for storage: StorageMode) -> Text {
        switch storage {
        case .reference: Text(LocalizedStringResource("storage.reference", defaultValue: "Reference"))
        case .copy: Text(LocalizedStringResource("storage.copy", defaultValue: "Copy"))
        case .moved: Text(LocalizedStringResource("storage.cut", defaultValue: "Cut"))
        }
    }
}
