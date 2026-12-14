import AppKit
import KeyboardShortcuts
import SwiftUI

/// 首次启动的授权引导（OB-01、D-71）：自动粘贴、完全磁盘访问权限和使用提示共用一个窗口。
final class OnboardingWindowController: NSWindowController, NSWindowDelegate {
    private let model: OnboardingModel
    private let onClose: () -> Void

    init(guide: PermissionGuideController, onClose: @escaping () -> Void) {
        model = OnboardingModel(guide: guide)
        self.onClose = onClose
        let hostingController = NSHostingController(rootView: AnyView(EmptyView()))
        let window = NSWindow(contentViewController: hostingController)
        window.styleMask = [.titled, .closable, .fullSizeContentView]
        window.title = String(localized: "Welcome to wdrop")
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        // 这个窗口不能最小化和缩放，灰色的按钮没有用
        window.standardWindowButton(.miniaturizeButton)?.isHidden = true
        window.standardWindowButton(.zoomButton)?.isHidden = true
        super.init(window: window)
        window.delegate = self
        hostingController.rootView = AnyView(
            OnboardingView(
                model: model,
                onOpenSettings: { [weak self] in self?.openSettings() },
                onClose: { [weak self] in self?.close() }))
        window.setContentSize(NSSize(width: OnboardingView.width, height: OnboardingView.height))
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func show() {
        DockIcon.present(self)
    }

    /// 仅在系统设置成功打开后让出窗口。中途取消时回到原来那一步，可以重试或跳过。
    private func openSettings() {
        if model.openSettings(onReturn: { [weak self] in self?.show() }) {
            window?.orderOut(nil)
        }
    }

    // 只有关闭窗口才算看过：引导中途退出 App，下次启动再显示
    func windowWillClose(_ notification: Notification) {
        model.finish()
        DockIcon.windowWillClose(window)
        onClose()
    }
}

private struct OnboardingView: View {
    static let width: CGFloat = 440
    static let height: CGFloat = 456

    let model: OnboardingModel
    let onOpenSettings: () -> Void
    let onClose: () -> Void

    var body: some View {
        Group {
            switch model.step {
            case .permission(let permission): intro(permission)
            case .tips: done
            }
        }
        .padding(.horizontal, 36)
        .padding(.top, 40)
        .padding(.bottom, 24)
        .frame(width: Self.width, height: Self.height)
    }

    private func intro(_ permission: GuidedPermission) -> some View {
        VStack(spacing: 16) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .frame(width: 84, height: 84)
            VStack(spacing: 6) {
                switch permission {
                case .accessibility:
                    Text("Turn On Automatic Paste")
                        .font(.title2.weight(.semibold))
                    Text("Press Return to paste straight into the current app.")
                        .foregroundStyle(.secondary)
                case .fullDiskAccess:
                    Text(permission.title)
                        .font(.title2.weight(.semibold))
                    Text(GuidedPermission.diskAccessDescription)
                        .foregroundStyle(.secondary)
                }
            }
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 12) {
                StepRow(number: 1) { Text("Open System Settings") }
                StepRow(number: 2) {
                    if GuidedPermission.usesAppPicker {
                        Text("Select wdrop from the list")
                    } else {
                        Text("Drag wdrop into the list")
                    }
                }
                StepRow(number: 3) {
                    if GuidedPermission.usesAppPicker {
                        Text("Choose what to allow in System Settings")
                    } else if permission == .fullDiskAccess {
                        Text("Confirm access and reopen wdrop if asked")
                    } else {
                        Text("Confirm with Touch ID or your password")
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            Spacer(minLength: 0)
            Group {
                if permission == .accessibility {
                    Text("If you skip this, Return only copies.")
                } else {
                    Text(
                        "Full access includes private data like mail and messages. You can skip this and change it later."
                    )
                }
            }
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .font(.footnote)
            .foregroundStyle(.secondary)
            HStack {
                Button("Not Now", action: model.advance)
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button("Open System Settings", action: onOpenSettings)
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.borderedProminent)
            }
            .controlSize(.large)
        }
    }

    private var done: some View {
        VStack(spacing: 16) {
            let automaticPasteEnabled = model.automaticPasteEnabled
            Image(systemName: automaticPasteEnabled ? "checkmark.circle.fill" : "hand.wave.fill")
                .font(.system(size: 52))
                .foregroundStyle(automaticPasteEnabled ? Color.green : Color.accentColor)
            VStack(spacing: 4) {
                if automaticPasteEnabled {
                    Text("Automatic paste is on").font(.title2.weight(.semibold))
                } else {
                    Text("Welcome to wdrop").font(.title2.weight(.semibold))
                }
                Text("Here are the two quickest ways to use wdrop.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            // U-10：核心手势速览卡，帮助新用户立刻发现打字即搜与拖拽晃动投放。
            HStack(spacing: 10) {
                OnboardingTipCard(
                    systemImage: "magnifyingglass",
                    title: "Type to search",
                    detail: automaticPasteEnabled
                        ? "Open the Sheet, start typing, then press Return to paste."
                        : "Open the Sheet, start typing, then press Return to copy."
                )
                OnboardingTipCard(
                    systemImage: "cursorarrow.motionlines",
                    title: "Shake to drop",
                    detail: "Shake the mouse while dragging files to stash or pin them."
                )
            }
            // U-10、PRD-01 §13：首次启动直接确认或修改打开底部栏的全局快捷键（如避开 ⇧⌘V 冲突）。
            HStack(spacing: 10) {
                Label("Open Sheet", systemImage: "menubar.dock.rectangle")
                    .font(.callout.weight(.medium))
                Spacer(minLength: 8)
                KeyboardShortcuts.Recorder(for: .toggleSheet)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            Spacer(minLength: 0)
            HStack {
                Spacer()
                Button("Done", action: onClose)
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.borderedProminent)
            }
            .controlSize(.large)
        }
    }
}

/// U-10：引导完成页的核心手势速览卡片。
private struct OnboardingTipCard: View {
    let systemImage: String
    let title: LocalizedStringKey
    let detail: LocalizedStringKey

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Image(systemName: systemImage)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(.tint)
                .frame(width: 28, height: 28)
                .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            Text(title)
                .font(.callout.weight(.semibold))
            Text(detail)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .padding(12)
        .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// 一个步骤：序号和说明。
private struct StepRow<Label: View>: View {
    let number: Int
    @ViewBuilder let label: Label

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(verbatim: "\(number)")
                .font(.callout.weight(.semibold).monospacedDigit())
                .foregroundStyle(.tint)
            label
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}
