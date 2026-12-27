use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuidedPermission {
    Accessibility,
    FullDiskAccess,
}

impl GuidedPermission {
    pub const DISK_DESCRIPTION: &str =
        "Optional. Preview and manage protected files from other apps.";

    pub fn uses_app_picker() -> bool {
        let os = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
        (os.majorVersion, os.minorVersion) >= (27, 3)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::FullDiskAccess => "Full Disk Access",
            Self::Accessibility if Self::uses_app_picker() => "Automatic Paste",
            Self::Accessibility
                if objc2_foundation::NSProcessInfo::processInfo()
                    .operatingSystemVersion()
                    .majorVersion
                    >= 27 =>
            {
                "Device Control and Data Access"
            }
            Self::Accessibility => "Accessibility",
        }
    }

    pub fn open_settings(self) -> bool {
        let address = match self {
            Self::Accessibility => ns_string!(
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            ),
            Self::FullDiskAccess => ns_string!(
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles"
            ),
        };
        NSURL::URLWithString(address)
            .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
    }

    fn dismissed(self) -> GuideOutcome {
        match self {
            Self::FullDiskAccess => GuideOutcome::Finished,
            Self::Accessibility if PlatformCapabilities::accessibility_is_trusted() => {
                GuideOutcome::Granted
            }
            Self::Accessibility => GuideOutcome::Cancelled,
        }
    }
}

pub use wdrop_platform_api::GuideOutcome;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onboarding_card_tracks_the_settings_window_and_stays_above_the_dock() {
        let screen = NSRect::new(NSPoint::new(0., 80.), NSSize::new(1440., 780.));
        let mut window = NSRect::new(NSPoint::new(100., 50.), NSSize::new(700., 600.));
        window = appkit_frame(window, 900.);
        assert_eq!(window.origin, NSPoint::new(100., 250.));
        let size = NSSize::new(400., 90.);
        assert_eq!(
            card_frame(window, screen, size).origin,
            NSPoint::new(250., 152.)
        );
        window.origin = NSPoint::new(-500., 100.);
        assert_eq!(
            card_frame(window, screen, size).origin,
            NSPoint::new(8., 88.)
        );
        window.origin = NSPoint::new(1300., 100.);
        assert_eq!(
            card_frame(window, screen, size).origin,
            NSPoint::new(1032., 88.)
        );
        let left = NSRect::new(NSPoint::new(-1920., 0.), NSSize::new(1920., 1080.));
        window.origin = NSPoint::new(-1500., 400.);
        assert_eq!(
            card_frame(window, left, size).origin,
            NSPoint::new(-1350., 302.)
        );
    }
}

fn appkit_frame(mut window: NSRect, primary_height: f64) -> NSRect {
    window.origin.y = primary_height - window.origin.y - window.size.height;
    window
}

fn card_frame(window: NSRect, screen: NSRect, size: NSSize) -> NSRect {
    let centered = window.origin.x + (window.size.width - size.width) / 2.;
    let right = screen.origin.x + screen.size.width - size.width - 8.;
    let x = centered.min(right).max(screen.origin.x + 8.);
    let y = (window.origin.y - size.height - 8.).max(screen.origin.y + 8.);
    NSRect::new(NSPoint::new(x, y), size)
}

#[cfg(test)]
#[test]
fn onboarding_guide_waits_for_settings_until_return_cancel_or_grant() {
    use GuideAction::*;
    use SettingsState::*;
    let mut guide = Guide::default();
    assert_eq!(guide.update(Absent, false, false), WaitForLaunch);
    assert_eq!(guide.update(Absent, false, true), Finish(false));
    assert_eq!(guide.update(Front, false, false), Follow);
    assert_eq!(guide.update(Background, false, true), WaitForActivation);
    assert_eq!(guide.update(Returned, false, true), Finish(false));
    assert_eq!(guide.update(Absent, false, true), Finish(false));
    assert_eq!(guide.update(Front, true, true), Finish(true));
}

#[derive(Default)]
struct Guide {
    launched: bool,
    followed: bool,
}

#[derive(PartialEq, Eq)]
enum SettingsState {
    Absent,
    Front,
    Background,
    Returned,
}

#[derive(Debug, PartialEq, Eq)]
enum GuideAction {
    WaitForLaunch,
    WaitForActivation,
    Follow,
    Finish(bool),
}

impl Guide {
    fn update(&mut self, state: SettingsState, trusted: bool, timed_out: bool) -> GuideAction {
        use GuideAction::*;
        use SettingsState::*;
        if trusted {
            return Finish(true);
        }
        if state == Absent {
            return if self.launched || timed_out {
                Finish(false)
            } else {
                WaitForLaunch
            };
        }
        self.launched = true;
        if state == Front {
            self.followed = true;
            Follow
        } else if !self.followed && !timed_out {
            // NSWorkspace can report a running Settings process before its window appears.
            WaitForLaunch
        } else if state == Returned || !self.followed {
            Finish(false)
        } else {
            WaitForActivation
        }
    }
}

#[cfg(test)]
#[test]
fn onboarding_drag_exposes_a_copy_of_the_app_url_and_finder_paths() {
    let path = ns_string!("/Applications/Fixture App.app");
    let url = NSURL::fileURLWithPath(path);
    let item = BundleWriter::new_for_url(&url);
    for kind in [
        ns_string!("public.file-url"),
        ns_string!("public.url"),
        ns_string!("com.apple.pasteboard.promised-file-url"),
    ] {
        assert_eq!(
            item.pasteboardPropertyListForType(kind)
                .unwrap()
                .downcast::<NSString>()
                .unwrap()
                .to_string(),
            "file:///Applications/Fixture%20App.app"
        );
    }
    assert_eq!(
        &*item
            .pasteboardPropertyListForType(ns_string!("public.utf8-plain-text"))
            .unwrap()
            .downcast::<NSString>()
            .unwrap(),
        path
    );
    let files = item
        .pasteboardPropertyListForType(ns_string!("NSFilenamesPboardType"))
        .unwrap()
        .downcast::<NSArray>()
        .unwrap();
    assert_eq!(
        &*files.firstObject().unwrap().downcast::<NSString>().unwrap(),
        path
    );
}

use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSControl, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSImageView, NSPasteboard, NSPasteboardWriting, NSResponder, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol};
use std::cell::RefCell;

// A generic NSPasteboardItem silently discards the legacy Finder filenames type.
define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = Retained<NSURL>]
    #[name = "WdropGuideBundleWriter"]
    struct BundleWriter;
    unsafe impl NSObjectProtocol for BundleWriter {}
    unsafe impl NSPasteboardWriting for BundleWriter {
        #[unsafe(method_id(writableTypesForPasteboard:))]
        fn writable_types(&self, _: &NSPasteboard) -> Retained<NSArray<NSString>> {
            NSArray::from_slice(&[ns_string!("public.file-url"),ns_string!("public.url"),ns_string!("NSFilenamesPboardType"),ns_string!("com.apple.pasteboard.promised-file-url"),ns_string!("public.utf8-plain-text")])
        }
        #[unsafe(method_id(pasteboardPropertyListForType:))]
        fn property_list(&self, kind: &NSString) -> Option<Retained<AnyObject>> {
            self.representation(kind)
        }
    }
);

impl BundleWriter {
    fn representation(&self, kind: &NSString) -> Option<Retained<AnyObject>> {
        let url = self.ivars();
        let object = match kind.to_string().as_str() {
            "NSFilenamesPboardType" => NSArray::from_retained_slice(&[url.path()?]).into_super(),
            "public.utf8-plain-text" => url.path()?.into_super(),
            "public.file-url" | "public.url" | "com.apple.pasteboard.promised-file-url" => {
                url.absoluteString()?.into_super()
            }
            _ => return None,
        };
        Some(object.into_super())
    }
    fn new_for_url(url: &NSURL) -> Retained<Self> {
        use objc2::Message;
        let writer = Self::alloc().set_ivars(url.retain());
        // SAFETY: NSObject's initializer preserves the retained file URL.
        unsafe { msg_send![super(writer), init] }
    }
}

define_class!(
    #[unsafe(super(NSImageView, NSControl, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<Retained<NSEvent>>>]
    #[name = "WdropGuideDragIcon"]
    struct DragIcon;
    unsafe impl NSObjectProtocol for DragIcon {}
    impl DragIcon {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _:Option<&NSEvent>)->bool {true}
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event:&NSEvent){
            use objc2::Message;
            self.ivars().replace(Some(event.retain()));
        }
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent){self.ivars().take();}
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self,event:&NSEvent){
            let Some(down)=self.ivars().borrow().clone() else {return};
            let start=down.locationInWindow();
            let end=event.locationInWindow();
            if (start.x-end.x).hypot(start.y-end.y)<=4. {return;}
            self.ivars().take();
            let bundle = NSBundle::mainBundle();
            if !bundle.bundlePath().to_string().ends_with(".app") {return;}
            let writer=BundleWriter::new_for_url(&bundle.bundleURL());
            let item=NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(),ProtocolObject::from_ref(&*writer));
            let Some(icon)=self.image() else {return};
            // SAFETY: NSImage is a supported dragging image for the source view's bounds.
            unsafe {item.setDraggingFrame_contents(self.bounds(),Some(&icon))};
            self.beginDraggingSessionWithItems_event_source(&NSArray::from_slice(&[&*item]),&down,ProtocolObject::from_ref(self));
        }
    }
    unsafe impl NSDraggingSource for DragIcon {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(&self, _: &NSDraggingSession,context:NSDraggingContext) -> NSDragOperation {
            if context == NSDraggingContext::OutsideApplication {NSDragOperation::Copy} else {NSDragOperation::empty()}
        }
        #[unsafe(method(ignoreModifierKeysForDraggingSession:))]
        fn ignore_modifiers(&self,_:&NSDraggingSession)->bool {true}
        #[unsafe(method(draggingSession:willBeginAtPoint:))]
        fn begin_drag(&self,_:&NSDraggingSession,_:NSPoint){
            if let Some(window)=self.window(){window.setIgnoresMouseEvents(true);}
        }
        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn end_drag(&self,_:&NSDraggingSession,_:NSPoint,_:NSDragOperation){
            if let Some(window)=self.window(){window.setIgnoresMouseEvents(false);}
        }
    }
);

use gpui::{BackgroundExecutor, FutureExt};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSFont, NSPanel, NSRunningApplication, NSScreen,
    NSStatusWindowLevel, NSWindowCollectionBehavior, NSWindowStyleMask,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowLayer,
    kCGWindowOwnerPID,
};
use objc2_foundation::{NSDictionary, NSNotification, NSNumber};
use std::time::{Duration, Instant};

fn settings_frame(pid: i32, mtm: MainThreadMarker, size: NSSize) -> Option<NSRect> {
    let screens = NSScreen::screens(mtm);
    let primary = screens.firstObject()?.frame().size.height;
    let info = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    // SAFETY: CoreGraphics returns an array of window dictionaries. CF collections
    // and CFString keys bridge directly to their Foundation counterparts.
    let (windows, owner, layer, bounds): (
        &NSArray<NSDictionary<NSString, AnyObject>>,
        &NSString,
        &NSString,
        &NSString,
    ) = unsafe {
        (
            info.cast_unchecked::<NSDictionary<NSString, AnyObject>>()
                .as_ref(),
            kCGWindowOwnerPID.as_ref(),
            kCGWindowLayer.as_ref(),
            kCGWindowBounds.as_ref(),
        )
    };
    let window = windows
        .iter()
        .filter_map(|window| {
            let number = |key: &NSString| {
                window
                    .objectForKey(key)?
                    .downcast::<NSNumber>()
                    .ok()
                    .map(|n| n.intValue())
            };
            if number(owner)? != pid || number(layer)? != 0 {
                return None;
            }
            let frame = window
                .objectForKey(bounds)?
                .downcast::<NSDictionary>()
                .ok()?;
            let value = |key: &NSString| {
                frame
                    .objectForKey(key)?
                    .downcast::<NSNumber>()
                    .ok()
                    .map(|n| n.doubleValue())
            };
            let size = NSSize::new(value(ns_string!("Width"))?, value(ns_string!("Height"))?);
            if size.width < 320. || size.height < 240. {
                return None;
            }
            Some(NSRect::new(
                NSPoint::new(value(ns_string!("X"))?, value(ns_string!("Y"))?),
                size,
            ))
        })
        .max_by(|a, b| (a.size.width * a.size.height).total_cmp(&(b.size.width * b.size.height)))?;
    let window = appkit_frame(window, primary);
    let center = NSPoint::new(
        window.origin.x + window.size.width / 2.,
        window.origin.y + window.size.height / 2.,
    );
    let screen = screens
        .iter()
        .find(|s| objc2_foundation::NSMouseInRect(center, s.frame(), false))
        .or_else(|| NSScreen::mainScreen(mtm))?;
    Some(card_frame(window, screen.visibleFrame(), size))
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = async_channel::Sender<bool>]
    #[name = "WdropPermissionGuideTarget"]
    struct GuideTarget;
    impl GuideTarget {
        #[unsafe(method(cancel:))]
        fn cancel(&self,_:&NSButton){let _=self.ivars().try_send(true);}
        #[unsafe(method(applicationChanged:))]
        fn changed(&self,_:&NSNotification){let _=self.ivars().try_send(false);}
    }
);

struct Card {
    panel: Retained<NSPanel>,
    target: Retained<GuideTarget>,
    events: async_channel::Receiver<bool>,
}

fn guide_symbol(parent: &NSView, name: &str, x: f64, y: f64, tint: &NSColor) {
    use wdrop_platform_api::SymbolWeight;
    if let Some(image) =
        crate::symbol_assets::image_with_color(name, 15., SymbolWeight::Regular, tint)
    {
        let icon = NSImageView::imageViewWithImage(&image, parent.mtm());
        icon.setImageAlignment(objc2_app_kit::NSImageAlignment::AlignCenter);
        icon.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyDown);
        icon.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(16., 16.)));
        parent.addSubview(&icon);
    }
}

impl Card {
    fn new(
        mtm: MainThreadMarker,
        permission: GuidedPermission,
        title: &str,
        detail: &str,
        close: &str,
    ) -> Self {
        let disk = permission == GuidedPermission::FullDiskAccess;
        let picker = GuidedPermission::uses_app_picker();
        let width = if disk { 400. } else { 350. };
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(width, 84.)),
            NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        panel.setFloatingPanel(true);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        let content = panel.contentView().unwrap();
        use objc2_app_kit::{NSBox, NSBoxType, NSTitlePosition};
        let background = NSBox::initWithFrame(NSBox::alloc(mtm), content.bounds());
        background.setBoxType(NSBoxType::Custom);
        background.setTitlePosition(NSTitlePosition::NoTitle);
        background.setCornerRadius(24.);
        background.setBorderWidth(0.);
        background.setFillColor(&NSColor::windowBackgroundColor());
        content.addSubview(&background);
        let (tx, events) = async_channel::unbounded();
        let target = GuideTarget::alloc(mtm).set_ivars(tx);
        // SAFETY: The card retains its target until its observers are removed.
        let target: Retained<GuideTarget> = unsafe { msg_send![super(target), init] };
        let workspace = NSWorkspace::sharedWorkspace();
        let icon = if picker {
            NSImageView::initWithFrame(
                NSImageView::alloc(mtm),
                NSRect::new(NSPoint::new(14., 18.), NSSize::new(48., 48.)),
            )
        } else {
            guide_symbol(
                &content,
                "arrow.up",
                80.,
                46.,
                &NSColor::controlAccentColor(),
            );
            let icon = DragIcon::alloc(mtm).set_ivars(RefCell::default());
            let frame = NSRect::new(NSPoint::new(14., 14.), NSSize::new(56., 56.));
            // SAFETY: The superclass is an NSImageView with its designated initializer.
            let icon: Retained<DragIcon> = unsafe { msg_send![super(icon),initWithFrame:frame] };
            icon.into_super()
        };
        let image = objc2_app_kit::NSApplication::sharedApplication(mtm)
            .applicationIconImage()
            .unwrap_or_else(|| workspace.iconForFile(&NSBundle::mainBundle().bundlePath()));
        icon.setImage(Some(&image));
        icon.setToolTip(Some(ns_string!("wdrop")));
        content.addSubview(&icon);
        let right = if disk { 322. } else { 312. };
        let left = if picker { 72. } else { 80. };
        for (text, x, bold) in [
            (title, if picker { left } else { 100. }, true),
            (detail, left, false),
        ] {
            let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
            let (y, height) = if bold { (46., 20.) } else { (6., 38.) };
            label.setFrame(NSRect::new(
                NSPoint::new(x, y),
                NSSize::new(right - x, height),
            ));
            if bold {
                label.setFont(Some(&NSFont::boldSystemFontOfSize(13.)));
            } else {
                label.setTextColor(Some(&NSColor::secondaryLabelColor()));
            }
            content.addSubview(&label);
        }
        // SAFETY: Both notifications are delivered on the main thread and the close
        // button sends cancel: to the same live target.
        let button = unsafe {
            for name in [
                NSWorkspaceDidActivateApplicationNotification,
                NSWorkspaceDidTerminateApplicationNotification,
            ] {
                workspace
                    .notificationCenter()
                    .addObserver_selector_name_object(
                        &target,
                        sel!(applicationChanged:),
                        Some(name),
                        None,
                    );
            }
            NSButton::buttonWithTitle_target_action(
                ns_string!(""),
                Some(&target),
                Some(sel!(cancel:)),
                mtm,
            )
        };
        if disk {
            button.setTitle(&NSString::from_str(close));
            button.setFrame(NSRect::new(NSPoint::new(right, 28.), NSSize::new(68., 28.)));
        } else {
            use wdrop_platform_api::SymbolWeight;
            let image = crate::symbol_assets::image_with_color(
                "xmark",
                12.,
                SymbolWeight::Medium,
                &NSColor::labelColor(),
            );
            button.setImage(image.as_deref().map(|i| i.as_ref()));
            button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageOnly);
            button.setBordered(false);
            button.setToolTip(Some(&NSString::from_str(close)));
            button.setFrame(NSRect::new(NSPoint::new(right, 30.), NSSize::new(26., 24.)));
        }
        content.addSubview(&button);
        Self {
            panel,
            target,
            events,
        }
    }

    fn follow(&self, frame: Option<NSRect>) {
        if let Some(frame) = frame {
            if self.panel.frame() != frame {
                self.panel.setFrame_display(frame, true);
            }
            if !self.panel.isVisible() {
                self.panel.orderFrontRegardless();
            }
        } else if self.panel.isVisible() {
            self.panel.orderOut(None);
        }
    }

    fn show_granted(&self, text: &str) {
        let content = self.panel.contentView().unwrap();
        for view in content.subviews().iter().skip(1) {
            view.setHidden(true);
        }
        let label = NSTextField::labelWithString(&NSString::from_str(text), self.panel.mtm());
        label.setTextColor(Some(&NSColor::systemGreenColor()));
        label.setFont(Some(&NSFont::boldSystemFontOfSize(14.)));
        label.sizeToFit();
        let size = label.frame().size;
        let left = (350. - size.width - 22.) / 2.;
        guide_symbol(
            &content,
            "checkmark.circle.fill",
            left,
            34.,
            &NSColor::systemGreenColor(),
        );
        label.setFrameOrigin(NSPoint::new(left + 22., (84. - size.height) / 2.));
        content.addSubview(&label);
    }
}
impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: Remove the observer from the same workspace before releasing it.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver(&self.target)
        };
        self.panel.orderOut(None);
    }
}

impl PlatformCapabilities {
    pub fn hide_welcome(window: &gpui::Window) {
        if let Ok(window) = Self::window(window) {
            let mtm = window.mtm();
            let native = dispatch2::MainThreadBound::new(window, mtm);
            // Avoid synchronous GPUI activation callbacks while handling the click.
            DispatchQueue::main()
                .exec_async(move || native.get_on_main(|window| window.orderOut(None)));
        }
    }

    /// Called on GPUI's foreground executor after the privacy URL opens.
    pub async fn permission_guide(
        permission: GuidedPermission,
        [title, detail, close, success]: [String; 4],
        executor: BackgroundExecutor,
    ) -> GuideOutcome {
        let Some(mtm) = MainThreadMarker::new() else {
            return GuideOutcome::Cancelled;
        };
        let card = Card::new(mtm, permission, &title, &detail, &close);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut guide = Guide::default();
        let mut next_check = Instant::now();
        loop {
            let settings = NSRunningApplication::runningApplicationsWithBundleIdentifier(
                ns_string!("com.apple.systempreferences"),
            )
            .firstObject();
            let state = match &settings {
                None => SettingsState::Absent,
                Some(app) if app.isActive() => SettingsState::Front,
                _ if NSRunningApplication::currentApplication().isActive() => {
                    SettingsState::Returned
                }
                _ => SettingsState::Background,
            };
            let now = Instant::now();
            let trusted = if permission == GuidedPermission::Accessibility
                && (now >= next_check || state != SettingsState::Front)
            {
                next_check = now + Duration::from_millis(500);
                Self::accessibility_is_trusted()
            } else {
                false
            };
            let event = match guide.update(state, trusted, now >= deadline) {
                GuideAction::Finish(granted) => {
                    if granted && card.panel.isVisible() {
                        card.show_granted(&success);
                        let _ = card
                            .events
                            .recv()
                            .with_timeout(Duration::from_millis(1200), &executor)
                            .await;
                    }
                    return if granted {
                        GuideOutcome::Granted
                    } else {
                        GuideOutcome::Cancelled
                    };
                }
                GuideAction::WaitForActivation => {
                    card.follow(None);
                    // No timer, frame queries, or permission checks while another app is active.
                    card.events.recv().await
                }
                action => {
                    let frame = settings.filter(|app| app.isActive()).and_then(|app| {
                        settings_frame(app.processIdentifier(), mtm, card.panel.frame().size)
                    });
                    card.follow(frame);
                    if frame.is_none() && now >= deadline {
                        return GuideOutcome::Cancelled;
                    }
                    let delay = if action == GuideAction::Follow && frame.is_some() {
                        50
                    } else {
                        250
                    };
                    let Ok(event) = card
                        .events
                        .recv()
                        .with_timeout(Duration::from_millis(delay), &executor)
                        .await
                    else {
                        continue;
                    };
                    event
                }
            };
            if !matches!(event, Ok(false)) {
                return permission.dismissed();
            }
        }
    }
}
