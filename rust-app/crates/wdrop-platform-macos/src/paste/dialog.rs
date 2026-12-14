use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSEventModifierFlags, NSPanel, NSStatusWindowLevel, NSTextField,
    NSTextView, NSView, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize, NSString, ns_string};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = async_channel::Sender<bool>]
    #[name = "WdropRustSheetDialogTarget"]
    struct Target;
    impl Target {
        #[unsafe(method(respond:))]
        fn respond(&self, sender: &NSButton) {
            let _ = self.ivars().try_send(sender.tag() == 1);
        }
    }
);

/// Nonactivating so the paste destination retains its original insertion point.
/// Dropping the pending Sheet task also dismisses its dialog.
pub struct SheetDialog {
    panel: Retained<NSPanel>,
    _target: Retained<Target>,
    response: async_channel::Receiver<bool>,
}

impl SheetDialog {
    pub fn new(title: &str, confirm: &str, cancel: &str, height: f64) -> Self {
        let mtm = MainThreadMarker::new().unwrap();
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(480., height)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str(title));
        panel.setLevel(NSStatusWindowLevel + 1);
        panel.setHidesOnDeactivate(false);
        panel.center();
        let (tx, response) = async_channel::bounded(1);
        let target = Target::alloc(mtm).set_ivars(tx);
        // SAFETY: NSObject initialization keeps the initialized channel alive.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let content = panel.contentView().unwrap();
        for (label, tag, key, x) in [
            (confirm, 1, ns_string!("\r"), 344.),
            (cancel, 0, ns_string!("\u{1b}"), 220.),
        ] {
            // SAFETY: Both buttons send respond: to the retained target.
            let button = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(label),
                    Some(&target),
                    Some(sel!(respond:)),
                    mtm,
                )
            };
            button.setTag(tag);
            button.setFrame(NSRect::new(NSPoint::new(x, 12.), NSSize::new(120., 32.)));
            button.setKeyEquivalent(key);
            content.addSubview(&button);
        }
        Self {
            panel,
            _target: target,
            response,
        }
    }

    pub fn add(&self, view: &NSView, focus: bool) {
        self.panel.contentView().unwrap().addSubview(view);
        if focus {
            self.panel.setInitialFirstResponder(Some(view));
        }
    }

    pub async fn ask(self) -> bool {
        self.panel.makeKeyAndOrderFront(None);
        self.response.recv().await.unwrap_or(false)
    }

    pub async fn edit(
        title: &str,
        confirm: &str,
        cancel: &str,
        placeholder: &str,
        name: &str,
        text: Option<&str>,
        warning: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        let height = if text.is_some() { 378. } else { 108. };
        let dialog = Self::new(title, confirm, cancel, height);
        let mtm = dialog.panel.mtm();
        let field = NSTextField::textFieldWithString(&NSString::from_str(name), mtm);
        field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
        field.setFrame(NSRect::new(
            NSPoint::new(20., height - 44.),
            NSSize::new(440., 26.),
        ));
        dialog.add(&field, true);
        let mut editor = None;
        if let Some(text) = text {
            let scroll = NSTextView::scrollableTextView(mtm);
            scroll.setFrame(NSRect::new(NSPoint::new(20., 82.), NSSize::new(440., 240.)));
            let view = scroll.documentView()?.downcast::<NSTextView>().ok()?;
            view.setRichText(false);
            view.setAllowsUndo(true);
            view.setTextContainerInset(NSSize::new(8., 8.));
            view.setString(&NSString::from_str(text));
            dialog.add(&scroll, false);
            dialog.panel.setInitialFirstResponder(Some(&view));
            editor = Some(view);
            for child in dialog.panel.contentView()?.subviews().iter() {
                if let Some(button) = child.downcast_ref::<NSButton>()
                    && button.tag() == 1
                {
                    button.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
                }
            }
            if let Some(message) = warning {
                let label = NSTextField::labelWithString(&NSString::from_str(message), mtm);
                label.setFrame(NSRect::new(NSPoint::new(20., 52.), NSSize::new(440., 22.)));
                dialog.add(&label, false);
            }
        }
        if !dialog.ask().await {
            return None;
        }
        Some((
            field.stringValue().to_string().trim().to_owned(),
            editor.map(|v| v.string().to_string()),
        ))
    }

    pub async fn confirm(title: &str, message: &str, confirm: &str, cancel: &str) -> bool {
        let dialog = Self::new(title, confirm, cancel, 140.);
        let label =
            NSTextField::wrappingLabelWithString(&NSString::from_str(message), dialog.panel.mtm());
        label.setFrame(NSRect::new(NSPoint::new(20., 52.), NSSize::new(440., 68.)));
        dialog.add(&label, false);
        dialog.ask().await
    }
}

impl Drop for SheetDialog {
    fn drop(&mut self) {
        self.panel.orderOut(None);
    }
}
