use super::*;
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, class, msg_send, rc::Allocated, rc::Retained,
};
use objc2_app_kit::{
    NSBackingStoreType, NSImage, NSImageCacheMode, NSImageScaling, NSImageView, NSPanel,
    NSStatusWindowLevel, NSTextView, NSView, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSURL};

#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

struct FilePreview(Retained<NSView>);

impl FilePreview {
    fn new(path: &std::path::Path, frame: NSRect) -> Option<Self> {
        let url = NSURL::from_file_path(path)?;
        // SAFETY: QLPreviewView is an NSView subclass. The caller runs on the
        // main thread. Normal style is 0 and NSURL conforms to QLPreviewItem.
        unsafe {
            let alloc: Allocated<NSView> = msg_send![class!(QLPreviewView), alloc];
            let view: Option<Retained<NSView>> = msg_send![alloc,initWithFrame:frame,style:0usize];
            let view = view?;
            let _: () = msg_send![&*view,setShouldCloseWithWindow:false];
            let _: () = msg_send![&*view,setPreviewItem:&*url];
            Some(Self(view))
        }
    }
}
impl Drop for FilePreview {
    fn drop(&mut self) {
        // SAFETY: only QLPreviewView instances are stored here, closed once on the main thread.
        unsafe {
            let _: () = msg_send![&*self.0, close];
        }
    }
}

#[derive(Default)]
pub(super) struct QuickLook {
    file: Option<FilePreview>,
    panel: Option<Retained<NSPanel>>,
    selection: Option<(u64, i64)>,
    displayed_image: Option<ItemSummary>,
    task: Option<Task<()>>,
    playback: Option<Task<()>>,
}

impl Drop for QuickLook {
    fn drop(&mut self) {
        if let Some(panel) = self.panel.take() {
            panel.orderOut(None);
        }
    }
}

impl SheetWindow {
    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if self.quick_look.take().is_none() && !self.loading && self.selection.current().is_some() {
            self.quick_look = Some(QuickLook::default());
        }
        cx.notify();
    }

    pub(super) fn follow_preview(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.native || self.quick_look.is_none() || self.loading {
            return;
        }
        let Some(item) = self
            .selection
            .current()
            .and_then(|i| self.items().get(i))
            .cloned()
        else {
            self.quick_look = None;
            return;
        };
        let key = (self.generation, item.row_id);
        let outbox = self.outbox();
        let preview = self.quick_look.as_mut().unwrap();
        if preview.selection == Some(key) {
            return;
        }
        preview.selection = Some(key);
        // The clipboard monitor and SQLite observer can both report one capture.
        // Keep the same canvas, playback and zoom across a duplicate notification.
        if preview.displayed_image.as_ref() == Some(&item) {
            return;
        }
        preview.displayed_image = None;
        preview.playback = None;
        preview.file = None;
        if let Some(panel) = preview.panel.take() {
            panel.orderOut(None);
        }
        let database = self.database.clone();
        let deleted = self.browse.scope == Scope::RecentlyDeleted;
        let read = cx.background_spawn(async move {
            let db = loading::reader(&database)?;
            let text = db.item_preview(&item)?;
            let image = card_media::large_poster(&database, &item);
            let file = if image.is_none() && item.is_file && !deleted {
                actions::files::export_paths(&db, &item, &outbox)?
                    .into_iter()
                    .next()
            } else {
                None
            };
            Ok::<_, wdrop_persistence::PersistenceError>((item, text, image, file))
        });
        preview.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = read.await;
            let _ = weak.update_in(cx, |sheet, window, cx| {
                let Some(preview) = sheet
                    .quick_look
                    .as_mut()
                    .filter(|p| p.selection == Some(key))
                else {
                    return;
                };
                if let (Ok((item, text, image, file)), Ok(parent)) =
                    (result, Platform::window(window))
                {
                    preview.show(parent.frame(), &item.title, text, image, file, cx);
                    if preview.playback.is_some() && !item.is_file {
                        preview.displayed_image = Some(item);
                    }
                } else {
                    sheet.quick_look = None;
                    sheet.show_notice("Unavailable", cx);
                }
            });
        }));
    }

    pub(super) fn close_preview(&mut self, cx: &mut Context<Self>) {
        self.quick_look = None;
        cx.notify();
    }
}

fn native_frame(bitmap: card_media::Bitmap) -> Retained<NSImage> {
    let image = NSImage::initWithCGImage_size(NSImage::alloc(), &bitmap.0, NSSize::ZERO);
    image.setCacheMode(NSImageCacheMode::Never);
    image
}

impl QuickLook {
    fn show(
        &mut self,
        sheet: NSRect,
        title: &str,
        text: String,
        data: Option<card_media::Poster>,
        file: Option<PathBuf>,
        cx: &mut App,
    ) {
        let mtm = MainThreadMarker::new().expect("GPUI window update runs on main thread");
        let width = sheet.size.width.min(640.);
        let frame = NSRect::new(
            NSPoint::new(
                sheet.origin.x + (sheet.size.width - width) / 2.,
                sheet.origin.y + sheet.size.height + 12.,
            ),
            NSSize::new(width, 340.),
        );
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::NonactivatingPanel
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str(title));
        panel.setLevel(NSStatusWindowLevel);
        panel.setBecomesKeyOnlyIfNeeded(true);
        if let Some(path) = file
            && let Some(view) =
                FilePreview::new(&path, NSRect::new(NSPoint::new(0., 0.), frame.size))
        {
            panel.setContentView(Some(&view.0));
            panel.orderFront(None);
            self.file = Some(view);
            self.panel = Some(panel);
            return;
        }
        let scroll = NSTextView::scrollableTextView(mtm);
        scroll.setFrameSize(frame.size);
        if let Some(poster) = data {
            let image = native_frame(poster.bitmap);
            let view = NSImageView::new(mtm);
            view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            view.setFrameSize(frame.size);
            view.setImage(Some(&image));
            scroll.setDocumentView(Some(&view));
            scroll.setAllowsMagnification(true);
            scroll.setMinMagnification(0.25);
            scroll.setMaxMagnification(8.);
            if let Some(animation) = poster.animation {
                self.playback = Some(card_media::play(
                    animation,
                    Some(panel.clone().into_super()),
                    false,
                    cx,
                    Some,
                    move |frame, _| {
                        let next = frame.map(native_frame);
                        view.setImage(Some(next.as_deref().unwrap_or(&image)));
                        true
                    },
                ));
            }
        } else if let Some(view) = scroll
            .documentView()
            .and_then(|v| v.downcast::<NSTextView>().ok())
        {
            view.setEditable(false);
            view.setString(&NSString::from_str(&text));
            view.setTextContainerInset(NSSize::new(12., 12.));
        }
        panel.setContentView(Some(&scroll));
        panel.orderFront(None);
        self.panel = Some(panel);
    }
}
