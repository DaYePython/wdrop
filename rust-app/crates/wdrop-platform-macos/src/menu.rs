use crate::PlatformCapabilities;
use crate::management::panel;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{NSEvent, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSPoint, NSString, ns_string};
use std::cell::Cell;

pub use wdrop_platform_api::MenuEntry;
pub type MenuAnchor = NSPoint;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<usize>>]
    #[name = "WdropRustMenuSelection"]
    struct Selection;

    impl Selection {
        #[unsafe(method(selectEntry:))]
        fn select_entry(&self, item: &NSMenuItem) {
            self.ivars().set(Some(item.tag() as usize));
        }
    }
);

fn build<T>(
    entries: Vec<MenuEntry<T>>,
    target: &Selection,
    values: &mut Vec<T>,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(target.mtm());
    for entry in entries {
        match entry {
            MenuEntry::Separator => menu.addItem(&NSMenuItem::separatorItem(target.mtm())),
            MenuEntry::Section(title) => menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
                &NSString::from_str(&title),
                target.mtm(),
            )),
            MenuEntry::Item(title, value, checked) => {
                // SAFETY: The selection target implements this action and outlives the entire popup.
                let item = unsafe {
                    let item = menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(&title),
                        Some(sel!(selectEntry:)),
                        ns_string!(""),
                    );
                    item.setTarget(Some(target));
                    item
                };
                item.setTag(values.len() as isize);
                item.setState(checked.into());
                values.push(value);
            }
            MenuEntry::Submenu(title, children) => {
                // SAFETY: A submenu parent has no action or target of its own.
                let item = unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(&title),
                        None,
                        ns_string!(""),
                    )
                };
                item.setSubmenu(Some(&build(children, target, values)));
            }
        }
    }
    menu
}

impl PlatformCapabilities {
    pub async fn popup<T: Send + 'static>(entries: Vec<MenuEntry<T>>) -> Option<T> {
        Self::show_menu(entries, None, None).await
    }

    pub async fn popup_picker<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
        selected: Option<usize>,
        anchor: Option<MenuAnchor>,
    ) -> Option<T> {
        Self::show_menu_at(entries, anchor, selected, false).await
    }

    /// Convert GPUI's top-left view coordinates to AppKit screen points before menu tracking starts.
    pub fn menu_anchor(
        window: &gpui::Window,
        position: gpui::Point<gpui::Pixels>,
    ) -> Option<NSPoint> {
        let view = Self::view(window).ok()?;
        let bounds = view.bounds();
        let x = f32::from(position.x) as f64;
        let y = f32::from(position.y) as f64;
        let local = NSPoint::new(
            bounds.origin.x + x,
            bounds.origin.y
                + if view.isFlipped() {
                    y
                } else {
                    bounds.size.height - y
                },
        );
        Some(
            view.window()?
                .convertPointToScreen(view.convertPoint_toView(local, None)),
        )
    }

    pub async fn popup_above<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
        anchor: NSPoint,
    ) -> Option<T> {
        Self::show_menu(entries, Some(anchor), None).await
    }

    async fn show_menu<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
        bottom_left: Option<NSPoint>,
        selected: Option<usize>,
    ) -> Option<T> {
        Self::show_menu_at(entries, bottom_left, selected, true).await
    }

    async fn show_menu_at<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
        anchor: Option<NSPoint>,
        selected: Option<usize>,
        above: bool,
    ) -> Option<T> {
        panel(move |mtm: MainThreadMarker| {
            let target = Selection::alloc(mtm).set_ivars(Cell::new(None));
            // SAFETY: NSObject initialization preserves the initialized selection cell.
            let target: Retained<Selection> = unsafe { msg_send![super(target), init] };
            let mut values = Vec::new();
            let menu = build(entries, &target, &mut values);
            #[cfg(feature = "native-smoke")]
            smoke::drive_if_requested(&menu);
            // AppKit positions the first row below a five-point top inset.
            const TOP_INSET: f64 = 5.;
            let positioned = selected
                .filter(|&index| (index as isize) < menu.numberOfItems())
                .and_then(|index| menu.itemAtIndex(index as isize));
            let (item, top_left) = match anchor {
                Some(anchor) if above => (
                    None,
                    NSPoint::new(anchor.x, anchor.y + menu.size().height - TOP_INSET),
                ),
                Some(anchor) => (positioned.as_deref(), anchor),
                None => (None, NSEvent::mouseLocation()),
            };
            menu.popUpMenuPositioningItem_atLocation_inView(item, top_left, None);
            target.ivars().get().map(|index| values.swap_remove(index))
        })
        .await
        .flatten()
    }
}

#[cfg(feature = "native-smoke")]
mod smoke {
    use super::*;
    use block2::RcBlock;
    use dispatch2::MainThreadBound;
    use objc2_app_kit::{NSApplication, NSEventTrackingRunLoopMode, NSWindow};
    use objc2_foundation::{NSRunLoop, NSTimer};
    use std::ptr::NonNull;

    struct Request {
        title: &'static str,
        measured: async_channel::Sender<NSPoint>,
        inspect: Box<dyn Fn(&NSWindow)>,
    }

    thread_local! {
        static NEXT: Cell<Option<Request>> = const { Cell::new(None) };
    }

    impl PlatformCapabilities {
        pub fn select_next_menu_item(
            title: &'static str,
            inspect: impl Fn(&NSWindow) + 'static,
        ) -> async_channel::Receiver<NSPoint> {
            let (measured, receiver) = async_channel::bounded(1);
            NEXT.set(Some(Request {
                title,
                measured,
                inspect: Box::new(inspect),
            }));
            receiver
        }
    }

    pub(super) fn drive_if_requested(menu: &Retained<NSMenu>) {
        let Some(request) = NEXT.take() else { return };
        let menu = MainThreadBound::new(menu.clone(), menu.mtm());
        let select = RcBlock::new(move |_: NonNull<NSTimer>| {
            let mtm = MainThreadMarker::new().unwrap();
            let menu = menu.get(mtm);
            let size = menu.size();
            let windows = NSApplication::sharedApplication(mtm).windows();
            if let Some(window) = windows
                .iter()
                .find(|w| w.isVisible() && w.frame().size == size)
            {
                (request.inspect)(&window);
                let _ = request.measured.try_send(window.frame().origin);
            }
            let index = menu.indexOfItemWithTitle(&NSString::from_str(request.title));
            if index >= 0 {
                menu.performActionForItemAtIndex(index);
            }
            menu.cancelTrackingWithoutAnimation();
        });
        // SAFETY: The main run loop fires the timer once during AppKit menu tracking.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(0.2, false, &select);
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSEventTrackingRunLoopMode);
        }
    }
}
