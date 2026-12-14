import AppKit
import Capture
import Core
import SwiftUI
import UniformTypeIdentifiers

/// 设置 → 隐私与权限（PRD-00 §7、§10，D-61）：系统权限、敏感内容（CB-15）、忽略的 App（CB-11）、
/// 获取链接标题和网站图标（CB-09、D-37）。改动立即生效（见 `AppServices`）。
struct PrivacySettingsView: View {
    /// OB-03：打开与首次启动相同的权限引导。
    let onOpenPermissionGuide: (GuidedPermission) -> Void

    @AppStorage(Preferences.Key.clipboardSensitiveRetentionHours) private var sensitiveRetentionHours = 24
    @AppStorage(Preferences.Key.fetchesLinkTitles) private var fetchesLinkTitles = false
    @AppStorage(Preferences.Key.fetchesLinkTitlesSince) private var fetchesLinkTitlesSince = 0.0
    @State private var ignoredApps = AppExclusionList(key: Preferences.Key.clipboardIgnoredApps)
    /// 辅助功能权限以系统为准：用户在系统设置中修改，所以每次显示和回到 wdrop 时重新读取。
    @State private var isAccessibilityTrusted = AutoPaste.isAccessibilityTrusted

    var body: some View {
        SettingsForm(.privacy) {
            // PRD-00 §10：回车后自动粘贴需要辅助功能权限
            SettingsSection("Permissions") {
                SettingsRow(
                    title: Text(GuidedPermission.accessibility.title),
                    description: isAccessibilityTrusted
                        ? Text("Lets wdrop paste into the app you're using when you press Return in the Sheet.")
                        : Text("Turn this on to paste with Return. Otherwise, press Return to copy and ⌘V to paste."),
                    icon: "accessibility"
                ) {
                    if isAccessibilityTrusted {
                        SettingsStatusBadge(title: "Allowed", systemImage: "checkmark.circle.fill", color: .green)
                    } else {
                        Button("Open System Settings") { onOpenPermissionGuide(.accessibility) }
                    }
                }
                // macOS 没有可靠的完全磁盘访问权限状态查询。保留管理入口，不探测用户的私有文件。
                SettingsRow(
                    GuidedPermission.fullDiskAccess.title,
                    description: GuidedPermission.diskAccessDescription,
                    icon: "externaldrive"
                ) {
                    Button("Open System Settings") { onOpenPermissionGuide(.fullDiskAccess) }
                }
            }

            // CB-15：敏感内容自动删除
            SettingsSection("Sensitive Content") {
                SettingsPicker(
                    "Delete sensitive content after", icon: "eye.slash", selection: $sensitiveRetentionHours
                ) {
                    Text("1 Hour").tag(1)
                    Text("24 Hours").tag(24)
                    Text("7 Days").tag(168)
                    Text("Never").tag(0)
                }
            } footer: {
                Text(
                    "Bank card numbers, API keys, tokens and private keys are hidden until you point at or select them, and are never sent for categorization. Right-click an item to change this."
                )
            }

            // CB-11、U-08：空列表时保留单行柔和占位卡片，避免卡片消失造成断层。
            SettingsSection("Ignored Apps") {
                if ignoredApps.bundleIDs.isEmpty {
                    SettingsEmptyRow("No ignored apps yet")
                } else {
                    ForEach(ignoredApps.bundleIDs, id: \.self) { bundleID in
                        ExcludedAppRow(bundleID: bundleID) {
                            ignoredApps.remove(bundleID)
                        }
                    }
                }
            } accessory: {
                Button("Add App") {
                    ignoredApps.chooseApps(prompt: "Ignore")
                }
            } footer: {
                Text("wdrop doesn't record anything you copy in these apps.")
            }

            // CB-09、D-37：默认关；只获取打开之后放进来的链接。D-13：此外只有智能分类和检查更新会联网
            SettingsSection("Network") {
                SettingsToggle("Fetch titles and icons for links", icon: "link", isOn: fetchesLinkTitlesBinding)
            } footer: {
                Text(
                    "wdrop visits each new link to read its page title and site icon. Some one-time links, such as sign-in links, may stop working after they're visited. Sensitive links aren't visited."
                )
                Text(
                    "Apart from this, wdrop only connects to the internet to check for updates, for Smart Categories after you turn them on, and when you start Suggest Categories."
                )
            }
        }
        .onAppear(perform: reloadAccessibility)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            reloadAccessibility()
        }
    }

    /// 打开时记下时间：只获取之后放进来的链接，不一下子访问历史中的全部链接。
    private var fetchesLinkTitlesBinding: Binding<Bool> {
        Binding {
            fetchesLinkTitles
        } set: { isOn in
            if isOn { fetchesLinkTitlesSince = Date.now.timeIntervalSince1970 }
            fetchesLinkTitles = isOn
        }
    }

    private func reloadAccessibility() {
        isAccessibilityTrusted = AutoPaste.isAccessibilityTrusted
    }
}

/// CB-11、MC-45：从已安装的 App 中选择排除项，各设置页使用各自的键。
@Observable
final class AppExclusionList {
    private let key: String
    private(set) var bundleIDs: [String]

    init(key: String) {
        self.key = key
        bundleIDs = UserDefaults.standard.stringArray(forKey: key) ?? []
    }

    func remove(_ bundleID: String) {
        bundleIDs.removeAll { $0 == bundleID }
        save()
    }

    /// 在「应用程序」文件夹中选择要忽略的 App。
    func chooseApps(prompt: LocalizedStringResource) {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.applicationBundle]
        panel.allowsMultipleSelection = true
        panel.directoryURL = URL(filePath: "/Applications", directoryHint: .isDirectory)
        panel.prompt = String(localized: prompt)
        guard panel.runModal() == .OK else { return }
        for url in panel.urls {
            if let bundleID = Bundle(url: url)?.bundleIdentifier, !bundleIDs.contains(bundleID) {
                bundleIDs.append(bundleID)
            }
        }
        save()
    }

    private func save() {
        UserDefaults.standard.set(bundleIDs, forKey: key)
    }
}

/// 一个排除的 App：图标、名称；没有安装时显示 Bundle ID。
struct ExcludedAppRow: View {
    let bundleID: String
    let onRemove: () -> Void

    private var appURL: URL? {
        NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID)
    }

    /// App 的显示名称，不带「.app」（访达设置为显示所有扩展名时也是）。
    private static func name(of appURL: URL) -> String {
        let name = FileManager.default.displayName(atPath: appURL.path(percentEncoded: false))
        return name.hasSuffix(".app") ? String(name.dropLast(4)) : name
    }

    var body: some View {
        HStack(spacing: 10) {
            if let appURL {
                Image(nsImage: NSWorkspace.shared.icon(forFile: appURL.path(percentEncoded: false)))
                    .resizable()
                    .frame(width: 26, height: 26)
                Text(verbatim: Self.name(of: appURL))
            } else {
                Image(systemName: "app.dashed")
                    .font(.system(size: 18))
                    .frame(width: 26, height: 26)
                    .foregroundStyle(.secondary)
                Text(verbatim: bundleID)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button(role: .destructive, action: onRemove) {
                Image(systemName: "minus.circle")
            }
            .buttonStyle(.borderless)
            .help(Text("Remove"))
            .accessibilityLabel(Text("Remove"))
        }
    }
}
