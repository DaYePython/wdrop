import AppKit
import Core
import Search
import SwiftUI

/// 卡片中间的预览，按类型显示（SH-20）。
struct ItemPreview: View {
    let item: Item
    let previews: PreviewLoader
    /// 卡片可能只读了全文的开头（`ItemRow`）。
    var isTextTruncated = false
    var isHovering = false

    var body: some View {
        if item.isFile {
            FilePreview(item: item, previews: previews, isHovering: isHovering)
        } else {
            switch item.kind {
            case .text: SearchableTextPreview(item: item, previews: previews, isTruncated: isTextTruncated)
            case .richText: RichTextPreview(item: item, previews: previews, isTruncated: isTextTruncated)
            case .link: LinkPreview(item: item, previews: previews, isTruncated: isTextTruncated)
            // ST-25：标题可以重命名，色值始终来自保存的内容。
            case .color: ColorPreview(hex: item.searchText)
            case .image: ImagePreview(item: item, previews: previews, isHovering: isHovering)
            default: FilePreview(item: item, previews: previews)
            }
        }
    }
}

// MARK: - 文本

/// 前几行文字（SH-20、U-03）：长文末尾柔和渐变淡出，避免最后一行在分割线处生硬截断。
struct TextPreview: View {
    let text: AttributedString
    @Environment(\.cardSize) private var cardSize

    private var shouldFadeBottom: Bool {
        let count = text.characters.count
        if count >= 96 { return true }
        var lines = 1
        for char in text.characters where char.isNewline {
            lines += 1
            if lines >= cardSize.textLineLimit { return true }
        }
        return false
    }

    var body: some View {
        Text(text)
            .font(.system(size: PreviewLoader.textSize))
            .lineSpacing(TextPreviewContent.lineSpacing)
            .lineLimit(cardSize.textLineLimit)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .padding(.horizontal, TextPreviewContent.horizontalPadding)
            .padding(.vertical, 9)
            .mask {
                if shouldFadeBottom {
                    VStack(spacing: 0) {
                        Color.black
                        LinearGradient(colors: [.black, .black.opacity(0.18)], startPoint: .top, endPoint: .bottom)
                            .frame(height: 18)
                    }
                } else {
                    Color.black
                }
            }
    }
}

/// 文字和富文本的预览。SE-06：搜索时第一处匹配不在开头几行，从匹配所在的那一行开始显示（富文本此时改为纯文本），
/// 匹配的文字高亮。
private struct SearchableTextPreview: View {
    let item: Item
    let previews: PreviewLoader
    let isTruncated: Bool
    /// 富文本的样式，还没读出来或没有 RTF 时为 nil。
    var richText: AttributedString?
    /// SE-06：补读全文时只留下要显示的片段，避免卡片持有全文。
    @State private var searchedPreview: (request: SearchRequest, text: AttributedString)?
    @Environment(\.searchHighlight) private var highlight
    @Environment(\.cardSize) private var cardSize

    private struct SearchRequest: Equatable {
        let prefix: String
        let contentHash: String?
        let highlight: SearchHighlight
        let size: CardSize
        let richText: AttributedString?
    }

    var body: some View {
        let request =
            isTruncated
            ? highlight.map {
                SearchRequest(
                    prefix: item.searchText, contentHash: item.contentHash, highlight: $0, size: cardSize,
                    richText: richText)
            } : nil
        let cached = searchedPreview.flatMap { $0.request == request ? $0.text : nil }
        TextPreview(
            text: cached
                ?? TextPreviewContent.make(
                    text: item.searchText, richText: richText, highlight: highlight, cardSize: cardSize)
        )
        .task(id: request) {
            guard let request else {
                searchedPreview = nil
                return
            }
            // 常见情况匹配已在预览前缀的可见行数内，不必再从数据库读整篇长文。
            if TextPreviewContent.hasVisibleMatch(
                in: request.prefix, richText: request.richText, highlight: request.highlight, cardSize: request.size)
            {
                searchedPreview = nil
                return
            }
            let database = previews.database
            let itemID = item.id
            // 先在后台线程读取可能超长的全文，再回到主线程执行 TextKit 排版（NSLayoutManager 要求主线程）。
            let fullText = await Task.detached(priority: .userInitiated) {
                try? database.item(id: itemID)?.searchText
            }.value
            guard !Task.isCancelled else { return }
            let text = TextPreviewContent.make(
                text: request.prefix, richText: request.richText, highlight: request.highlight, cardSize: request.size
            ) {
                fullText
            }
            searchedPreview = (request, text)
        }
    }
}

/// 富文本保留基本样式；还没读出来或没有 RTF 时显示纯文本。
private struct RichTextPreview: View {
    let item: Item
    let previews: PreviewLoader
    let isTruncated: Bool
    @State private var richText: AttributedString?

    var body: some View {
        SearchableTextPreview(item: item, previews: previews, isTruncated: isTruncated, richText: richText)
            .task(id: item.id) {
                richText = await previews.richText(for: item)
            }
    }
}

// MARK: - 链接

/// 网站图标、网页标题、网址和域名（SH-20）。网页标题和网站图标要打开「获取链接标题」（CB-09，默认关）；
/// 没有时显示网站的首字母和网址。
private struct LinkPreview: View {
    let item: Item
    let previews: PreviewLoader
    let isTruncated: Bool
    @State private var icon: NSImage?
    @State private var loadedURL: (request: LinkRequest, text: String)?

    private struct LinkRequest: Equatable {
        let prefix: String
        let contentHash: String?
        let isTruncated: Bool
        let fetchedAt: Date?
    }

    private var request: LinkRequest {
        LinkRequest(
            prefix: item.searchText, contentHash: item.contentHash, isTruncated: isTruncated,
            fetchedAt: item.linkFetchedAt)
    }

    private var url: String {
        if let loadedURL, loadedURL.request == request { return loadedURL.text }
        return item.searchText
    }

    private var components: URLComponents? { URLComponents(string: url) }

    private var host: String {
        let host = components?.host ?? url
        return host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
    }

    /// 获取到的网页标题：标题不再是网址本身。
    private var pageTitle: String? {
        item.title.isEmpty || url.hasPrefix(item.title) ? nil : item.title
    }

    /// 去掉协议的网址，比完整网址更好读。
    private var address: String {
        guard let scheme = components?.scheme else { return url }
        return String(url.dropFirst(scheme.count + 3))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            siteIcon
                .frame(width: 26, height: 26)
            if let pageTitle {
                VStack(alignment: .leading, spacing: 3) {
                    HighlightedText(pageTitle)
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(3)
                    HighlightedText(address)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            } else {
                HighlightedText(address)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(4)
            }
            Spacer(minLength: 0)
            Label {
                HighlightedText(host)
            } icon: {
                Image(systemName: "link")
            }
            .font(.system(size: 11))
            .foregroundStyle(.tertiary)
            .lineLimit(1)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .padding(12)
        // SH-20、CB-09：显示长网址时在后台补读末尾与网站图标，避免主线程同步查询 SQLite。
        .task(id: request) {
            let request = request
            let fullURL: String?
            if request.isTruncated {
                let database = previews.database
                let itemID = item.id
                fullURL = await Task.detached(priority: .userInitiated) {
                    try? database.item(id: itemID)?.searchText
                }.value
                guard !Task.isCancelled else { return }
            } else {
                fullURL = nil
            }
            loadedURL = fullURL.map { (request, $0) }
            if let host = URLComponents(string: fullURL ?? request.prefix)?.host?.lowercased() {
                icon = await previews.siteIconAsync(for: host)
            } else {
                icon = nil
            }
        }
    }

    @ViewBuilder private var siteIcon: some View {
        if let icon {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .clipShape(RoundedRectangle(cornerRadius: 6))
        } else {
            Text(host.first.map { String($0).uppercased() } ?? "")
                .font(.system(size: 13, weight: .bold))
                .foregroundStyle(.white)
                .frame(width: 26, height: 26)
                .background(Self.color(for: host), in: RoundedRectangle(cornerRadius: 7))
        }
    }

    /// 同一个网站总是同一种颜色。
    private static func color(for host: String) -> Color {
        let hue = Double(host.unicodeScalars.reduce(0) { ($0 &* 31 &+ Int($1.value)) & 0xFFFF } % 360) / 360
        return Color(hue: hue, saturation: 0.55, brightness: 0.7)
    }
}

// MARK: - 颜色

/// 整块色块，显示 HEX 值（SH-20）。
private struct ColorPreview: View {
    let hex: String

    private var rgb: (red: Double, green: Double, blue: Double) {
        var digits = String(hex.dropFirst())
        if digits.count == 3 {
            digits = digits.map { "\($0)\($0)" }.joined()
        }
        let value = Int(digits, radix: 16) ?? 0
        return (Double((value >> 16) & 0xFF) / 255, Double((value >> 8) & 0xFF) / 255, Double(value & 0xFF) / 255)
    }

    var body: some View {
        let rgb = rgb
        // 浅色的色块上用黑字，深色的用白字
        let isLight = 0.299 * rgb.red + 0.587 * rgb.green + 0.114 * rgb.blue > 0.6
        Color(red: rgb.red, green: rgb.green, blue: rgb.blue)
            .overlay(alignment: .bottomLeading) {
                HighlightedText(hex)
                    .font(.system(size: 14, weight: .semibold, design: .monospaced))
                    .foregroundStyle(isLight ? Color.black.opacity(0.8) : .white)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
            }
    }
}

// MARK: - 图片

private struct ImagePreview: View {
    let item: Item
    let previews: PreviewLoader
    let isHovering: Bool
    @State private var image: PreviewLoader.Image?

    var body: some View {
        // 图片完整显示（类似 CSS 的 background-size: contain）：长边铺满，另一边留白，留白处是棋盘格。
        // 用 Color.clear 占住预览区的大小，图片画在上面，不让图片报告的尺寸影响卡片布局
        Color.clear
            .background {
                if image != nil { TransparencyGrid() }
            }
            .overlay {
                if let image {
                    PreviewThumbnail(image: image, item: item, previews: previews, isHovering: isHovering)
                        #if DEBUG
                            .onAppear { PreviewDisplayProbe.didDisplay?(item.id, image.image) }
                        #endif
                } else {
                    Image(systemName: "photo")
                        .font(.system(size: 28))
                        .foregroundStyle(.tertiary)
                }
            }
            .clipped()
            .task(id: item.id) {
                image = await previews.image(for: item)
            }
    }
}

/// 图片后面的棋盘格：预渲染 12×12 重复纹理单次 GPU 平铺，替代每张卡片 400+ 矩形的 Canvas 矢量路径绘制。
private struct TransparencyGrid: View {
    private static let cell: CGFloat = 6
    private static let lightTile = makeTile(light: .white, dark: NSColor(white: 0.88, alpha: 1))
    private static let darkTile = makeTile(
        light: NSColor(white: 0.30, alpha: 1), dark: NSColor(white: 0.22, alpha: 1))

    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Rectangle()
            .fill(ImagePaint(image: Image(nsImage: colorScheme == .dark ? Self.darkTile : Self.lightTile)))
            .accessibilityHidden(true)
    }

    private static func makeTile(light: NSColor, dark: NSColor) -> NSImage {
        let side = cell * 2
        return NSImage(size: NSSize(width: side, height: side), flipped: false) { rect in
            light.setFill()
            rect.fill()
            dark.setFill()
            NSRect(x: 0, y: 0, width: cell, height: cell).fill()
            NSRect(x: cell, y: cell, width: cell, height: cell).fill()
            return true
        }
    }
}

// MARK: - 文件

/// Quick Look 缩略图和文件名；堆显示叠放的缩略图和文件数量（SH-20）。
private struct FilePreview: View {
    private struct PreviewKey: Equatable {
        let id: Item.ID
        let isStack: Bool
        let contentHash: String?
        let blobHash: String?
        let lastKnownPath: String?
        let title: String
        let byteSize: Int64?
        let searchText: String
    }

    let item: Item
    let previews: PreviewLoader
    var isHovering = false
    @State private var image: PreviewLoader.Image?
    @State private var fileCount: Int?
    @Environment(\.cardSize) private var cardSize

    private var previewKey: PreviewKey {
        PreviewKey(
            id: item.id, isStack: item.isStack, contentHash: item.contentHash,
            blobHash: item.blobHash, lastKnownPath: item.lastKnownPath, title: item.title,
            byteSize: item.byteSize, searchText: item.searchText)
    }

    var body: some View {
        VStack(spacing: 10) {
            ZStack(alignment: .bottomTrailing) {
                thumbnail
                    .frame(width: cardSize.thumbnailSize, height: cardSize.thumbnailSize)
                if let fileCount, fileCount > 1 {
                    Text(fileCount, format: .number)
                        .font(.system(size: 11, weight: .bold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 6)
                        .frame(minWidth: 20, minHeight: 20)
                        .background(.black.opacity(0.72), in: Capsule())
                }
            }
            HighlightedText(item.title)
                .font(.system(size: 12, weight: .medium))
                .multilineTextAlignment(.center)
                .lineLimit(2)
                .truncationMode(.middle)
        }
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: previewKey) {
            fileCount = nil
            if item.isStack {
                let database = previews.database
                let itemID = item.id
                let info = await Task.detached(priority: .userInitiated) {
                    try? database.stackPreviewInfo(of: itemID)
                }.value
                guard !Task.isCancelled else { return }
                if let info, info.count > 0 {
                    fileCount = info.count
                    image = await previews.image(for: info.firstFile)
                    return
                }
            }
            image = await previews.image(for: item)
        }
    }

    @ViewBuilder private var thumbnail: some View {
        if let image {
            PreviewThumbnail(image: image, item: item, previews: previews, isHovering: isHovering)
                .shadow(color: .black.opacity(0.15), radius: 2, y: 1)
        } else {
            Image(systemName: "doc")
                .font(.system(size: 36, weight: .light))
                .foregroundStyle(.tertiary)
        }
    }
}
