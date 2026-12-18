use crate::{LargeFileChoice, PlatformCapabilities};
use gpui::Window;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSRunningApplication, NSWindow, NSWindowStyleMask, NSWorkspace,
};
use wdrop_domain::{PreferenceKey, RegisteredPreferenceDefaults};

pub struct PromptFocus {
    panel: Retained<NSWindow>,
    previous: Retained<NSRunningApplication>,
}

impl PromptFocus {
    pub fn capture(window: &Window) -> Option<Self> {
        let panel = PlatformCapabilities::window(window).ok()?;
        let previous = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        (previous.processIdentifier() != std::process::id() as i32)
            .then_some(Self { panel, previous })
    }

    pub async fn restore(self) -> bool {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let current = NSRunningApplication::currentApplication();
        let foreground = || {
            NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .map(|a| a.processIdentifier())
        };
        let previous = self.previous.processIdentifier();
        let owns_prompt = || {
            self.panel.isVisible()
                && !self.previous.isTerminated()
                && app.keyWindow().is_none_or(|w| w == self.panel)
                && !app.windows().iter().any(|w| {
                    w != self.panel
                        && w.isVisible()
                        && !w.isMiniaturized()
                        && w.canBecomeKeyWindow()
                        && !w
                            .styleMask()
                            .contains(NSWindowStyleMask::NonactivatingPanel)
                })
        };
        // AppKit completes the attached sheet's dismissal asynchronously.
        for _ in 0..50 {
            if self.panel.attachedSheet().is_none() {
                break;
            }
            gpui::Timer::after(std::time::Duration::from_millis(20)).await;
        }
        if !owns_prompt() || self.panel.attachedSheet().is_some() {
            return false;
        }
        if foreground() == Some(current.processIdentifier()) && app.isActive() {
            app.yieldActivationToApplication(&self.previous);
            self.previous.activateFromApplication_options(
                &current,
                objc2_app_kit::NSApplicationActivationOptions::empty(),
            );
        }
        // Stop as soon as another app takes over. Never repeat an activation request.
        for _ in 0..50 {
            let active = foreground();
            if active == Some(previous) {
                if owns_prompt() && !self.panel.isKeyWindow() {
                    self.panel.makeKeyAndOrderFront(None);
                }
                return owns_prompt();
            }
            if active != Some(current.processIdentifier()) || !self.panel.isVisible() {
                return false;
            }
            gpui::Timer::after(std::time::Duration::from_millis(20)).await;
        }
        false
    }
}

pub fn copy_item(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    use objc2_foundation::{NSFileManager, NSURL};

    let source = NSURL::from_file_path(source).ok_or(std::io::ErrorKind::InvalidInput)?;
    let destination = NSURL::from_file_path(destination).ok_or(std::io::ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .copyItemAtURL_toURL_error(&source, &destination)
        .map_err(|_| std::io::ErrorKind::Other.into())
}

pub fn large_file_choice(chinese: bool, bytes: i64) -> LargeFileChoice {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else {
        return LargeFileChoice::Cancel;
    };
    let alert = NSAlert::new(mtm);
    let text = |en, zh| NSString::from_str(if chinese { zh } else { en });
    alert.setMessageText(&text(
        "Large files need additional storage",
        "大文件需要额外存储空间",
    ));
    alert.setInformativeText(&text("Copy these files into the Library? Keeping a reference uses no space, but the item won't open if the original is deleted or its disk is disconnected.", "将这些文件复制到资料库？保留引用不会占用空间，但原文件删除或磁盘断开后将无法打开。"));
    let size = bytes as f64 / 1_048_576.;
    let action = if chinese { "复制" } else { "Copy" };
    alert.addButtonWithTitle(&NSString::from_str(&format!("{action} ({size:.1} MB)")));
    alert.addButtonWithTitle(&text("Keep Reference", "保留引用"));
    alert.addButtonWithTitle(&text("Cancel", "取消"));
    match alert.runModal() {
        1000 => LargeFileChoice::Copy,
        1001 => LargeFileChoice::Reference,
        _ => LargeFileChoice::Cancel,
    }
}

pub fn confirm_cut(chinese: bool) -> bool {
    if PlatformCapabilities::preference_bool(
        PreferenceKey::HAS_EXPLAINED_CUT,
        RegisteredPreferenceDefaults::default().has_explained_cut,
    ) {
        return true;
    }
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let alert = NSAlert::new(mtm);
    let text = |en, zh| NSString::from_str(if chinese { zh } else { en });
    alert.setMessageText(&text(
        "Cutting moves files into wdrop",
        "剪切会将文件移入 wdrop",
    ));
    alert.setInformativeText(&text(
        "Files leave their original location. You can put them back at any time. This message appears only once.",
        "文件将从原位置移走。你可以随时将它们放回原处。此提示只显示一次。",
    ));
    alert.addButtonWithTitle(&text("Move", "剪切"));
    alert.addButtonWithTitle(&text("Cancel", "取消"));
    let confirmed = alert.runModal() == 1000;
    if confirmed {
        PlatformCapabilities::set_preference_bool(PreferenceKey::HAS_EXPLAINED_CUT, true);
    }
    confirmed
}

impl PlatformCapabilities {
    pub fn bundle_identifier() -> Option<String> {
        objc2_foundation::NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|id| id.to_string())
    }

    pub fn app_info(key: &str) -> Option<String> {
        use objc2_foundation::{NSBundle, NSString};
        let bundle = NSBundle::mainBundle();
        bundle
            .objectForInfoDictionaryKey(&NSString::from_str(key))?
            .downcast::<NSString>()
            .ok()
            .map(|value| value.to_string())
            .filter(|value| !value.is_empty())
    }

    pub fn present_welcome(window: &Window) {
        use objc2_app_kit::NSWindowButton;
        if let Ok(native) = Self::window(window) {
            for kind in [
                NSWindowButton::MiniaturizeButton,
                NSWindowButton::ZoomButton,
            ] {
                if let Some(button) = native.standardWindowButton(kind) {
                    button.setHidden(true);
                }
            }
            native.setMovableByWindowBackground(true);
        }
        Self::present_manager(window);
    }
}
