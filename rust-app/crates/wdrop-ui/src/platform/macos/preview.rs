use super::*;
use block2::{Block, RcBlock};
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, Message, class, msg_send, rc::Allocated,
    rc::Retained,
};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSImage,
    NSImageCacheMode, NSImageView, NSPanel, NSScrollView, NSStatusWindowLevel, NSTextView, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSURL};
use std::{sync::Arc, time::Duration};
use wdrop_platform::{ImageTextWord, SelectedTextRecognizer};

#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

unsafe extern "C" {
    fn wdrop_image_canvas_create(
        parent: &NSView,
        poster: &NSImage,
        still: bool,
        system_text_recognition: bool,
        command: Option<&Block<dyn Fn(u16)>>,
    ) -> *mut NSView;
    fn wdrop_image_canvas_scroll(host: &NSView) -> *const NSScrollView;
    fn wdrop_image_canvas_set_plugin_words(host: &NSView, bytes: *const u8, count: usize);
    fn wdrop_image_canvas_enable_system_text_selection(host: &NSView);
}

pub(crate) struct ImageCanvas {
    host: Retained<NSView>,
    _playback: Option<Task<()>>,
    plugin_source: Option<Arc<gpui::RenderImage>>,
}

impl ImageCanvas {
    pub(crate) fn new(
        window: &NSWindow,
        poster: card_media::Poster,
        command: Option<&Block<dyn Fn(u16)>>,
        cx: &mut App,
    ) -> Option<Self> {
        let parent = window.contentView()?;
        let still = poster.animation.is_none();
        let plugin_source = (still
            && SelectedTextRecognizer::new().is_some_and(|recognizer| recognizer.uses_pp_ocr()))
        .then(|| poster.bitmap.render())
        .flatten();
        let image = native_frame(poster.bitmap);
        // SAFETY: AppKit views are main-thread only. Swift returns a +1 host and
        // retains the optional command block until it detaches from the window.
        let host = unsafe {
            Retained::from_raw(wdrop_image_canvas_create(
                &parent,
                &image,
                still,
                still && plugin_source.is_none(),
                command,
            ))?
        };
        let mut canvas = Self {
            host,
            _playback: None,
            plugin_source,
        };
        if let Some(animation) = poster.animation {
            let view = canvas
                .scroll()
                .documentView()?
                .downcast::<NSImageView>()
                .ok()?;
            canvas._playback = Some(card_media::play(
                animation,
                Some(window.retain()),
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
        Some(canvas)
    }

    pub(crate) fn scroll(&self) -> &NSScrollView {
        // SAFETY: The immutable scroll view is owned by this host for its lifetime.
        unsafe { &*wdrop_image_canvas_scroll(&self.host) }
    }

    pub(crate) fn take_plugin_source(&mut self) -> Option<Arc<gpui::RenderImage>> {
        self.plugin_source.take()
    }

    pub(crate) fn set_plugin_words(&self, words: &[ImageTextWord]) {
        if words.is_empty() {
            self.enable_system_text_selection();
            return;
        }
        let Ok(data) = serde_json::to_vec(words) else {
            self.enable_system_text_selection();
            return;
        };
        unsafe {
            wdrop_image_canvas_set_plugin_words(&self.host, data.as_ptr(), data.len());
        }
    }

    pub(crate) fn enable_system_text_selection(&self) {
        unsafe { wdrop_image_canvas_enable_system_text_selection(&self.host) };
    }

    pub(crate) fn recognize_plugin_source(
        image: Arc<gpui::RenderImage>,
    ) -> Option<Vec<ImageTextWord>> {
        let size = image.size(0);
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;
        if width == 0 || height == 0 {
            return None;
        }
        let pixels = image.as_bytes(0)?;
        let gray = pixels
            .chunks_exact(4)
            .map(|pixel| {
                let luma =
                    (29 * pixel[0] as u32 + 150 * pixel[1] as u32 + 77 * pixel[2] as u32) / 256;
                let alpha = pixel[3] as u32;
                ((luma * alpha + 128 * (255 - alpha)) / 255) as u8
            })
            .collect();
        let recognizer = SelectedTextRecognizer::new()?;
        recognizer
            .uses_pp_ocr()
            .then(|| recognizer.preview_words(width, height, gray))
            .flatten()
    }
}

impl Drop for ImageCanvas {
    fn drop(&mut self) {
        self.host.removeFromSuperview();
    }
}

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
    pub(crate) canvas: Option<ImageCanvas>,
    panel: Option<Retained<NSPanel>>,
    selection: Option<(u64, i64)>,
    displayed_image: Option<ItemSummary>,
    task: Option<Task<()>>,
    commands: Option<Task<()>>,
    ocr_task: Option<Task<()>>,
}

impl Drop for QuickLook {
    fn drop(&mut self) {
        if let Some(panel) = self.panel.take() {
            panel.orderOut(None);
        }
    }
}

impl SheetWindow {
    pub(super) fn preview_is_visible(&self) -> bool {
        self.quick_look
            .as_ref()
            .and_then(|preview| preview.panel.as_ref())
            .is_some_and(|panel| panel.isVisible())
    }

    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if self.quick_look.is_some() {
            return self.close_preview(cx);
        }
        if !self.loading && self.selection.current().is_some() {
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
        preview.commands = None;
        preview.ocr_task = None;
        preview.canvas = None;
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
                    preview.show(parent.frame(), &item.title, text, image, file, window, cx);
                    if preview.canvas.is_some() && !item.is_file {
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
        if let Some(mut preview) = self.quick_look.take()
            && let Some(panel) = preview.panel.as_ref()
            && panel.isVisible()
            && self.shown
            && self
                .selection
                .current()
                .and_then(|index| self.items().get(index))
                .is_some_and(|item| {
                    !item.is_sensitive && preview.selection == Some((self.generation, item.row_id))
                })
        {
            preview.commands = None;
            panel.setIgnoresMouseEvents(true);
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext()
                .setDuration(motion::HOVER.duration().as_secs_f64());
            panel.animator().setAlphaValue(0.);
            NSAnimationContext::endGrouping();
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(motion::HOVER.duration())
                    .await;
                drop(preview);
            })
            .detach();
        }
        cx.notify();
    }
}

fn native_frame(bitmap: card_media::Bitmap) -> Retained<NSImage> {
    let image = NSImage::initWithCGImage_size(NSImage::alloc(), &bitmap.0, NSSize::ZERO);
    image.setCacheMode(NSImageCacheMode::Never);
    image
}

impl QuickLook {
    fn appear(panel: &NSPanel, key: bool) {
        panel.setAlphaValue(0.);
        if key {
            panel.makeKeyAndOrderFront(None);
        } else {
            panel.orderFront(None);
        }
        NSAnimationContext::beginGrouping();
        NSAnimationContext::currentContext().setDuration(motion::FADE.duration().as_secs_f64());
        panel.animator().setAlphaValue(1.);
        NSAnimationContext::endGrouping();
    }

    fn show(
        &mut self,
        sheet: NSRect,
        title: &str,
        text: String,
        data: Option<card_media::Poster>,
        file: Option<PathBuf>,
        window: &Window,
        cx: &mut Context<SheetWindow>,
    ) {
        let mtm = MainThreadMarker::new().expect("GPUI window update runs on main thread");
        let width = sheet
            .size
            .width
            .min(if data.is_some() { 680. } else { 640. });
        let frame = NSRect::new(
            NSPoint::new(
                sheet.origin.x + (sheet.size.width - width) / 2.,
                sheet.origin.y + sheet.size.height + 12.,
            ),
            NSSize::new(width, if data.is_some() { 470. } else { 340. }),
        );
        let mut style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::NonactivatingPanel
            | NSWindowStyleMask::Resizable;
        if data.is_some() {
            style |= NSWindowStyleMask::Closable;
        }
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str(title));
        panel.setLevel(NSStatusWindowLevel);
        if let Some(poster) = data {
            // SAFETY: QuickLook retains the panel across close notifications.
            unsafe { panel.setReleasedWhenClosed(false) };
            panel.setContentMinSize(NSSize::new(560., 320.));
            let (send, commands) = async_channel::unbounded();
            let command = RcBlock::new(move |code: u16| {
                // A closed receiver means the user has already switched images.
                let _ = send.try_send(code);
            });
            self.canvas = ImageCanvas::new(&panel, poster, Some(&command), cx);
            if let Some(source) = self
                .canvas
                .as_mut()
                .and_then(ImageCanvas::take_plugin_source)
            {
                let selection = self.selection;
                self.ocr_task = Some(cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let words = cx
                        .background_spawn(
                            async move { ImageCanvas::recognize_plugin_source(source) },
                        )
                        .await;
                    let _ = weak.update(cx, |sheet, cx| {
                        let Some(preview) = sheet
                            .quick_look
                            .as_mut()
                            .filter(|preview| preview.selection == selection)
                        else {
                            return;
                        };
                        if let Some(canvas) = &preview.canvas {
                            if let Some(words) = words.filter(|words| !words.is_empty()) {
                                canvas.set_plugin_words(&words);
                            } else {
                                canvas.enable_system_text_selection();
                            }
                            cx.notify();
                        }
                    });
                }));
            }
            self.commands = Some(cx.spawn_in(window, async move |weak, cx| {
                while let Ok(code) = commands.recv().await {
                    if weak
                        .update_in(cx, |sheet, window, cx| match code {
                            123 => sheet.step(-1, false, cx),
                            124 => sheet.step(1, false, cx),
                            53 => {
                                sheet.close_preview(cx);
                                sheet.present(window, true, cx);
                            }
                            _ => {}
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
            Self::appear(&panel, true);
            self.panel = Some(panel);
            return;
        }
        panel.setBecomesKeyOnlyIfNeeded(true);
        if let Some(path) = file
            && let Some(view) =
                FilePreview::new(&path, NSRect::new(NSPoint::new(0., 0.), frame.size))
        {
            panel.setContentView(Some(&view.0));
            Self::appear(&panel, false);
            self.file = Some(view);
            self.panel = Some(panel);
            return;
        }
        let scroll = NSTextView::scrollableTextView(mtm);
        scroll.setFrameSize(frame.size);
        if let Some(view) = scroll
            .documentView()
            .and_then(|v| v.downcast::<NSTextView>().ok())
        {
            view.setEditable(false);
            view.setString(&NSString::from_str(&text));
            view.setTextContainerInset(NSSize::new(12., 12.));
        }
        panel.setContentView(Some(&scroll));
        Self::appear(&panel, false);
        self.panel = Some(panel);
    }
}
