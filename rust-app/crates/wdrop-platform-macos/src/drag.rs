use crate::{PlatformCapabilities, clipboard::pasteboard_items};
use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSWindow,
};
use objc2_foundation::{
    NSArray, NSMouseInRect, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
};
use wdrop_domain::Representation;
pub use wdrop_platform_api::DragResult;

struct State {
    panel: Retained<NSWindow>,
    references_only: bool,
    tucked: async_channel::Sender<()>,
    finished: async_channel::Sender<DragResult>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    #[name = "WdropCardDragSource"]
    struct Source;
    unsafe impl NSObjectProtocol for Source {}
    unsafe impl NSDraggingSource for Source {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            if context != NSDraggingContext::OutsideApplication {
                return NSDragOperation::empty();
            }
            let mut ops = NSDragOperation::Copy | NSDragOperation::Move | NSDragOperation::Generic;
            if self.ivars().references_only {
                ops |= NSDragOperation::Link;
            }
            ops
        }

        #[unsafe(method(draggingSession:movedToPoint:))]
        fn moved(&self, session: &NSDraggingSession, point: NSPoint) {
            let panel = &self.ivars().panel;
            if !panel.ignoresMouseEvents() && !NSMouseInRect(point, panel.frame(), false) {
                session.setAnimatesToStartingPositionsOnCancelOrFail(false);
                panel.setIgnoresMouseEvents(true);
                let _ = self.ivars().tucked.try_send(());
            }
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _: &NSDraggingSession, _: NSPoint, operation: NSDragOperation) {
            let state = self.ivars();
            state.panel.setIgnoresMouseEvents(false);
            state.tucked.close();
            let result = if operation.is_empty() {
                DragResult::Cancelled
            } else if operation == NSDragOperation::Move
                && NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Command)
            {
                DragResult::CommandMove
            } else {
                DragResult::Delivered
            };
            let _ = state.finished.try_send(result);
        }
    }
);

pub struct CardDrag {
    panel: Retained<NSWindow>,
    event: Retained<NSEvent>,
    frame: NSRect,
    presentation: u64,
}

pub struct DragSession {
    source: Retained<Source>,
    tucked: async_channel::Receiver<()>,
    finished: async_channel::Receiver<DragResult>,
}

impl DragSession {
    pub async fn leaves_sheet(&self) -> bool {
        self.tucked.recv().await.is_ok()
    }

    pub async fn finish(self) -> DragResult {
        let result = self.finished.recv().await.unwrap_or(DragResult::Cancelled);
        drop(self.source);
        result
    }
}

impl CardDrag {
    pub fn capture(window: &gpui::Window, bounds: gpui::Bounds<gpui::Pixels>) -> Option<Self> {
        let panel = PlatformCapabilities::window(window).ok()?;
        let event = panel.currentEvent()?;
        if event.r#type() != NSEventType::LeftMouseDragged
            || event.windowNumber() != panel.windowNumber()
        {
            return None;
        }
        let points = |p: gpui::Pixels| f64::from(f32::from(p));
        let frame = NSRect::new(
            NSPoint::new(
                points(bounds.left()),
                panel.frame().size.height - points(bounds.bottom()),
            ),
            NSSize::new(points(bounds.size.width), points(bounds.size.height)),
        );
        Some(Self {
            panel,
            event,
            frame,
            presentation: PlatformCapabilities::sheet_presentation(),
        })
    }

    pub fn start(
        self,
        formats: &[Representation],
        references_only: bool,
    ) -> Result<DragSession, crate::ClipboardError> {
        if !self.panel.isVisible()
            || NSEvent::pressedMouseButtons() & 1 == 0
            || self.presentation != PlatformCapabilities::sheet_presentation()
        {
            return Err(crate::ClipboardError::ItemCreation);
        }
        let view = self
            .panel
            .contentView()
            .ok_or(crate::ClipboardError::ItemCreation)?;
        let mut frame = view.convertRect_fromView(self.frame, None);
        let image = if let Some(bitmap) = view.bitmapImageRepForCachingDisplayInRect(frame) {
            view.cacheDisplayInRect_toBitmapImageRep(frame, &bitmap);
            let image = NSImage::initWithSize(NSImage::alloc(), frame.size);
            image.addRepresentation(&bitmap);
            image
        } else {
            crate::symbol_assets::tinted_image(
                "doc",
                32.,
                wdrop_platform_api::SymbolWeight::Regular,
                0x808080,
            )
            .ok_or(crate::ClipboardError::ItemCreation)?
        };
        let mut items = Vec::new();
        for writer in pasteboard_items(formats)? {
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
            // SAFETY: NSImage is supported by NSDraggingItem and retained by AppKit.
            unsafe { item.setDraggingFrame_contents(frame, Some(&image)) };
            items.push(item);
            frame.origin.x += 6.;
            frame.origin.y += 6.;
        }
        let (finished, result) = async_channel::bounded(1);
        let (tucked, leaves) = async_channel::bounded(1);
        let source = Source::alloc(view.mtm()).set_ivars(State {
            panel: self.panel,
            references_only,
            tucked,
            finished,
        });
        // SAFETY: NSObject's initializer has no additional preconditions.
        let source: Retained<Source> = unsafe { msg_send![super(source), init] };
        view.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&items),
            &self.event,
            ProtocolObject::from_ref(&*source),
        );
        Ok(DragSession {
            source,
            tucked: leaves,
            finished: result,
        })
    }
}
