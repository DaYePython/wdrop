use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSEvent, NSScreen, NSStatusWindowLevel, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSDate, NSLocale, NSMouseInRect, NSRect,
    NSRelativeDateTimeFormatter, NSRelativeDateTimeFormatterStyle,
    NSRelativeDateTimeFormatterUnitsStyle, NSString, ns_string,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformCapabilities;

thread_local! {
    static PRESENTATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl PlatformCapabilities {
    pub fn prefers_reduced_motion() -> bool {
        objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }

    /// An asynchronous import may finish after the Sheet was hidden and reopened.
    pub fn sheet_presentation() -> u64 {
        PRESENTATION.get()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WindowPlacement {
    pub primary: NSRect,
    pub target: NSRect,
}
impl WindowPlacement {
    pub fn under_pointer() -> Option<Self> {
        let (primary, target) = screen_frames()?;
        Some(Self { primary, target })
    }
    pub fn sheet_frame(self, height: f32) -> NSRect {
        sheet_frame(self.target, height)
    }
    pub fn display_bounds(self) -> gpui::Bounds<gpui::Pixels> {
        display_bounds(self.primary, self.target)
    }
}
impl PlatformCapabilities {
    /// Full pointer screen in logical points relative to the primary screen's top left.
    /// Use with GPUI 0.2.2's default `display_id: None` and anchor the Sheet at `bounds.bottom()`.
    pub fn sheet_display_bounds() -> Option<gpui::Bounds<gpui::Pixels>> {
        Some(WindowPlacement::under_pointer()?.display_bounds())
    }

    /// Present on the pointer screen at the next main-queue turn, including the first presentation.
    pub fn show_sheet(window: &gpui::Window, height: f32) -> Result<(), String> {
        let screen =
            WindowPlacement::under_pointer().ok_or("No display is available for the Sheet")?;
        let frame = screen.sheet_frame(height);
        PRESENTATION.set(Self::sheet_presentation().wrapping_add(1));
        update_sheet(window, move |panel, view| {
            Self::configure_sheet_window(panel);
            panel.setIgnoresMouseEvents(false);
            panel.setAlphaValue(1.);
            panel.setFrame_display(frame, false);
            panel.makeKeyAndOrderFront(None);
            // Changing the window style can leave the panel itself as first responder.
            // GPUI's content view owns the NSTextInputClient for text and IME events.
            panel.makeFirstResponder(Some(view));
        })
    }

    /// Hide without disposing the GPUI view, so the same panel can be presented again.
    pub fn hide_sheet(window: &gpui::Window) -> Result<(), String> {
        Self::begin_sheet_dismissal(window)?;
        Self::finish_sheet_dismissal(window)
    }

    pub fn begin_sheet_dismissal(window: &gpui::Window) -> Result<(), String> {
        PRESENTATION.set(Self::sheet_presentation().wrapping_add(1));
        Self::end_sheet_drop(window);
        update_sheet(window, |panel, _| {
            panel.setIgnoresMouseEvents(true);
            if panel.isKeyWindow() {
                let app = NSApplication::sharedApplication(panel.mtm());
                let external = objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .frontmostApplication()
                    .is_some_and(|target| target.processIdentifier() != std::process::id() as i32);
                if external {
                    app.deactivate();
                } else if let Some(main) = app.mainWindow()
                    && &*main != panel
                {
                    main.makeKeyWindow();
                }
            }
        })
    }

    pub fn finish_sheet_dismissal(window: &gpui::Window) -> Result<(), String> {
        update_sheet(window, |panel, _| {
            panel.orderOut(None);
            panel.setIgnoresMouseEvents(false);
        })
    }

    /// Swift ItemCard's `.relative(presentation: .named)`, with both dates in Unix seconds.
    pub fn relative_time(created_at_seconds: f64, now_seconds: f64, chinese: bool) -> String {
        thread_local! {
            static ENGLISH: Retained<NSRelativeDateTimeFormatter> = relative_formatter(ns_string!("en"));
            static CHINESE: Retained<NSRelativeDateTimeFormatter> = relative_formatter(ns_string!("zh-Hans"));
        }
        let formatter = if chinese { &CHINESE } else { &ENGLISH };
        formatter.with(|formatter| {
            let created = NSDate::dateWithTimeIntervalSince1970(created_at_seconds);
            let now = NSDate::dateWithTimeIntervalSince1970(now_seconds);
            formatter
                .localizedStringForDate_relativeToDate(&created, &now)
                .to_string()
        })
    }

    /// Returns GPUI's backing NSWindow. Create the GPUI window with `WindowKind::PopUp`
    /// so GPUI uses an NSPanel with AppKit's nonactivating style bit.
    pub fn window(window: &gpui::Window) -> Result<Retained<NSWindow>, String> {
        Self::view(window)?
            .window()
            .ok_or_else(|| "GPUI view is not attached to a window".to_owned())
    }

    pub(crate) fn view(window: &gpui::Window) -> Result<Retained<NSView>, String> {
        let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
        let view_ptr = match handle.as_raw() {
            RawWindowHandle::AppKit(handle) => handle.ns_view,
            other => return Err(format!("expected AppKit window handle, got {other:?}")),
        };
        let view_ptr = view_ptr.as_ptr().cast::<NSView>();

        // SAFETY: GPUI owns this NSView for the lifetime of its window. Retain it while accessing
        // its attached NSWindow.
        let view: Retained<NSView> = unsafe { Retained::retain(view_ptr) }
            .ok_or_else(|| "could not retain GPUI NSView".to_owned())?;
        Ok(view)
    }

    /// Applies the floating Sheet's level and workspace behavior to the GPUI-created panel.
    pub fn configure_sheet_window(window: &NSWindow) {
        let panel_style = window.styleMask()
            & !NSWindowStyleMask::Titled
            & !NSWindowStyleMask::Closable
            & !NSWindowStyleMask::FullSizeContentView;
        window.setStyleMask(panel_style);
        if let Some(panel) = window.downcast_ref::<objc2_app_kit::NSPanel>() {
            panel.setFloatingPanel(true);
        }
        window.setHasShadow(false);
        window.setOpaque(false);
        window.setLevel(NSStatusWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setHidesOnDeactivate(false);
        window.setMovable(false);
    }

    /// Gives the panel keyboard focus without explicitly activating the application.
    pub fn make_sheet_key(window: &NSWindow) {
        window.makeKeyWindow();
    }

    pub fn is_application_active() -> bool {
        let Some(main_thread) = MainThreadMarker::new() else {
            return false;
        };
        NSApplication::sharedApplication(main_thread).isActive()
    }

    /// Returns true when macOS launched the app bundle automatically as a Login Item (`SMAppService`).
    pub fn launched_at_login() -> bool {
        if MainThreadMarker::new().is_none() {
            return false;
        }
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let Some(event) = manager.currentAppleEvent() else {
            return false;
        };
        is_login_item_open_event(&event)
    }
}

fn is_login_item_open_event(event: &NSAppleEventDescriptor) -> bool {
    const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
    const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
    const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
    const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");

    // SAFETY: Standard NSAppleEventDescriptor selectors available on all macOS releases.
    unsafe {
        let class: u32 = msg_send![event, eventClass];
        let id: u32 = msg_send![event, eventID];
        if class != CORE_EVENT_CLASS || id != OPEN_APPLICATION {
            return false;
        }
        let prop: Option<Retained<NSAppleEventDescriptor>> =
            msg_send![event, paramDescriptorForKeyword: PROP_DATA];
        prop.is_some_and(|descriptor| descriptor.enumCodeValue() == LAUNCHED_AS_LOGIN_ITEM)
    }
}

fn relative_formatter(language: &NSString) -> Retained<NSRelativeDateTimeFormatter> {
    let formatter = NSRelativeDateTimeFormatter::new();
    formatter.setDateTimeStyle(NSRelativeDateTimeFormatterStyle::Named);
    formatter.setUnitsStyle(NSRelativeDateTimeFormatterUnitsStyle::Full);
    formatter.setLocale(Some(&NSLocale::localeWithLocaleIdentifier(language)));
    formatter
}

// AppKit can synchronously re-enter GPUI's resize and frame callbacks. Run after the
// current window update releases its borrow, in the same FIFO queue for show and hide.
fn update_sheet(
    window: &gpui::Window,
    update: impl FnOnce(&NSWindow, &NSView) + Send + 'static,
) -> Result<(), String> {
    let view = PlatformCapabilities::view(window)?;
    let main_thread = view.mtm();
    let view = MainThreadBound::new(view, main_thread);
    DispatchQueue::main().exec_async(move || {
        view.get_on_main(|view| {
            // GPUI clears the delegate on window disposal before closing the native window.
            if let Some(panel) = view.window()
                && panel.delegate().is_some()
            {
                update(&panel, view);
            }
        });
    });
    Ok(())
}

fn screen_frames() -> Option<(NSRect, NSRect)> {
    let main_thread = MainThreadMarker::new()?;
    let screens = NSScreen::screens(main_thread);
    let primary = screens.firstObject()?.frame();
    let mouse = NSEvent::mouseLocation();
    let target = screens
        .iter()
        .find(|screen| NSMouseInRect(mouse, screen.frame(), false))
        .or_else(|| NSScreen::mainScreen(main_thread))?;
    Some((primary, target.frame()))
}

fn sheet_frame(mut screen: NSRect, height: f32) -> NSRect {
    // AppKit's bottom-left origin places the Sheet over the Dock on every display.
    screen.size.height = f64::from(height);
    screen
}

fn display_bounds(primary: NSRect, target: NSRect) -> gpui::Bounds<gpui::Pixels> {
    use gpui::{Bounds, point, px, size};
    let x = target.origin.x - primary.origin.x;
    let y = primary.origin.y + primary.size.height - target.origin.y - target.size.height;
    Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px(target.size.width as f32), px(target.size.height as f32)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    use objc2_foundation::{NSPoint, NSSize};

    #[test]
    fn native_sheet_uses_full_width_and_bottom_of_the_selected_screen() {
        let screen = NSRect::new(NSPoint::new(-1440., -150.), NSSize::new(1440., 900.));
        let frame = sheet_frame(screen, 316.);
        assert_eq!(frame.origin, NSPoint::new(-1440., -150.));
        assert_eq!(frame.size, NSSize::new(1440., 316.));
    }

    #[test]
    fn relative_time_uses_named_dates_and_full_units_in_both_languages() {
        let now = 1_800_000_000.;
        for (offset, english, chinese) in [
            (0., "now", "现在"),
            (-22., "22 seconds ago", "22秒钟前"),
            (-86_400., "yesterday", "昨天"),
            (86_400., "tomorrow", "明天"),
        ] {
            assert_eq!(
                PlatformCapabilities::relative_time(now + offset, now, false),
                english
            );
            assert_eq!(
                PlatformCapabilities::relative_time(now + offset, now, true),
                chinese
            );
        }
    }

    #[test]
    fn pointer_screen_bottom_edges_use_primary_top_left_coordinates() {
        let primary = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1920., 1080.));
        let secondary = NSSize::new(1440., 900.);
        let upper = NSRect::new(NSPoint::new(320., 1080.), secondary);
        let left = NSRect::new(NSPoint::new(-1440., -150.), secondary);
        assert_eq!(display_bounds(primary, primary).bottom(), px(1080.));
        assert_eq!(
            display_bounds(primary, upper).origin,
            point(px(320.), px(-900.))
        );
        assert_eq!(display_bounds(primary, upper).bottom(), px(0.));
        assert_eq!(
            display_bounds(primary, left).origin,
            point(px(-1440.), px(330.))
        );
        assert_eq!(display_bounds(primary, left).bottom(), px(1230.));
    }

    #[test]
    fn detects_login_item_open_application_apple_events() {
        let open_event = || -> Retained<NSAppleEventDescriptor> {
            unsafe {
                msg_send![
                    objc2::class!(NSAppleEventDescriptor),
                    appleEventWithEventClass: u32::from_be_bytes(*b"aevt"),
                    eventID: u32::from_be_bytes(*b"oapp"),
                    targetDescriptor: Option::<&NSAppleEventDescriptor>::None,
                    returnID: -1i16,
                    transactionID: 0i32
                ]
            }
        };
        let regular = open_event();
        assert!(!is_login_item_open_event(&regular));

        let login = open_event();
        let prop = NSAppleEventDescriptor::descriptorWithEnumCode(u32::from_be_bytes(*b"lgit"));
        unsafe {
            let _: () = msg_send![
                &*login,
                setParamDescriptor: &*prop,
                forKeyword: u32::from_be_bytes(*b"prdt")
            ];
        }
        assert!(is_login_item_open_event(&login));

        let reopen: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![
                objc2::class!(NSAppleEventDescriptor),
                appleEventWithEventClass: u32::from_be_bytes(*b"aevt"),
                eventID: u32::from_be_bytes(*b"rapp"),
                targetDescriptor: Option::<&NSAppleEventDescriptor>::None,
                returnID: -1i16,
                transactionID: 0i32
            ]
        };
        unsafe {
            let _: () = msg_send![
                &*reopen,
                setParamDescriptor: &*prop,
                forKeyword: u32::from_be_bytes(*b"prdt")
            ];
        }
        assert!(!is_login_item_open_event(&reopen));
    }
}
