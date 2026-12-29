import AppKit
import Sparkle

/// An aborted relaunch still leaves Sparkle free to install on quit. At the
/// ready-to-install stage, .skip cancels the staged installer without skipping
/// that release on subsequent checks.
@MainActor
private final class ConfirmedUpdateDriver: SPUStandardUserDriver {
    private weak var owner: WdropUpdater?

    init(owner: WdropUpdater) {
        self.owner = owner
        super.init(hostBundle: .main, delegate: owner)
    }

    override func showReady(toInstallAndRelaunch reply: @escaping (SPUUserUpdateChoice) -> Void) {
        super.showReady { [weak owner] choice in
            guard choice == .install, let owner else { return reply(choice) }
            owner.prepareInstallation(reply)
        }
    }

    override func showUpdateFound(
        with appcastItem: SUAppcastItem, state: SPUUserUpdateState,
        reply: @escaping (SPUUserUpdateChoice) -> Void
    ) {
        super.showUpdateFound(with: appcastItem, state: state) { [weak owner] choice in
            // Resuming a staged update bypasses showReadyToInstallAndRelaunch.
            guard state.stage == .installing, choice == .install, let owner else { return reply(choice) }
            owner.prepareInstallation(reply)
        }
    }
}

/// The Rust executable loads this class from its signed plug-in only in feed-enabled builds.
@MainActor
@objc(WdropUpdater)
final class WdropUpdater: NSObject, SPUUpdaterDelegate, @MainActor SPUStandardUserDriverDelegate {
    private static var current: WdropUpdater?
    private lazy var updater = SPUUpdater(
        hostBundle: .main, applicationBundle: .main,
        userDriver: ConfirmedUpdateDriver(owner: self), delegate: self)
    private let handoff: UpdateHandoff
    private let changed: @convention(c) @Sendable (Int32, UnsafePointer<CChar>?) -> Void
    private var observations: [NSKeyValueObservation] = []
    private var available = false
    private var availableVersion: String?
    private var failedVersion: String?

    private init(
        handoff: UpdateHandoff,
        changed: @escaping @convention(c) @Sendable (Int32, UnsafePointer<CChar>?) -> Void
    ) {
        self.handoff = handoff
        self.changed = changed
    }

    private func setAvailable(_ value: Bool, version: String? = nil) {
        available = value
        availableVersion = value ? version : nil
        notifyState()
    }

    private func notifyState() {
        guard available, let availableVersion else {
            changed(0, nil)
            return
        }
        availableVersion.withCString { changed(1, $0) }
    }

    @objc(startWithDatabase:prepare:resume:changed:)
    static func start(
        database: String, prepare: @escaping @convention(c) @Sendable () -> Int32,
        resume: @escaping @convention(c) @Sendable () -> Void,
        changed: @escaping @convention(c) @Sendable (Int32, UnsafePointer<CChar>?) -> Void
    ) -> Bool {
        guard current == nil,
            let feed = Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") as? String,
            !feed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
            let key = Bundle.main.object(forInfoDictionaryKey: "SUPublicEDKey") as? String,
            Data(base64Encoded: key)?.count == 32,
            Bundle.main.object(forInfoDictionaryKey: "SUVerifyUpdateBeforeExtraction") as? Bool == true,
            Bundle.main.object(forInfoDictionaryKey: "SUAllowsAutomaticUpdates") as? Bool == false
        else { return false }
        let handoff = UpdateHandoff(
            database: URL(fileURLWithPath: database), prepare: { prepare() != 0 }, resume: resume)
        let driver = WdropUpdater(handoff: handoff, changed: changed)
        let updater = driver.updater
        do {
            try updater.start()
        } catch {
            NSLog("Cannot start wdrop updates: %@", error.localizedDescription)
            return false
        }
        let automaticChecks = Bundle.main.object(forInfoDictionaryKey: "SUEnableAutomaticChecks") as? Bool ?? false
        if !automaticChecks {
            updater.automaticallyChecksForUpdates = false
            updater.checkForUpdateInformation()
        }
        current = driver
        driver.observations = [
            updater.observe(\.canCheckForUpdates, options: [.new]) { _, _ in
                MainActor.assumeIsolated { WdropUpdater.current?.notifyState() }
            },
            updater.observe(\.automaticallyChecksForUpdates, options: [.new]) { _, _ in
                MainActor.assumeIsolated { WdropUpdater.current?.notifyState() }
            },
        ]
        driver.notifyState()
        return true
    }

    @objc static var updateAvailable: Bool { current?.available ?? false }
    @objc static var currentAvailableVersion: String? { current?.availableVersion }
    @objc static var canCheckForUpdates: Bool { current?.updater.canCheckForUpdates ?? false }
    @objc static var automaticallyChecks: Bool {
        get { current?.updater.automaticallyChecksForUpdates ?? false }
        set { current?.updater.automaticallyChecksForUpdates = newValue }
    }

    @objc static func checkForUpdates() -> Bool {
        guard let driver = current, driver.updater.canCheckForUpdates else { return false }
        // Claim an idle session before the automatic launch check runs on the next turn.
        // Sparkle starts the installer probe asynchronously. Bringing an existing alert
        // forward and activating the app must wait until GPUI releases its window.
        let showing = driver.updater.sessionInProgress
        if !showing { driver.updater.checkForUpdates() }
        DispatchQueue.main.async {
            NSApp.activate(ignoringOtherApps: true)
            if showing && driver.updater.canCheckForUpdates { driver.updater.checkForUpdates() }
        }
        return true
    }

    var supportsGentleScheduledUpdateReminders: Bool { true }

    func standardUserDriverShouldHandleShowingScheduledUpdate(
        _ update: SUAppcastItem, andInImmediateFocus immediateFocus: Bool
    ) -> Bool { false }

    func standardUserDriverWillHandleShowingUpdate(
        _ handleShowingUpdate: Bool, forUpdate update: SUAppcastItem, state: SPUUserUpdateState
    ) {
        if !handleShowingUpdate {
            setAvailable(true, version: update.displayVersionString)
        }
    }

    func updater(_ updater: SPUUpdater, didFindValidUpdate appcastItem: SUAppcastItem) {
        setAvailable(true, version: appcastItem.displayVersionString)
    }

    func updater(
        _ updater: SPUUpdater, userDidMake choice: SPUUserUpdateChoice,
        forUpdate updateItem: SUAppcastItem, state: SPUUserUpdateState
    ) {
        switch choice {
        case .skip: setAvailable(false)
        case .dismiss: setAvailable(true, version: updateItem.displayVersionString)
        case .install: break
        @unknown default: break
        }
    }

    func updaterDidNotFindUpdate(_ updater: SPUUpdater, error: Error) {
        setAvailable(false)
    }

    fileprivate func prepareInstallation(_ reply: @escaping (SPUUserUpdateChoice) -> Void) {
        handoff.begin(
            install: { reply(.install) },
            failed: {
                self.failedVersion = self.availableVersion
                reply(.skip)
            })
    }

    func updater(_ updater: SPUUpdater, didAbortWithError error: Error) {
        handoff.abort()
    }

    func userDidCancelDownload(_ updater: SPUUpdater) {
        handoff.abort()
    }

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: Error?) {
        handoff.abort()
        guard let failedVersion else { return }
        self.failedVersion = nil
        setAvailable(true, version: failedVersion)
        // Wait for Sparkle to finish dismissing the installer before presenting an error.
        DispatchQueue.main.async {
            let alert = NSAlert()
            let chinese = Bundle.main.preferredLocalizations.first?.hasPrefix("zh") == true
            alert.messageText = chinese ? "无法准备安装更新。" : "Couldn’t prepare the update."
            alert.informativeText = chinese ? "请稍后再试。" : "Please try again later."
            alert.addButton(withTitle: chinese ? "好" : "OK")
            NSApp.activate(ignoringOtherApps: true)
            alert.runModal()
        }
    }
}
