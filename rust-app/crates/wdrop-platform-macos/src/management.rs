use crate::{PlatformCapabilities, paste};
use dispatch2::DispatchQueue;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSImage, NSImageSymbolConfiguration, NSModalResponseOK,
    NSOpenPanel, NSSecureTextField, NSTextField, NSWorkspace,
};
use objc2_foundation::{NSArray, NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL, ns_string};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use objc2_uniform_type_identifiers::UTTypeApplicationBundle;

mod onboarding;
pub use onboarding::{GuideOutcome, GuidedPermission};

#[path = "updates.rs"]
mod updates;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItemStatus {
    Enabled,
    RequiresApproval,
    Disabled,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub enum SymbolWeight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl LoginItemStatus {
    pub fn is_registered(self) -> bool {
        matches!(self, Self::Enabled | Self::RequiresApproval)
    }
}

trait LoginItemControl {
    fn status(&self) -> LoginItemStatus;
    fn register(&self, enabled: bool) -> Result<(), String>;

    fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        if self.status().is_registered() == enabled {
            return Ok(());
        }
        let result = self.register(enabled);
        // ServiceManagement can report an error even though it registered the item
        // and is now waiting for the user to approve it in System Settings.
        if self.status().is_registered() == enabled {
            Ok(())
        } else {
            result.and(Err("Login item status did not change".into()))
        }
    }
}

impl LoginItemControl for SMAppService {
    fn status(&self) -> LoginItemStatus {
        // SAFETY: self is the ServiceManagement service for the main app bundle.
        match unsafe { SMAppService::status(self) } {
            SMAppServiceStatus::Enabled => LoginItemStatus::Enabled,
            SMAppServiceStatus::RequiresApproval => LoginItemStatus::RequiresApproval,
            _ => LoginItemStatus::Disabled,
        }
    }

    fn register(&self, enabled: bool) -> Result<(), String> {
        // SAFETY: Both operations are scoped to this signed app bundle.
        let result = unsafe {
            if enabled {
                self.registerAndReturnError()
            } else {
                self.unregisterAndReturnError()
            }
        };
        result.map_err(|error| error.localizedDescription().to_string())
    }
}

// A modal panel spins a nested event loop. Present it only once GPUI has released its window borrow.
pub(super) async fn panel<T: Send + 'static>(
    show: impl FnOnce(MainThreadMarker) -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = async_channel::bounded(1);
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            let _ = tx.try_send(show(mtm));
        }
    });
    rx.recv().await.ok()
}

impl PlatformCapabilities {
    pub async fn confirm_file_copy(
        title: String,
        message: String,
        copy: String,
        keep: String,
        cancel: String,
    ) -> Option<bool> {
        panel(move |mtm| {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&title));
            alert.setInformativeText(&NSString::from_str(&message));
            for label in [copy, keep, cancel] {
                alert.addButtonWithTitle(&NSString::from_str(&label));
            }
            if let Some(button) = alert.buttons().lastObject() {
                button.setKeyEquivalent(ns_string!("\u{1b}"));
            }
            match alert.runModal() {
                value if value == NSAlertFirstButtonReturn => Some(true),
                value if value == objc2_app_kit::NSAlertSecondButtonReturn => Some(false),
                _ => None,
            }
        })
        .await
        .flatten()
    }

    pub async fn edit_text(title: String, initial: String, chinese: bool) -> Option<String> {
        use objc2_app_kit::NSTextView;
        panel(move |mtm| {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&title));
            let scroll = NSTextView::scrollableTextView(mtm);
            scroll.setFrameSize(NSSize::new(440., 240.));
            let editor = scroll.documentView()?.downcast::<NSTextView>().ok()?;
            editor.setRichText(false);
            editor.setAllowsUndo(true);
            editor.setTextContainerInset(NSSize::new(8., 8.));
            editor.setString(&NSString::from_str(&initial));
            alert.setAccessoryView(Some(&scroll));
            alert.addButtonWithTitle(&NSString::from_str(if chinese { "保存" } else { "Save" }));
            alert.addButtonWithTitle(&NSString::from_str(if chinese {
                "取消"
            } else {
                "Cancel"
            }));
            alert.window().setInitialFirstResponder(Some(&editor));
            (alert.runModal() == NSAlertFirstButtonReturn).then(|| editor.string().to_string())
        })
        .await
        .flatten()
    }

    pub fn install_application_icon() {
        use objc2::AnyThread;
        use objc2_app_kit::NSApplication;
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let bundle = NSBundle::mainBundle();
        let Some(icon) = bundle
            .URLForResource_withExtension(Some(ns_string!("AppIcon")), Some(ns_string!("icns")))
            .and_then(|url| NSImage::initWithContentsOfURL(NSImage::alloc(), &url))
        else {
            return;
        };
        // SAFETY: AppKit receives a valid image on the main thread before the first Dock presentation.
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&icon)) };
    }

    pub fn control_symbol(
        name: &str,
        color: u32,
        points: f32,
        weight: SymbolWeight,
    ) -> Option<Retained<NSImage>> {
        use objc2_app_kit::{
            NSFontWeightBold, NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold,
        };
        // SAFETY: These AppKit font weights are immutable constants.
        let weight = unsafe {
            match weight {
                SymbolWeight::Regular => NSFontWeightRegular,
                SymbolWeight::Medium => NSFontWeightMedium,
                SymbolWeight::Semibold => NSFontWeightSemibold,
                SymbolWeight::Bold => NSFontWeightBold,
            }
        };
        let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(
            f64::from(points),
            weight,
        );
        Self::tinted_symbol(name, color, &config)
    }

    fn tinted_symbol(
        name: &str,
        color: u32,
        style: &NSImageSymbolConfiguration,
    ) -> Option<Retained<NSImage>> {
        use objc2_app_kit::NSColor;
        let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            None,
        )?;
        let channel = |offset: u32| f64::from((color >> offset) & 255) / 255.;
        let tint =
            NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), 1.);
        let config =
            NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_slice(&[
                &*tint,
            ]))
            .configurationByApplyingConfiguration(style)
            .configurationByApplyingConfiguration(
                &NSImageSymbolConfiguration::configurationPreferringMonochrome(),
            );
        symbol.imageWithSymbolConfiguration(&config)
    }

    pub fn present_manager(window: &gpui::Window) {
        use dispatch2::MainThreadBound;
        use objc2::MainThreadOnly;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        let Ok(window) = Self::window(window) else {
            return;
        };
        let mtm = window.mtm();
        let native = MainThreadBound::new(window, mtm);
        DispatchQueue::main().exec_async(move || {
            native.get_on_main(|window| {
                if window.delegate().is_none() {
                    return;
                }
                let app = NSApplication::sharedApplication(window.mtm());
                app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
                // The Sheet is nonactivating. Its key status alone does not bring a regular
                // window in front of the app that owned focus when the Sheet opened.
                #[allow(deprecated)]
                app.activateIgnoringOtherApps(true);
                window.makeKeyAndOrderFront(None);
                window.orderFrontRegardless();
            });
        });
    }

    pub fn dismiss_manager() {
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm)
                    .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            }
        });
    }

    pub fn remember_management_frame(window: &gpui::Window) {
        #[cfg(feature = "native-smoke")]
        if Self::smoke_preferences_isolated() {
            return;
        }
        use dispatch2::MainThreadBound;
        use objc2::MainThreadOnly;
        if let Ok(window) = Self::window(window) {
            let mtm = window.mtm();
            let native = MainThreadBound::new(window, mtm);
            DispatchQueue::main().exec_async(move || {
                native.get_on_main(|window| {
                    let name = ns_string!("ManagementWindow");
                    window.setFrameUsingName(name);
                    window.setFrameAutosaveName(name);
                });
            });
        }
    }

    pub fn show_urls(urls: &[String], reveal: bool) -> bool {
        let urls: Vec<_> = urls
            .iter()
            .filter_map(|url| NSURL::URLWithString(&NSString::from_str(url)))
            .collect();
        let workspace = NSWorkspace::sharedWorkspace();
        if urls.is_empty() {
            return false;
        }
        if reveal {
            workspace.activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&urls));
            true
        } else {
            urls.iter().all(|url| workspace.openURL(url))
        }
    }

    pub async fn prompt_text(
        title: &str,
        initial: &str,
        secure: bool,
        chinese: bool,
    ) -> Option<String> {
        let title = title.to_owned();
        let initial = initial.to_owned();
        panel(move |mtm| {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&title));
            let frame = NSRect::new(NSPoint::ZERO, NSSize::new(340., 26.));
            let field: Retained<NSTextField> = if secure {
                let field = NSSecureTextField::new(mtm);
                field.setFrame(frame);
                field.into_super()
            } else {
                let field = NSTextField::new(mtm);
                field.setFrame(frame);
                field
            };
            field.setStringValue(&NSString::from_str(&initial));
            alert.setAccessoryView(Some(&field));
            alert.addButtonWithTitle(&NSString::from_str(if chinese { "保存" } else { "Save" }));
            alert.addButtonWithTitle(&NSString::from_str(if chinese {
                "取消"
            } else {
                "Cancel"
            }));
            alert.window().setInitialFirstResponder(Some(&field));
            (alert.runModal() == NSAlertFirstButtonReturn).then(|| field.stringValue().to_string())
        })
        .await
        .flatten()
    }

    pub async fn choose_apps(chinese: bool) -> Vec<String> {
        panel(move |mtm| {
            let picker = NSOpenPanel::openPanel(mtm);
            picker.setDirectoryURL(Some(&NSURL::fileURLWithPath(ns_string!("/Applications"))));
            picker.setAllowsMultipleSelection(true);
            // SAFETY: This is the immutable AppKit application-bundle type constant.
            picker.setAllowedContentTypes(&NSArray::from_slice(&[unsafe {
                UTTypeApplicationBundle
            }]));
            picker.setPrompt(Some(&NSString::from_str(if chinese {
                "忽略"
            } else {
                "Ignore"
            })));
            if picker.runModal() != NSModalResponseOK {
                return Vec::new();
            }
            picker
                .URLs()
                .iter()
                .filter_map(|url| {
                    Some(
                        NSBundle::bundleWithURL(&url)?
                            .bundleIdentifier()?
                            .to_string(),
                    )
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    pub fn accessibility_is_trusted() -> bool {
        paste::accessibility_trusted()
    }

    pub fn login_item_status() -> LoginItemStatus {
        let service = unsafe { SMAppService::mainAppService() };
        LoginItemControl::status(&*service)
    }

    pub fn set_login_item_enabled(enabled: bool) -> Result<(), String> {
        let service = unsafe { SMAppService::mainAppService() };
        service.set_enabled(enabled)
    }

    pub fn open_login_items_settings() {
        // SAFETY: This opens the public System Settings destination for login items.
        unsafe { SMAppService::openSystemSettingsLoginItems() };
    }
}

#[cfg(test)]
mod application_tests {
    use super::*;

    #[test]
    fn login_toggle_uses_the_registration_after_system_approval_or_denial() {
        use std::cell::Cell;
        struct LoginService(Cell<LoginItemStatus>);
        impl LoginItemControl for LoginService {
            fn status(&self) -> LoginItemStatus {
                self.0.get()
            }

            fn register(&self, enabled: bool) -> Result<(), String> {
                if enabled {
                    self.0.set(LoginItemStatus::RequiresApproval);
                    Err("needs approval".into())
                } else if self.status() == LoginItemStatus::Enabled {
                    Err("denied".into())
                } else {
                    self.0.set(LoginItemStatus::Disabled);
                    Ok(())
                }
            }
        }
        let service = LoginService(Cell::new(LoginItemStatus::Disabled));
        service.set_enabled(true).unwrap();
        assert!(service.status().is_registered());
        service.set_enabled(false).unwrap();
        assert!(!service.status().is_registered());
        service.0.set(LoginItemStatus::Enabled);
        service.set_enabled(true).unwrap();
        assert_eq!(service.status(), LoginItemStatus::Enabled);
        assert_eq!(service.set_enabled(false).unwrap_err(), "denied");
        assert!(service.status().is_registered());
    }

    #[test]
    fn failed_removal_while_waiting_for_approval_is_reported() {
        struct Pending;
        impl LoginItemControl for Pending {
            fn status(&self) -> LoginItemStatus {
                LoginItemStatus::RequiresApproval
            }

            fn register(&self, enabled: bool) -> Result<(), String> {
                assert!(!enabled);
                Err("removal denied".into())
            }
        }
        assert_eq!(Pending.set_enabled(false).unwrap_err(), "removal denied");
    }

    #[test]
    fn development_build_cannot_start_an_update_check() {
        let updates = PlatformCapabilities::updates();
        assert!(!updates.can_check());
        assert!(!updates.automatic());
        assert!(updates.check().is_err());
        assert!(updates.set_automatic(true).is_err());
        assert!(!updates.has_feed());
    }
}
