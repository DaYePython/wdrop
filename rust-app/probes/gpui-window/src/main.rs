use gpui::{
    App, Application, Bounds, Context, Render, Window, WindowBounds, WindowKind, WindowOptions,
    div, prelude::*, px, rgb, size,
};

struct Probe;

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .items_center()
            .justify_center()
            .size_full()
            .bg(rgb(0x252934))
            .text_color(rgb(0xf4f5f7))
            .child("wdrop GPUI nonactivating panel probe")
            .child("WindowKind::PopUp + makeKeyAndOrderFront")
            .child("Return focus to the other app and check the process log")
    }
}

fn main() {
    Application::new().run(|cx: &mut App| {
        #[cfg(target_os = "macos")]
        log_activation_state("before open_window");

        let bounds = Bounds::centered(None, size(px(520.0), px(240.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                show: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                ..Default::default()
            },
            |window, cx| {
                #[cfg(target_os = "macos")]
                if let Err(error) = configure_panel(window) {
                    eprintln!("Could not configure the GPUI NSPanel: {error}");
                }
                cx.new(|_| Probe)
            },
        )
        .unwrap();
        let async_app = cx.to_async();
        cx.spawn(async move |_| {
            gpui::Timer::after(std::time::Duration::from_secs(2)).await;
            let _ = async_app.update(|_| {
                #[cfg(target_os = "macos")]
                log_activation_state("2 seconds after window creation");
            });
        })
        .detach();
    });
}

#[cfg(target_os = "macos")]
fn configure_panel(window: &Window) -> Result<(), String> {
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSApplication, NSStatusWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior,
        NSWindowStyleMask, NSWindowTitleVisibility,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ptr::NonNull;

    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let view_ptr = match handle.as_raw() {
        RawWindowHandle::AppKit(handle) => handle.ns_view,
        other => return Err(format!("expected AppKit window handle, got {other:?}")),
    };
    let view_ptr = NonNull::new(view_ptr.as_ptr().cast())
        .ok_or_else(|| "GPUI returned a null AppKit view".to_owned())?;

    // SAFETY: GPUI owns the NSView for this window. Retain it while querying its NSWindow.
    let view: Retained<NSView> = unsafe { Retained::retain(view_ptr.as_ptr()) }
        .ok_or_else(|| "could not retain GPUI NSView".to_owned())?;
    let ns_window: Retained<NSWindow> = view
        .window()
        .ok_or_else(|| "GPUI NSView is not attached to an NSWindow yet".to_owned())?;

    let original_style = ns_window.styleMask();
    let panel_style = original_style
        & !NSWindowStyleMask::Titled
        & !NSWindowStyleMask::Closable
        & !NSWindowStyleMask::FullSizeContentView;
    ns_window.setStyleMask(panel_style);
    ns_window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    ns_window.setTitlebarAppearsTransparent(true);
    ns_window.setLevel(NSStatusWindowLevel);
    ns_window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    ns_window.setHidesOnDeactivate(false);
    ns_window.setMovable(false);

    let main_thread = unsafe { objc2::MainThreadMarker::new_unchecked() };
    let app = NSApplication::sharedApplication(main_thread);
    let before_key = ns_window.isKeyWindow();
    log_activation_state("before direct makeKeyAndOrderFront");
    ns_window.makeKeyAndOrderFront(None);
    let after_key = ns_window.isKeyWindow();
    log_activation_state("immediately after direct makeKeyAndOrderFront");
    drop(app);

    println!(
        "window style: original={original_style:?}, after={:?}",
        ns_window.styleMask()
    );
    println!("window key state: before={before_key}, after={after_key}");
    log_activation_state("after makeKeyAndOrderFront in root callback");
    Ok(())
}

#[cfg(target_os = "macos")]
fn log_activation_state(label: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSRunningApplication, NSWorkspace};

    let main_thread = unsafe { MainThreadMarker::new_unchecked() };
    let app = NSApplication::sharedApplication(main_thread);
    let workspace = NSWorkspace::sharedWorkspace();
    let frontmost = workspace.frontmostApplication();
    let current = NSRunningApplication::currentApplication();
    let current_pid = current.processIdentifier();
    let frontmost_bundle_id = frontmost
        .as_ref()
        .and_then(|application| application.bundleIdentifier())
        .map(|identifier| identifier.to_string());
    let frontmost_pid = frontmost
        .as_ref()
        .map(|application| application.processIdentifier());
    let frontmost_is_probe = frontmost_pid == Some(current_pid);

    println!(
        "activation state ({label}): app_active={}, frontmost_bundle_id={frontmost_bundle_id:?}, frontmost_pid={frontmost_pid:?}, probe_pid={current_pid}, frontmost_is_probe={frontmost_is_probe}",
        app.isActive()
    );
}
