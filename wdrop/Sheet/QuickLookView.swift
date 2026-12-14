import AppKit
import Capture
import Core
import GRDB
import Quartz
import Storage
import SwiftUI

/// SH-12：沿用原预览的配色、字体和按钮；标题、来源与系统窗口按钮融为一行。
struct QuickLookView: View {
    static let size = CGSize(width: 680, height: 470)
    /// SH-12：给顶部信息、打开操作和底部胶囊留出完整空间，窗口通过 hosting 的 minSize 使用此下限。
    static let minimumSize = CGSize(width: 560, height: 320)
    /// 快速查看中最多显示的字数，更长的文字只显示开头，避免为很长的文字排版。
    static let textLimit = 20_000

    let state: QuickLookController.State
    let previews: PreviewLoader
    let onOpen: (Item) -> Void

    var body: some View {
        let content = ZStack {
            if state.isPresented, let item = state.item {
                QuickLookContent(item: item, previews: previews)
                    // SH-12：切换条目重置缩放、滚动和异步加载状态。
                    .id(item.id)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    // SH-12、U-05：图片与色块延伸到透明标题区，系统工具栏以悬浮玻璃显示，不裁出整条顶栏。
                    .ignoresSafeArea(.container, edges: item.usesImagePreview || item.kind == .color ? .top : [])
            }
        }
        .frame(
            minWidth: Self.minimumSize.width, maxWidth: .infinity,
            minHeight: Self.minimumSize.height, maxHeight: .infinity
        )
        .background(Color(nsColor: .windowBackgroundColor))
        if #available(macOS 26, *), !LegacyUI.isForced {
            content
                .toolbar {
                    if state.isPresented, let item = state.item {
                        ToolbarItem(placement: .principal) {
                            QuickLookHeading(item: item, previews: previews, state: state)
                        }
                        .sharedBackgroundVisibility(.hidden)
                        if item.isFile || item.kind == .link {
                            ToolbarItem(placement: .primaryAction) {
                                QuickLookOpenButton { onOpen(item) }
                            }
                            .sharedBackgroundVisibility(.hidden)
                        }
                    }
                }
                .toolbar(removing: .title)
                .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
                .accessibilityElement(children: .contain)
                .accessibilityLabel(Text("View Item"))
        } else {
            // D-107：macOS 14、15 没有工具栏项的共享背景；窗口标题已由 QuickLookController 隐藏。
            content
                .toolbar {
                    if state.isPresented, let item = state.item {
                        ToolbarItem(placement: .principal) {
                            QuickLookHeading(item: item, previews: previews, state: state)
                        }
                        if item.isFile || item.kind == .link {
                            ToolbarItem(placement: .primaryAction) {
                                QuickLookOpenButton { onOpen(item) }
                            }
                        }
                    }
                }
                .toolbarBackground(.hidden, for: .windowToolbar)
                .accessibilityElement(children: .contain)
                .accessibilityLabel(Text("View Item"))
        }
    }
}

// MARK: - 顶部

private struct QuickLookHeading: View {
    let item: Item
    let previews: PreviewLoader
    let state: QuickLookController.State
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        HStack(spacing: 10) {
            if item.sourceApp?.hasPrefix(Item.agentSourcePrefix) != true {
                appIcon.frame(width: 16, height: 16)
            }
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
            Text("\(appName) · \(item.createdAt, format: .relative(presentation: .named))")
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .frame(maxWidth: 400)
        .padding(.horizontal, 8)
        .padding(.vertical, 10)
        .background {
            QuickLookGlassSurface()
                .opacity(state.isTitlebarHovered ? 0 : 1)
                .animation(reduceMotion ? nil : .easeInOut(duration: 0.18), value: state.isTitlebarHovered)
        }
        .windowDraggable(over: Capsule())
    }

    private var title: String {
        switch item.kind {
        case .link: URLComponents(string: item.searchText)?.host ?? item.title
        case .image where !item.isFile: String(localized: "Image")
        default: item.title
        }
    }

    private var appName: String {
        if item.sourceApp == Item.otherDeviceSource {
            return String(localized: "Other Device")
        }
        return item.sourceAppName ?? String(localized: "Unknown App")
    }

    @ViewBuilder private var appIcon: some View {
        if let bundleID = item.sourceApp, bundleID != Item.otherDeviceSource,
            let icon = previews.appIcon(for: bundleID)
        {
            Image(nsImage: icon).resizable()
        } else {
            Image(systemName: item.sourceApp == Item.otherDeviceSource ? "iphone" : "app.dashed")
                .font(.system(size: 12))
        }
    }
}

/// SH-12：「用默认 App 打开」和标题胶囊一样隐藏工具栏的共享背景，只画一层原生玻璃；
/// 工具栏的共享玻璃里再套系统按钮的边框，会出现内外两圈轮廓。高度和字号与标题胶囊一致。
private struct QuickLookOpenButton: View {
    let action: () -> Void

    var body: some View {
        let button = Button(action: action) {
            Text("Open with Default App")
                .font(.system(size: 13, weight: .medium))
                .lineLimit(1)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .contentShape(.capsule)
        }
        if #available(macOS 26, *), !LegacyUI.isForced {
            button
                .buttonStyle(.borderless)
                .foregroundStyle(.primary)
                .glassEffect(.regular.interactive(), in: .capsule)
                .fixedSize()
        } else {
            // D-107：材质胶囊，悬停和按下时叠一层高亮。
            button
                .buttonStyle(LegacyGlassButtonStyle())
                .foregroundStyle(.primary)
                .fixedSize()
        }
    }
}

// MARK: - 内容

private struct QuickLookContent: View {
    let item: Item
    let previews: PreviewLoader

    var body: some View {
        if item.usesImagePreview {
            ImageQuickLook(item: item, previews: previews)
        } else if item.isFile {
            FileQuickLook(item: item, previews: previews)
        } else {
            switch item.kind {
            case .text, .richText: TextQuickLook(item: item, previews: previews)
            case .link: LinkOrMultiTextQuickLook(item: item, previews: previews)
            // ST-25：重命名只改显示名，不能改变色块及 HEX / RGB 值。
            case .color: ColorQuickLook(hex: item.searchText)
            default: TextQuickLook(item: item, previews: previews)
            }
        }
    }
}

/// 长文本的大预览（CB-27）：富文本按原格式显示（D-105）；代码用等宽字体并着色。
private struct TextQuickLook: View {
    static let fontSize: CGFloat = 15
    /// 代码的字号小一些，一行能放下更多的字。
    static let codeFontSize: CGFloat = 13

    let item: Item
    let previews: PreviewLoader

    /// ST-26、CB-27：修改和撤销保留条目 ID，但正文和格式变了也必须重新加载。
    private struct Source: Equatable {
        let id: Item.ID
        let contentHash: String?
        let kind: ItemKind
        let category: String?
        let text: String

        init(_ item: Item) {
            id = item.id
            contentHash = item.contentHash
            kind = item.kind
            category = item.category
            text = item.searchText
        }
    }

    private enum Content {
        /// 判断是不是代码、排版富文本通常只要十几毫秒，期间不显示，避免先出现普通字体再换成其他样式。
        case loading
        case text(AttributedString)
        case code(AttributedString)
        /// D-105：富文本的原格式，用 TextKit 显示。
        case document(NSAttributedString)
    }
    @State private var content = Content.loading
    @State private var loadedCharacterCount: Int?
    @State private var copiedFullText = false

    private var totalCharacterCount: Int { loadedCharacterCount ?? item.searchText.count }
    private var isTruncated: Bool { totalCharacterCount > QuickLookView.textLimit }

    /// 底部胶囊的高度和离窗口底边的距离，和图片的缩放栏相同（SH-12）。
    private static let controlsHeight: CGFloat = 48
    private static let controlsBottom: CGFloat = 20
    /// 正文滚到最后时停在胶囊上面。
    private static let controlsClearance = controlsHeight + controlsBottom

    var body: some View {
        Group {
            if case .document(let document) = content {
                RichTextView(text: document, bottomInset: Self.controlsClearance)
            } else {
                textBody
            }
        }
        // U-05、SH-12：字数和复制放在底部悬浮的玻璃胶囊中，和图片的缩放栏一致，不再占一整条底栏；正文从胶囊下面滚过。
        // 超长文本明确提示截断，复制完整全文（读取原始纯文本而非 searchText）。
        .overlay(alignment: .bottom) {
            ZStack(alignment: .bottom) {
                // 正文到底部渐渐淡出，胶囊后面不透出文字，字数和按钮看得清。
                LinearGradient(
                    stops: [
                        .init(color: Self.background.opacity(0), location: 0),
                        .init(color: Self.background.opacity(0.9), location: 0.55),
                        .init(color: Self.background, location: 1),
                    ], startPoint: .top, endPoint: .bottom
                )
                .frame(height: Self.controlsClearance + 16)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
                controls.padding(.bottom, Self.controlsBottom)
            }
        }
        .task(id: Source(item)) { await load() }
    }

    /// 和查看窗口的底色相同。
    private static let background = Color(nsColor: .windowBackgroundColor)

    private var textBody: some View {
        ScrollView {
            Group {
                switch content {
                case .loading, .document:
                    Color.clear
                case .text(let text):
                    Text(text)
                        .font(.system(size: Self.fontSize))
                        .lineSpacing(7)
                case .code(let code):
                    Text(code)
                        .font(.system(size: Self.codeFontSize, design: .monospaced))
                        .lineSpacing(4)
                }
            }
            // CB-27：使用系统文字选择，普通文本、富文本和代码都能选中并复制。
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 28)
            .padding(.vertical, 24)
        }
        .contentMargins(.bottom, Self.controlsClearance, for: .scrollContent)
    }

    private var controls: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                if isTruncated {
                    Image(systemName: "text.badge.minus")
                        .foregroundStyle(.orange)
                    Text(
                        "Showing first \(QuickLookView.textLimit.formatted()) of \(totalCharacterCount.formatted()) characters"
                    )
                    .foregroundStyle(.secondary)
                } else {
                    Text("\(totalCharacterCount.formatted()) characters")
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.leading, 8)
            Divider()
                .frame(height: 18)
            Button {
                let fullText = previews.plainTextSync(for: item)
                PasteboardWriter.writeString(
                    fullText, to: .general, sourceBundleID: AppInfo.bundleIdentifier)
                copiedFullText = true
                Task {
                    try? await Task.sleep(for: .seconds(1.5))
                    copiedFullText = false
                }
            } label: {
                CopyFeedbackLabel(title: isTruncated ? "Copy Full Text" : "Copy", isCopied: copiedFullText)
                    .padding(.horizontal, 8)
                    .frame(minHeight: 32)
                    .contentShape(.capsule)
            }
        }
        .font(.system(size: 12, weight: .medium).monospacedDigit())
        .foregroundStyle(.primary)
        .buttonStyle(.borderless)
        .controlSize(.regular)
        .padding(.horizontal, 12)
        .frame(height: Self.controlsHeight)
        .background { QuickLookGlassSurface() }
        .fixedSize()
    }

    private func load() async {
        copiedFullText = false
        loadedCharacterCount = nil
        content = .loading
        let fullText = await previews.plainText(for: item)
        guard !Task.isCancelled else { return }
        loadedCharacterCount = fullText.count
        // 从编辑器复制的代码常是富文本，同样按纯文本着色：编辑器的配色跟随它自己的主题，原样显示不一定看得清
        let code = await previews.code(for: item, text: fullText, limit: QuickLookView.textLimit)
        guard !Task.isCancelled else { return }
        if let code {
            content = .code(code)
            return
        }
        if item.kind == .richText,
            let document = await previews.richDocument(for: item, limit: QuickLookView.textLimit)
        {
            guard !Task.isCancelled else { return }
            content = .document(document)
            return
        }
        guard !Task.isCancelled else { return }
        content = .text(AttributedString(String(fullText.prefix(QuickLookView.textLimit))))
    }
}

/// 复制按钮的文字：复制后短暂显示「已复制」和对勾。两种状态叠在一起占位，按钮和所在的栏不随状态改变大小。
struct CopyFeedbackLabel: View {
    let title: LocalizedStringKey
    let isCopied: Bool

    var body: some View {
        ZStack {
            row(Text(title), symbol: "doc.on.doc")
                .opacity(isCopied ? 0 : 1)
                .accessibilityHidden(isCopied)
            row(Text("Copied"), symbol: "checkmark", tint: .green)
                .opacity(isCopied ? 1 : 0)
                .accessibilityHidden(!isCopied)
        }
        .animation(.easeOut(duration: 0.15), value: isCopied)
    }

    private func row(_ text: Text, symbol: String, tint: Color? = nil) -> some View {
        HStack(spacing: 5) {
            Image(systemName: symbol)
                .foregroundStyle(tint.map(AnyShapeStyle.init) ?? AnyShapeStyle(.primary))
            text
        }
    }
}

/// U-05：异步只读元数据判断链接是否附带其他文字段；多段文字走合并全文预览，单链接（含附带图片）走网页卡片。
private struct LinkOrMultiTextQuickLook: View {
    let item: Item
    let previews: PreviewLoader

    private struct Source: Equatable {
        let id: Item.ID
        let contentHash: String?
    }

    private enum Mode {
        case checking
        case link
        case multiText
    }

    @State private var mode = Mode.checking

    var body: some View {
        Group {
            switch mode {
            case .checking: Color.clear
            case .link: LinkQuickLook(item: item, previews: previews)
            case .multiText: TextQuickLook(item: item, previews: previews)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: Source(id: item.id, contentHash: item.contentHash)) {
            let isMulti = await previews.hasMultipleTextSegments(for: item)
            guard !Task.isCancelled else { return }
            mode = isMulti ? .multiText : .link
        }
    }
}

/// U-05：复用已获取的网页标题与站点图标，支持选中局部 URL 或一键复制链接。
private struct LinkQuickLook: View {
    let item: Item
    let previews: PreviewLoader
    @State private var icon: NSImage?
    @State private var copied = false

    private var url: String { item.searchText }

    private var host: String {
        let host = URLComponents(string: url)?.host ?? url
        return host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
    }

    private var pageTitle: String? {
        item.title.isEmpty || url.hasPrefix(item.title) ? nil : item.title
    }

    private struct IconSource: Equatable {
        let id: Item.ID
        let url: String
        let contentHash: String?
        let fetchedAt: Date?
    }

    private var iconSource: IconSource {
        IconSource(id: item.id, url: url, contentHash: item.contentHash, fetchedAt: item.linkFetchedAt)
    }

    var body: some View {
        VStack(spacing: 16) {
            siteBadge
            VStack(spacing: 6) {
                Text(verbatim: pageTitle ?? host)
                    .font(.system(size: 18, weight: .bold))
                    .multilineTextAlignment(.center)
                    .lineLimit(3)
                if pageTitle != nil {
                    Text(verbatim: host)
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                }
            }
            Text(verbatim: url)
                .font(.system(size: 12.5, design: .monospaced))
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
                .multilineTextAlignment(.center)
                .lineLimit(6)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(maxWidth: 520)
                .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            Button {
                PasteboardWriter.writeString(url, to: .general, sourceBundleID: AppInfo.bundleIdentifier)
                copied = true
                Task {
                    try? await Task.sleep(for: .seconds(1.5))
                    copied = false
                }
            } label: {
                CopyFeedbackLabel(title: "Copy Link", isCopied: copied)
            }
            .buttonStyle(.bordered)
            .controlSize(.regular)
        }
        .padding(28)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: iconSource) {
            copied = false
            icon = URLComponents(string: url)?.host.flatMap { previews.siteIcon(for: $0.lowercased()) }
        }
    }

    @ViewBuilder private var siteBadge: some View {
        if let icon {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .frame(width: 56, height: 56)
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                .shadow(color: .black.opacity(0.14), radius: 6, y: 2)
        } else {
            Image(systemName: "link")
                .font(.system(size: 24, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 56, height: 56)
                .background(Color.accentColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
    }
}

/// U-05：整块色块 + WCAG 文字对比度徽章，底部提供一键复制的 HEX / RGB / HSL 色值芯片。
private struct ColorQuickLook: View {
    let hex: String
    @State private var copiedFormat: String?

    var body: some View {
        let info = ColorInfo(hex: hex) ?? ColorInfo(hex: "#000000")!
        let swatch = Color(
            red: Double(info.red) / 255, green: Double(info.green) / 255, blue: Double(info.blue) / 255)
        let contrastText = String(format: "%.1f:1", info.bestContrastRatio)

        VStack(spacing: 0) {
            swatch
                .overlay(alignment: .bottomLeading) {
                    Text(verbatim: info.hexString)
                        .font(.system(size: 24, weight: .bold, design: .monospaced))
                        .foregroundStyle(info.prefersWhiteText ? Color.white : Color.black.opacity(0.82))
                        .padding(20)
                }
                .overlay(alignment: .bottomTrailing) {
                    HStack(spacing: 5) {
                        Text(info.prefersWhiteText ? "White text" : "Black text")
                        Text(verbatim: contrastText)
                        if let grade = info.wcagGrade {
                            Text(verbatim: "· \(grade)")
                                .fontWeight(.bold)
                        }
                    }
                    .font(.system(size: 11.5, weight: .medium).monospacedDigit())
                    .foregroundStyle(info.prefersWhiteText ? Color.white : Color.black.opacity(0.85))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(
                        info.prefersWhiteText ? Color.black.opacity(0.28) : Color.white.opacity(0.55),
                        in: Capsule()
                    )
                    .padding(18)
                }

            HStack(spacing: 10) {
                formatButton(label: "HEX", value: info.hexString)
                formatButton(label: "RGB", value: info.rgbString)
                formatButton(label: "HSL", value: info.hslString)
            }
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity)
            .frame(height: 60)
            .background(.bar)
            .overlay(alignment: .top) { Divider() }
        }
    }

    private func formatButton(label: String, value: String) -> some View {
        let isCopied = copiedFormat == label
        return Button {
            PasteboardWriter.writeString(value, to: .general, sourceBundleID: AppInfo.bundleIdentifier)
            copiedFormat = label
            Task {
                try? await Task.sleep(for: .seconds(1.4))
                if copiedFormat == label { copiedFormat = nil }
            }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: isCopied ? "checkmark" : "doc.on.doc")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(isCopied ? .green : .secondary)
                Text(verbatim: isCopied ? String(localized: "Copied") : value)
                    .font(.system(size: 12.5, weight: .medium, design: .monospaced))
            }
            .padding(.horizontal, 11)
            .padding(.vertical, 6)
            .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
        .help(Text("Copy \(label)"))
    }
}

private struct ImageQuickLook: View {
    /// SH-12：允许长图保留更多细节；解码器同时按像素面积限制内存。
    static let pixelSize = 4_096

    let item: Item
    let previews: PreviewLoader
    @State private var image: PreviewLoader.Image?
    @State private var isLoading = true

    private struct Source: Equatable {
        let id: Item.ID
        let hash: String?
        let blob: String?
        let path: String?
        let bookmark: Data?

        init(_ item: Item) {
            id = item.id
            hash = item.contentHash
            blob = item.blobHash
            path = item.lastKnownPath
            bookmark = item.bookmark
        }
    }

    var body: some View {
        ZStack {
            if let image {
                ZoomableImageView(image: image, item: item, previews: previews, maximumPixelSize: Self.pixelSize)
            } else if isLoading {
                ProgressView()
            } else if item.isFile {
                // SH-12：ImageIO 不支持的图片格式仍可交给系统预览，保留原有的文件兼容性。
                FileQuickLook(item: item, previews: previews)
            } else {
                Text("This image couldn't be loaded.")
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: Source(item)) {
            image = nil
            isLoading = true
            let loaded = await previews.image(for: item, maximumPixelSize: Self.pixelSize)
            guard !Task.isCancelled else { return }
            image = loaded
            isLoading = false
        }
    }
}

/// 文件用系统的 Quick Look 预览；堆列出其中的文件。
private struct FileQuickLook: View {
    let item: Item
    let previews: PreviewLoader
    /// SH-20：只有影响文件内容或导出名称的变化才重新加载，不随使用次数、分类或时间戳重复导出。
    private struct Source: Equatable {
        let id: Item.ID
        let isStack: Bool
        let storage: StorageMode
        let blobHash: String?
        let bookmark: Data?
        let path: String?
        let exportName: String
        let health: ReferenceHealth?

        init(_ item: Item) {
            id = item.id
            isStack = item.isStack
            storage = item.storage
            blobHash = item.blobHash
            bookmark = item.bookmark
            path = item.lastKnownPath
            exportName = item.exportName
            health = item.health
        }
    }
    private enum Content {
        case loading
        case files([Item])
        case file(URL)
        case unavailable
    }
    @State private var content = Content.loading

    var body: some View {
        // PRD-01 §6.1：初始状态也必须有实际视图，空 Group 上的 task 不会启动，预览会一直空白。
        ZStack {
            switch content {
            case .loading:
                ProgressView().controlSize(.small)
            case .files(let files):
                List(files) { file in
                    Label {
                        Text(file.title)
                    } icon: {
                        if let path = file.lastKnownPath {
                            Image(nsImage: NSWorkspace.shared.icon(forFile: path))
                                .resizable()
                                .frame(width: 18, height: 18)
                        }
                    }
                }
            case .file(let url):
                SystemQuickLook(url: url)
            case .unavailable:
                Text("The original file can't be found.")
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: Source(item)) {
            content = .loading
            let library = previews.library
            if item.isStack {
                do {
                    for try await files in library.database.observeFiles(in: item) {
                        guard !Task.isCancelled else { return }
                        content = files.isEmpty ? .unavailable : .files(files)
                    }
                } catch is CancellationError {
                } catch {
                    content = .unavailable
                }
            } else {
                // D-11、ST-25：系统预览也使用有正确名称及扩展名的独立导出文件，不暴露库内 blob。
                let url = await Task.detached(priority: .userInitiated) {
                    try? library.filesForDrag(item).first
                }.value
                guard !Task.isCancelled else { return }
                content = url.map(Content.file) ?? .unavailable
            }
        }
    }
}

/// 系统的 Quick Look 预览：PDF、文档、图片、视频等都由系统负责显示。
private struct SystemQuickLook: NSViewRepresentable {
    let url: URL

    func makeNSView(context: Context) -> QLPreviewView {
        let view = QLPreviewView(frame: .zero, style: .normal)!
        view.shouldCloseWithWindow = false
        view.previewItem = url as NSURL
        return view
    }

    func updateNSView(_ view: QLPreviewView, context: Context) {
        if (view.previewItem as? NSURL) as URL? != url {
            view.previewItem = url as NSURL
        }
    }

    static func dismantleNSView(_ view: QLPreviewView, coordinator: ()) {
        view.close()
    }
}
