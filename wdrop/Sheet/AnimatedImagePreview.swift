import AppKit
import Core
import SwiftUI

/// SH-20：普通卡片仍用静态缩略图。快速划过时不创建 AppKit 播放视图，也不读动图源。
struct PreviewThumbnail: View {
    let image: PreviewLoader.Image
    let item: Item
    let previews: PreviewLoader
    let isHovering: Bool
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages

    var body: some View {
        let poster = Image(nsImage: image.image).resizable().aspectRatio(contentMode: .fit)
        if isHovering, playAnimatedImages, image.mayAnimate, item.usesImagePreview, !item.isStack, !item.isPreviewOnly {
            HoverPreview(poster: poster, player: HoverImage(image: image.image, item: item, previews: previews))
                .id(ObjectIdentifier(image.image))
                .transition(.identity)
        } else {
            poster.transition(.identity)
        }
    }
}

/// 离开卡片时整个分支卸载，SwiftUI 取消等待。再次移入从零开始计时。
private struct HoverPreview<Poster: View>: View {
    let poster: Poster
    let player: HoverImage
    @State private var ready = false

    var body: some View {
        if ready {
            player.allowsHitTesting(false)
        } else {
            poster.task {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled else { return }
                ready = true
            }
        }
    }
}

private struct HoverImage: NSViewRepresentable {
    let image: NSImage
    let item: Item
    let previews: PreviewLoader

    func makeNSView(context: Context) -> AnimatedPreviewImageView {
        let view = AnimatedPreviewImageView()
        view.imageScaling = .scaleProportionallyUpOrDown
        return view
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: AnimatedPreviewImageView, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions(by: image.size)
    }

    func updateNSView(_ view: AnimatedPreviewImageView, context: Context) {
        view.configure(image: image, item: item, previews: previews, maximumPixelSize: PreviewLoader.thumbnailPixelSize)
    }

    static func dismantleNSView(_ view: AnimatedPreviewImageView, coordinator: ()) {
        view.resetPlayback()
    }
}

/// SH-12、SH-20：换帧只替换 NSImageView 的内容，不触发布局、缩放或整张卡片的 SwiftUI 更新。
class AnimatedPreviewImageView: NSImageView {
    private struct Request {
        let poster: NSImage
        let item: Item
        let previews: PreviewLoader
        let maximumPixelSize: Int
    }

    private var request: Request?
    private var playback: Task<Void, Never>?
    private weak var staticPoster: NSImage?
    var poster: NSImage? { request?.poster ?? image }

    func configure(image: NSImage, item: Item, previews: PreviewLoader, maximumPixelSize: Int) {
        guard staticPoster !== image, request?.poster !== image || request?.item.id != item.id else { return }
        resetPlayback()
        self.image = image
        request = Request(poster: image, item: item, previews: previews, maximumPixelSize: maximumPixelSize)
        observeWindow()
        updatePlayback()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observeWindow()
        updatePlayback()
    }

    private func observeWindow() {
        let center = NotificationCenter.default
        for (name, selector) in [
            (NSWindow.didChangeOcclusionStateNotification, #selector(updatePlayback)),
            (NSWindow.willMiniaturizeNotification, #selector(pausePlayback)),
            (NSWindow.didDeminiaturizeNotification, #selector(updatePlayback)),
            (NSWindow.willCloseNotification, #selector(pausePlayback)),
        ] {
            center.removeObserver(self, name: name, object: nil)
            if let window, request != nil {
                center.addObserver(self, selector: selector, name: name, object: window)
            }
        }
    }

    override func viewDidHide() {
        super.viewDidHide()
        pausePlayback()
    }

    override func viewDidUnhide() {
        super.viewDidUnhide()
        updatePlayback()
    }

    @objc private func updatePlayback() {
        guard let request else { return }
        // 窗口关闭、最小化、切到其他桌面或被完全遮挡时，视图可能仍被保留。立即停播，不等闲置回收。
        guard let window, window.occlusionState.contains(.visible), !window.isMiniaturized, !isHiddenOrHasHiddenAncestor
        else {
            pausePlayback()
            return
        }
        guard playback == nil else { return }
        playback = Task { [weak self] in
            await request.previews.playAnimation(for: request.item, maximumPixelSize: request.maximumPixelSize) {
                [weak self] frame in self?.image = frame
            }
            guard !Task.isCancelled else { return }
            // 静图、读不到的源和解码失败都退回封面，此后窗口显隐不再重复探测。
            self?.pausePlayback()
            self?.staticPoster = request.poster
            self?.request = nil
            self?.observeWindow()
            self?.didConfirmStillImage(request.poster)
        }
    }

    /// 检查过没有可播放的帧，之后一直显示封面。
    func didConfirmStillImage(_ poster: NSImage) {}

    @objc private func pausePlayback() {
        playback?.cancel()
        playback = nil
        if let request { image = request.poster }
    }

    func resetPlayback() {
        pausePlayback()
        request = nil
        observeWindow()
        staticPoster = nil
        image = nil
    }

    isolated deinit { playback?.cancel() }
}
