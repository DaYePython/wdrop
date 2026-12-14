use crate::PlatformCapabilities;
use crate::management::panel;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{NSEvent, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString, ns_string};
use std::cell::Cell;

pub enum MenuEntry<T> {
    Item(String, T, bool),
    Submenu(String, Vec<Self>),
    Separator,
}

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
        panel(move |mtm: MainThreadMarker| {
            let target = Selection::alloc(mtm).set_ivars(Cell::new(None));
            // SAFETY: NSObject initialization preserves the initialized selection cell.
            let target: Retained<Selection> = unsafe { msg_send![super(target), init] };
            let mut values = Vec::new();
            let menu = build(entries, &target, &mut values);
            menu.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
            target.ivars().get().map(|index| values.swap_remove(index))
        })
        .await
        .flatten()
    }
}
