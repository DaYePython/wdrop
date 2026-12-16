mod monitor;
mod promises;
mod sheet;
use promises::PromiseBatch;
pub use promises::PromiseDelivery;
#[test]
fn shake_only_once_after_drag_board_changes() {
    let mut shake = DragShake::default();
    shake.down(3);
    assert!(!shake.drag(4, 0., 0.));
    assert!(!shake.drag(4, 100., 0.1));
    assert!(
        !shake.up(),
        "ordinary drags must not schedule shake dismissal"
    );
    shake.down(5);
    let mut events = vec![];
    for change in [5, 6, 7] {
        for (sample, x) in [0., 45., 39., 0., 41., 0., 45., 0., 45., 0.]
            .into_iter()
            .enumerate()
        {
            if shake.drag(change, x, change as f64 + sample as f64 * 0.05) {
                events.push((change, sample));
            }
        }
    }
    assert_eq!(events, [(6, 5)]);
    assert!(shake.up());
    assert!(!shake.up());
}

use super::*;
use objc2_app_kit::{NSEvent, NSFilePromiseReceiver, NSPasteboard, NSWorkspace};
use objc2_foundation::{NSArray, NSURL};
use std::path::PathBuf;
use wdrop_domain::{StorageMode, Zone};

#[derive(Default)]
struct DragShake {
    baseline: Option<isize>,
    start: Option<f64>,
    extreme: f64,
    direction: f64,
    turns: Vec<f64>,
    fired: bool,
}

impl DragShake {
    fn down(&mut self, count: isize) {
        *self = Self {
            baseline: Some(count),
            ..Self::default()
        };
    }

    fn drag(&mut self, count: isize, x: f64, time: f64) -> bool {
        if self.fired || self.baseline.is_none_or(|old| old == count) {
            return false;
        }
        let Some(start) = self.start else {
            self.start = Some(x);
            self.extreme = x;
            return false;
        };
        if self.direction == 0. {
            if (x - start).abs() >= 10. {
                self.direction = (x - start).signum();
                self.extreme = x;
            }
            return false;
        }
        let displacement = (x - self.extreme) * self.direction;
        if displacement >= 0. {
            self.extreme = x;
        }
        if displacement > -10. {
            return false;
        }
        let length = (self.extreme - start).abs();
        self.start = Some(self.extreme);
        self.extreme = x;
        self.direction = -self.direction;
        self.turns.retain(|t| time - *t <= 0.5);
        if length >= 40. {
            self.turns.push(time);
        }
        self.fired = self.turns.len() >= 3;
        self.fired
    }

    fn up(&mut self) -> bool {
        std::mem::take(self).fired
    }
}

#[test]
fn cut_redirects_to_library_and_promises_are_always_copied() {
    use NSEventModifierFlags as Flags;
    assert_eq!(
        destination(true, Zone::Shelf, Flags::Command),
        (Zone::Library, StorageMode::Moved)
    );
    assert_eq!(
        destination(false, Zone::Shelf, Flags::Command),
        (Zone::Shelf, StorageMode::Copy)
    );
    assert_eq!(
        destination(true, Zone::Library, Flags::Option | Flags::Command),
        (Zone::Library, StorageMode::Reference)
    );
    assert_eq!(
        destination(true, Zone::Shelf, Flags::empty()),
        (Zone::Shelf, StorageMode::Reference)
    );
    assert_eq!(
        destination(true, Zone::Library, Flags::empty()),
        (Zone::Library, StorageMode::Copy)
    );
}

fn destination(files: bool, zone: Zone, flags: NSEventModifierFlags) -> (Zone, StorageMode) {
    let option = flags.contains(NSEventModifierFlags::Option);
    let command = flags.contains(NSEventModifierFlags::Command);
    match (files, option, command) {
        (false, _, _) | (true, true, false) => (zone, StorageMode::Copy),
        (true, false, true) => (Zone::Library, StorageMode::Moved),
        (true, true, true) => (zone, StorageMode::Reference),
        (true, false, false) if zone == Zone::Shelf => (zone, StorageMode::Reference),
        _ => (zone, StorageMode::Copy),
    }
}

fn file_paths(board: &NSPasteboard) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if let Some(items) = board.pasteboardItems() {
        for item in items.iter() {
            if let Some(value) = item.stringForType(ns_string!("public.file-url")) {
                let url = NSURL::URLWithString(&value)?;
                if !url.isFileURL() {
                    return None;
                }
                paths.push(url.to_file_path()?);
            }
        }
    }
    if paths.is_empty() {
        let list = board
            .propertyListForType(ns_string!("NSFilenamesPboardType"))?
            .downcast::<NSArray>()
            .ok()?;
        for value in list.iter() {
            let path = value.downcast::<NSString>().ok()?;
            paths.push(PathBuf::from(path.to_string()));
        }
    }
    (!paths.is_empty() && paths.iter().all(|path| path.is_absolute())).then_some(paths)
}

use crate::ClipboardSnapshot;
use objc2::ClassType;
use wdrop_persistence::Representation;

fn promises(board: &NSPasteboard) -> Vec<Retained<NSFilePromiseReceiver>> {
    let classes = NSArray::from_slice(&[NSFilePromiseReceiver::class()]);
    // SAFETY: NSFilePromiseReceiver conforms to NSPasteboardReading.
    unsafe { board.readObjectsForClasses_options(&classes, None) }
        .map(|objects| {
            objects
                .iter()
                .filter_map(|object| object.downcast().ok())
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Hover {
    pub files: usize,
    pub promised: usize,
    pub image: bool,
    pub supported: bool,
    pub app: Option<String>,
    pub name: Option<String>,
}

impl Hover {
    fn read(board: &NSPasteboard) -> Self {
        let mut hover = Self::default();
        let app = NSWorkspace::sharedWorkspace().frontmostApplication();
        hover.app = app
            .as_ref()
            .and_then(|a| a.bundleIdentifier())
            .map(|v| v.to_string());
        hover.name = app.and_then(|a| a.localizedName()).map(|v| v.to_string());
        hover.supported = board.availableTypeFromArray(&types()).is_some();
        if let Some(items) = board.pasteboardItems() {
            for item in items.iter() {
                for ty in item.types().iter() {
                    if &*ty == ns_string!("public.file-url") {
                        hover.files += 1;
                    }
                    use objc2_uniform_type_identifiers::{UTType, UTTypeImage};
                    hover.image |= UTType::typeWithIdentifier(&ty)
                        .is_some_and(|kind| kind.conformsToType(unsafe { UTTypeImage }));
                }
            }
        }
        if hover.files == 0
            && board
                .types()
                .is_some_and(|types| types.containsObject(ns_string!("NSFilenamesPboardType")))
        {
            hover.files = file_paths(board).map_or(0, |paths| paths.len());
        }
        if hover.files == 0
            && board
                .availableTypeFromArray(&NSFilePromiseReceiver::readableDraggedTypes())
                .is_some()
        {
            hover.promised = promises(board).len();
        }
        hover
    }
}

pub struct IncomingDrop {
    pub copy: ClipboardSnapshot,
    pub zone: Zone,
    pub mode: StorageMode,
    pub collection: Option<[u8; 16]>,
    pub pending: Option<(
        async_channel::Receiver<PromiseDelivery>,
        std::sync::Arc<tempfile::TempDir>,
    )>,
    pub from_sheet: bool,
}

fn snapshot(board: &NSPasteboard, finder: bool, hover: &Hover) -> Option<ClipboardSnapshot> {
    let paths = file_paths(board).unwrap_or_default();
    let mut formats = Vec::new();
    if (finder || hover.files > 0) && paths.is_empty() {
        return None;
    }
    if !finder && hover.promised == 0 {
        for (index, item) in board.pasteboardItems()?.iter().enumerate() {
            if item.types().containsObject(ns_string!("public.file-url")) {
                continue;
            }
            for ty in item.types().iter() {
                let name = ty.to_string();
                if matches!(
                    name.as_str(),
                    "org.nspasteboard.ConcealedType"
                        | "org.nspasteboard.TransientType"
                        | "public.file-url"
                ) {
                    return None;
                }
                if !matches!(
                    name.as_str(),
                    "public.utf8-plain-text"
                        | "public.utf16-plain-text"
                        | "public.utf16-external-plain-text"
                        | "public.plain-text"
                        | "public.url"
                        | "public.url-name"
                        | "public.rtf"
                        | "public.html"
                        | "com.apple.flat-rtfd"
                        | "com.apple.cocoa.pasteboard.color"
                ) {
                    use objc2_uniform_type_identifiers::{UTType, UTTypeImage};
                    // SAFETY: the image UTI is present on macOS 14 and newer.
                    if !UTType::typeWithIdentifier(&ty)
                        .is_some_and(|kind| kind.conformsToType(unsafe { UTTypeImage }))
                    {
                        continue;
                    }
                }
                if let Some(data) = item.dataForType(&ty) {
                    formats.push(Representation {
                        item_index: index,
                        type_id: name,
                        data: data.to_vec(),
                    });
                }
            }
        }
        if paths.is_empty() && formats.is_empty() {
            return None;
        }
    }
    let (source_app, source_app_name) = if finder {
        (Some("com.apple.finder".into()), Some("Finder".into()))
    } else {
        (hover.app.clone(), hover.name.clone())
    };
    Some(ClipboardSnapshot {
        formats,
        file_paths: paths,
        source_app,
        source_app_name,
    })
}

use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSDragOperation, NSWindowDelegate};
use objc2_foundation::NSObjectProtocol;

type Import = Box<dyn Fn(IncomingDrop) -> bool>;
pub(super) struct DropState {
    import: Import,
    hover: RefCell<Option<Hover>>,
    monitor: RefCell<Option<monitor::Monitor>>,
    chinese: bool,
    button: Retained<NSStatusBarButton>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DropState]
    #[name = "WdropStatusDropDestination"]
    pub(super) struct NativeDestination;
    unsafe impl NSObjectProtocol for NativeDestination {}
    unsafe impl NSWindowDelegate for NativeDestination {}
    impl NativeDestination {
        #[unsafe(method(addToShelf:userData:error:))]
        fn shelf(&self, board: &NSPasteboard, _data: Option<&NSString>, error: *mut *mut NSString) {
            self.finder(board, Zone::Shelf, error);
        }
        #[unsafe(method(pinToLibrary:userData:error:))]
        fn library(&self, board: &NSPasteboard, _data: Option<&NSString>, error: *mut *mut NSString) {
            self.finder(board, Zone::Library, error);
        }
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, info: &AnyObject) -> NSDragOperation {
            self.ivars().hover.replace(external_board(info).map(|board|Hover::read(&board)));
            self.operation(info)
        }
        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, info: &AnyObject) -> NSDragOperation { self.operation(info) }
        #[unsafe(method(draggingExited:))]
        fn exited(&self, _info: Option<&AnyObject>) { self.ivars().hover.take(); self.ivars().button.highlight(false); }
        #[unsafe(method(prepareForDragOperation:))]
        fn prepare(&self, info: &AnyObject) -> bool { !self.operation(info).is_empty() }
        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &AnyObject) -> bool {
            self.ivars().button.highlight(false);
            external_board(info).is_some_and(|board| {
                let hover = self.ivars().hover.take().unwrap_or_else(||Hover::read(&board));
                self.ivars().receive(&board,&hover,Zone::Shelf,None,false,NSEvent::modifierFlags_class())
            })
        }
    }
);

fn external_board(info: &AnyObject) -> Option<Retained<NSPasteboard>> {
    // SAFETY: NSDraggingDestination receives an NSDraggingInfo from AppKit.
    unsafe {
        let source: Option<Retained<AnyObject>> = msg_send![info, draggingSource];
        if source.is_some() {
            return None;
        }
        msg_send![info, draggingPasteboard]
    }
}

impl NativeDestination {
    fn finder(&self, board: &NSPasteboard, zone: Zone, error: *mut *mut NSString) {
        let (_, mode) = destination(true, zone, NSEventModifierFlags::empty());
        let accepted = snapshot(board, true, &Hover::default()).is_some_and(|copy| {
            (self.ivars().import)(IncomingDrop {
                copy,
                zone,
                mode,
                collection: None,
                pending: None,
                from_sheet: false,
            })
        });
        if !error.is_null() {
            let message = if self.ivars().chinese {
                ns_string!("请在访达中选择一个或多个文件或文件夹。")
            } else {
                ns_string!("Choose one or more files or folders in Finder.")
            };
            // SAFETY: Services supplies a writable out parameter. Both messages have static storage.
            unsafe {
                *error = if accepted {
                    std::ptr::null_mut()
                } else {
                    std::ptr::from_ref(message).cast_mut()
                };
            }
        }
    }
    fn operation(&self, info: &AnyObject) -> NSDragOperation {
        let Some(_board) = external_board(info) else {
            return NSDragOperation::empty();
        };
        let hover = self.ivars().hover.borrow();
        let Some(hover) = hover.as_ref().filter(|hover| hover.supported) else {
            return NSDragOperation::empty();
        };
        let (_, mode) = destination(hover.files > 0, Zone::Shelf, NSEvent::modifierFlags_class());
        self.ivars().button.highlight(true);
        allowed_operation(info, mode)
    }
}

fn allowed_operation(info: &AnyObject, mode: StorageMode) -> NSDragOperation {
    let requested = match mode {
        StorageMode::Reference => NSDragOperation::Link,
        StorageMode::Copy => NSDragOperation::Copy,
        StorageMode::Moved => NSDragOperation::Move,
    };
    // SAFETY: AppKit passes an NSDraggingInfo object.
    let mask: NSDragOperation = unsafe { msg_send![info, draggingSourceOperationMask] };
    if mask.contains(requested) {
        requested
    } else if mask.contains(NSDragOperation::Copy) {
        NSDragOperation::Copy
    } else {
        NSDragOperation::Generic
    }
}

fn types() -> Retained<NSArray<NSString>> {
    let mut types: Vec<_> = [
        "NSFilenamesPboardType",
        "public.file-url",
        "public.url",
        "public.utf8-plain-text",
        "public.html",
        "public.rtf",
        "public.png",
        "public.tiff",
        "com.apple.cocoa.pasteboard.color",
    ]
    .into_iter()
    .map(NSString::from_str)
    .collect();
    types.extend(NSFilePromiseReceiver::readableDraggedTypes().iter());
    NSArray::from_retained_slice(&types)
}

impl StatusItem {
    pub fn install_imports(&mut self, import: impl Fn(IncomingDrop) -> bool + 'static) {
        let state = self.target.ivars();
        if !state.can_record || self.destination.is_some() {
            return;
        }
        let Some(button) = self.status_button() else {
            return;
        };
        let mtm = self.target.mtm();
        let target = NativeDestination::alloc(mtm).set_ivars(DropState {
            import: Box::new(import),
            hover: RefCell::default(),
            monitor: RefCell::default(),
            chinese: state.chinese,
            button,
        });
        // SAFETY: NSObject init; StatusItem retains this provider until it unregisters it.
        let target: Retained<NativeDestination> = unsafe { msg_send![super(target), init] };
        unsafe {
            NSApplication::sharedApplication(mtm).setServicesProvider(Some(&target));
        }
        objc2_app_kit::NSUpdateDynamicServices();
        if let Some(window) = self.status_window() {
            window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
            window.registerForDraggedTypes(&types());
        }
        self.destination = Some(target);
    }

    pub(super) fn remove_imports(&mut self) {
        let Some(target) = self.destination.take() else {
            return;
        };
        let app = NSApplication::sharedApplication(self.target.mtm());
        if app
            .servicesProvider()
            .is_some_and(|provider| std::ptr::eq(&*provider, &*target as &AnyObject))
        {
            unsafe {
                app.setServicesProvider(None);
            }
        }
        if let Some(window) = self.status_window() {
            window.unregisterDraggedTypes();
            window.setDelegate(None);
        }
    }
}

#[test]
fn promise_batch_orders_providers_rejects_escapes_and_owns_staging_until_release() {
    let batch = PromiseBatch::new(&[1, 2]).unwrap();
    let root = batch.directory.path().to_owned();
    let first = root.join("from-mail.txt");
    let second = root.join("from-mail 2.txt");
    std::fs::write(&first, b"one").unwrap();
    std::fs::write(&second, b"two").unwrap();
    let foreign = tempfile::NamedTempFile::new().unwrap();
    batch.deliver(1, Some(second.clone()));
    batch.deliver(1, Some(foreign.path().to_owned()));
    assert!(batch.finished.try_recv().is_err());
    batch.deliver(0, Some(first.clone()));
    let delivery = batch.finished.try_recv().unwrap();
    assert!(delivery.incomplete);
    assert_eq!(
        delivery.paths,
        [
            first.canonicalize().unwrap(),
            second.canonicalize().unwrap()
        ]
    );
    assert!(root.exists());
    drop(batch);
    assert!(!root.exists());
    assert!(foreign.path().exists());
}

#[test]
fn promised_attachments_report_provider_errors_and_duplicate_paths_once() {
    let batch = PromiseBatch::new(&[3]).unwrap();
    let file = batch.directory.path().join("note.txt");
    std::fs::write(&file, b"keep").unwrap();
    batch.deliver(0, Some(file.clone()));
    batch.deliver(0, Some(file.clone()));
    batch.deliver(0, None);
    let delivery = batch.finished.try_recv().unwrap();
    assert!(delivery.incomplete);
    assert_eq!(delivery.paths, [file.canonicalize().unwrap()]);
    batch.deliver(0, None);
    assert!(batch.finished.try_recv().is_err());
}

impl DropState {
    fn receive(
        &self,
        board: &NSPasteboard,
        hover: &Hover,
        zone: Zone,
        collection: Option<[u8; 16]>,
        from_sheet: bool,
        flags: NSEventModifierFlags,
    ) -> bool {
        let Some(copy) = snapshot(board, false, hover) else {
            return false;
        };
        let pending = if hover.promised > 0 {
            let receivers = promises(board);
            if receivers.is_empty() {
                return false;
            }
            let Ok(batch) = PromiseBatch::receive(receivers) else {
                return false;
            };
            Some((batch.finished.clone(), batch.directory.clone()))
        } else {
            None
        };
        let (zone, mode) = destination(!copy.file_paths.is_empty(), zone, flags);
        (self.import)(IncomingDrop {
            copy,
            zone,
            mode,
            collection,
            pending,
            from_sheet,
        })
    }
}

impl StatusItem {
    pub fn watch_shakes(&self, notify: impl Fn(Option<Hover>) + 'static) {
        if let Some(target) = &self.destination {
            target
                .ivars()
                .monitor
                .replace(monitor::Monitor::install(notify));
        }
    }
}
