use super::*;
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSAutoresizingMaskOptions as Mask,
    NSResponder, NSView,
};
use objc2_foundation::NSRect;

#[path = "targets.rs"]
mod targets;
use targets::Target;

use wdrop_platform_api::DropCollection as Collection;

struct Session {
    hover: Hover,
    collections: Vec<Collection>,
    active: Option<(Target, StorageMode)>,
}

struct SheetState {
    destination: Retained<NativeDestination>,
    collections: Box<dyn Fn() -> Vec<Collection>>,
    session: RefCell<Option<Session>>,
    overlay: RefCell<Option<Retained<NSView>>>,
    indicator: Cell<Option<NSRect>>,
    shake: Cell<Option<u64>>,
    accepted: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SheetState]
    #[name = "WdropSheetDropView"]
    struct SheetDropView;
    impl SheetDropView {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, info: &AnyObject) -> NSDragOperation {
            let Some(board) = external_board(info) else { return NSDragOperation::empty() };
            let hover = Hover::read(&board);
            if !hover.supported { return NSDragOperation::empty() }
            self.begin(hover);
            self.update_drag(info)
        }
        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, info: &AnyObject) -> NSDragOperation { self.update_drag(info) }
        #[unsafe(method(draggingExited:))]
        fn exited(&self, _info: Option<&AnyObject>) {
            if self.ivars().shake.get() == Some(PlatformCapabilities::sheet_presentation()) {
                self.select(None);
            } else {
                self.end();
            }
        }
        #[unsafe(method(prepareForDragOperation:))]
        fn prepare(&self, info: &AnyObject) -> bool { !self.update_drag(info).is_empty() }
        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &AnyObject) -> bool {
            let accepted = self.accept(info);
            self.ivars().accepted.set(accepted);
            self.end();
            accepted
        }
    }
);

impl SheetDropView {
    fn begin(&self, hover: Hover) {
        let state = self.ivars();
        state.session.replace(Some(Session {
            hover,
            collections: (state.collections)(),
            active: None,
        }));
        self.render_targets();
    }

    fn end(&self) {
        self.ivars().session.take();
        self.ivars().indicator.set(None);
        if let Some(overlay) = self.ivars().overlay.take() {
            NSAnimationContext::beginGrouping();
            let context = NSAnimationContext::currentContext();
            context.setDuration(0.16);
            overlay.animator().setAlphaValue(0.);
            let remove = block2::RcBlock::new(move || overlay.removeFromSuperview());
            context.setCompletionHandler(Some(&remove));
            NSAnimationContext::endGrouping();
        }
    }

    fn select(&self, active: Option<(Target, StorageMode)>) {
        {
            let mut session = self.ivars().session.borrow_mut();
            let Some(session) = session.as_mut() else {
                return;
            };
            if session.active == active {
                return;
            }
            session.active = active;
        }
        self.render_targets();
    }

    fn target(&self, info: &AnyObject) -> Option<Target> {
        // SAFETY: AppKit supplies an NSDraggingInfo with window coordinates.
        let point: NSPoint = unsafe { msg_send![info, draggingLocation] };
        let local = self.convertPoint_fromView(point, None);
        let session = self.ivars().session.borrow();
        targets::frames(self.bounds().size, &session.as_ref()?.collections)
            .find(|(_, frame)| objc2_foundation::NSMouseInRect(local, *frame, false))
            .map(|(target, _)| target)
    }

    fn update_drag(&self, info: &AnyObject) -> NSDragOperation {
        let Some(target) = self.target(info) else {
            self.select(None);
            return NSDragOperation::empty();
        };
        let files = self
            .ivars()
            .session
            .borrow()
            .as_ref()
            .is_some_and(|s| s.hover.files > 0);
        let (_, mode) = destination(files, target.zone(), NSEvent::modifierFlags_class());
        self.select(Some((target, mode)));
        allowed_operation(info, mode)
    }

    fn accept(&self, info: &AnyObject) -> bool {
        let (Some(board), Some(target)) = (external_board(info), self.target(info)) else {
            return false;
        };
        let Some(session) = self.ivars().session.take() else {
            return false;
        };
        self.ivars().destination.ivars().receive(
            &board,
            &session.hover,
            target.zone(),
            target.collection(),
            true,
            NSEvent::modifierFlags_class(),
        )
    }
}

impl StatusItem {
    pub fn attach_drop_receiver(
        &self,
        window: &gpui::Window,
        collections: impl Fn() -> Vec<Collection> + 'static,
    ) -> Result<(), String> {
        let view = PlatformCapabilities::view(window)?;
        self.install_sheet_drops(&view, collections);
        if receiver(&view).is_none() {
            return Err("Sheet drop view is not attached".into());
        }
        // GPUI registers legacy filenames at window level. Let this view handle
        // the entire drag, including the transition between Shelf and Library.
        PlatformCapabilities::window(window)?.unregisterDraggedTypes();
        Ok(())
    }

    /// Wrap only the drawing view. GPUI retains its panel delegate and first responder.
    pub fn install_sheet_drops(
        &self,
        content: &NSView,
        collections: impl Fn() -> Vec<Collection> + 'static,
    ) {
        // SAFETY: GPUI retains the attached parent throughout installation.
        let (Some(destination), Some(parent)) = (&self.destination, unsafe { content.superview() })
        else {
            return;
        };
        let frame = content.frame();
        let wrapper = SheetDropView::alloc(content.mtm()).set_ivars(SheetState {
            destination: destination.clone(),
            collections: Box::new(collections),
            session: RefCell::default(),
            overlay: RefCell::default(),
            indicator: Cell::new(None),
            shake: Cell::new(None),
            accepted: Cell::new(false),
        });
        // SAFETY: NSView's designated initializer takes the frame in parent coordinates.
        let wrapper: Retained<SheetDropView> =
            unsafe { msg_send![super(wrapper), initWithFrame: frame] };
        wrapper.setAutoresizingMask(Mask::ViewWidthSizable | Mask::ViewHeightSizable);
        wrapper.registerForDraggedTypes(&types());
        let window = content.window().filter(|window| {
            window
                .firstResponder()
                .is_some_and(|responder| std::ptr::eq(&*responder, content as &NSResponder))
        });
        parent.replaceSubview_with(content, &wrapper);
        content.setFrame(wrapper.bounds());
        wrapper.addSubview(content);
        if let Some(window) = window {
            window.makeFirstResponder(Some(content));
        }
    }
}

fn receiver(content: &NSView) -> Option<Retained<SheetDropView>> {
    // SAFETY: GPUI owns the attached view hierarchy on the main thread.
    unsafe { content.superview() }?.downcast().ok()
}

impl PlatformCapabilities {
    #[cfg(feature = "native-smoke")]
    pub fn show_fixture_drop(window: &gpui::Window) {
        Self::begin_shake_drop(
            window,
            Hover {
                files: 1,
                supported: true,
                name: Some("Finder".into()),
                ..Default::default()
            },
        );
    }

    pub fn begin_shake_drop(window: &gpui::Window, hover: Hover) {
        let Some(view) = Self::view(window)
            .ok()
            .and_then(|content| receiver(&content))
        else {
            return;
        };
        view.ivars().shake.set(Some(Self::sheet_presentation()));
        view.ivars().accepted.set(false);
        if hover.supported {
            view.begin(hover);
        }
    }

    pub fn shake_drop_accepted(window: &gpui::Window) -> Option<bool> {
        let content = Self::view(window).ok()?;
        let view = receiver(&content)?;
        (view.ivars().shake.get() == Some(Self::sheet_presentation()))
            .then(|| view.ivars().accepted.get())
    }

    pub fn end_sheet_drop(window: &gpui::Window) {
        if let Some(view) = Self::view(window)
            .ok()
            .and_then(|content| receiver(&content))
        {
            view.ivars().shake.set(None);
            view.end();
        }
    }
}
