import Core
import Foundation
import Observation

/// OB-01：两项权限独立可跳过，最后都能查看使用提示和修改快捷键。
@Observable
final class OnboardingModel {
    enum Step: Equatable {
        case permission(GuidedPermission)
        case tips
    }

    private let guide: PermissionGuideController
    private let defaults: UserDefaults
    private(set) var step: Step
    var automaticPasteEnabled: Bool { guide.isAccessibilityTrusted() }

    init(guide: PermissionGuideController, defaults: UserDefaults = .standard) {
        self.guide = guide
        self.defaults = defaults
        if defaults.bool(forKey: Preferences.Key.resumeOnboardingAtTips) {
            step = .tips
        } else {
            step = .permission(guide.isAccessibilityTrusted() ? .fullDiskAccess : .accessibility)
        }
    }

    func advance() {
        step = step == .permission(.accessibility) ? .permission(.fullDiskAccess) : .tips
    }

    func openSettings(onReturn: @escaping () -> Void) -> Bool {
        guard case .permission(let permission) = step else { return false }
        let opened = guide.start(permission) { [weak self] outcome in
            guard let self else { return }
            if outcome != .cancelled {
                advance()
            } else {
                defaults.removeObject(forKey: Preferences.Key.resumeOnboardingAtTips)
            }
            onReturn()
        }
        if opened, permission == .fullDiskAccess {
            // 用户可能直接选择系统的「退出并重新打开」，此时不会收到卡片的完成回调。
            defaults.set(true, forKey: Preferences.Key.resumeOnboardingAtTips)
        }
        return opened
    }

    func finish() {
        defaults.set(true, forKey: Preferences.Key.hasFinishedOnboarding)
        defaults.removeObject(forKey: Preferences.Key.resumeOnboardingAtTips)
    }
}
