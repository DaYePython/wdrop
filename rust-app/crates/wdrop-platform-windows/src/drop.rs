use std::{
    cell::RefCell,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL, RECT, S_OK},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{
                DVASPECT_CONTENT, FORMATETC, IDataObject, IStream, STGMEDIUM, TYMED_HGLOBAL,
                TYMED_ISTREAM,
            },
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                CF_DIB, CF_DIBV5, CF_HDROP, CF_TEXT, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY,
                DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
                RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS},
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{DragQueryFileW, HDROP},
            WindowsAndMessaging::GetClientRect,
        },
    },
    core::{Ref, Result, implement, w},
};

use wdrop_domain::{ClipboardSnapshot, Representation, StorageMode, Zone};
use wdrop_platform_api::{
    DropCollection, DropEvent, DropLayout, DropSelection, DropTarget, Hover, IncomingDrop,
    PromiseDelivery,
};

pub type ImportHandler = Arc<dyn Fn(IncomingDrop) -> bool + Send + Sync>;
pub type DropUpdateHandler = Arc<dyn Fn(DropEvent) + Send + Sync>;
pub type ImportHandlerSlot = Arc<Mutex<Option<ImportHandler>>>;
pub type DropUpdateSlot = Arc<Mutex<Option<DropUpdateHandler>>>;

static SHAKE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SHAKE_ACCEPTED: AtomicBool = AtomicBool::new(false);

pub fn begin_shake_drop() {
    SHAKE_ACCEPTED.store(false, Ordering::Release);
    SHAKE_ACTIVE.store(true, Ordering::Release);
}

pub fn shake_drop_accepted() -> Option<bool> {
    SHAKE_ACTIVE
        .load(Ordering::Acquire)
        .then(|| SHAKE_ACCEPTED.load(Ordering::Acquire))
}

pub fn end_shake_drop() {
    SHAKE_ACTIVE.store(false, Ordering::Release);
    SHAKE_ACCEPTED.store(false, Ordering::Release);
}

struct DragState {
    snapshot: ClipboardSnapshot,
    promised: usize,
    collections: Vec<DropCollection>,
    allowed: u32,
    selection: DropSelection,
}

struct DropShared {
    hwnd: HWND,
    import: ImportHandlerSlot,
    updates: DropUpdateSlot,
    collections: Box<dyn Fn() -> Vec<DropCollection>>,
    drag: RefCell<Option<DragState>>,
}

#[implement(IDropTarget)]
struct NativeDropTarget(Rc<DropShared>);

impl NativeDropTarget {
    fn notify(&self, event: DropEvent) {
        let handler = self
            .0
            .updates
            .lock()
            .ok()
            .and_then(|handler| handler.clone());
        if let Some(handler) = handler {
            handler(event);
        }
    }

    fn select(
        &self,
        drag: &DragState,
        point: &POINTL,
        modifiers: MODIFIERKEYS_FLAGS,
    ) -> (DropSelection, DROPEFFECT) {
        let mut client = POINT {
            x: point.x,
            y: point.y,
        };
        let mut rect = RECT::default();
        let hwnd = self.0.hwnd;
        if !unsafe { ScreenToClient(hwnd, &mut client) }.as_bool()
            || unsafe { GetClientRect(hwnd, &mut rect) }.is_err()
        {
            return (DropSelection::default(), DROPEFFECT_NONE);
        }
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(1) as f32 / 96.;
        let layout = DropLayout::new(
            rect.right as f32 / scale,
            rect.bottom as f32 / scale,
            drag.collections.len(),
        );
        let target = layout.target_at(
            client.x as f32 / scale,
            client.y as f32 / scale,
            &drag.collections,
        );
        selection_for(
            target,
            !drag.snapshot.file_paths.is_empty(),
            modifiers,
            drag.allowed,
        )
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for NativeDropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        modifiers: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.0.drag.take();
        let allowed = unsafe { (*effect).0 };
        unsafe { *effect = DROPEFFECT_NONE };
        let Some((snapshot, promised)) = snapshot(data.ok()?) else {
            return Ok(());
        };
        let mut collections = (self.0.collections)();
        collections.truncate(6);
        let mut drag = DragState {
            snapshot,
            promised,
            collections,
            allowed,
            selection: DropSelection::default(),
        };
        let (selection, native_effect) = self.select(&drag, point, modifiers);
        unsafe { *effect = native_effect };
        drag.selection = selection;
        let event = DropEvent::Entered {
            hover: hover(&drag.snapshot, promised),
            collections: drag.collections.clone(),
            selection,
        };
        self.0.drag.replace(Some(drag));
        self.notify(event);
        Ok(())
    }

    fn DragOver(
        &self,
        modifiers: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let mut current = self.0.drag.borrow_mut();
        let Some(drag) = current.as_mut() else {
            unsafe { *effect = DROPEFFECT_NONE };
            return Ok(());
        };
        let (selection, native_effect) = self.select(drag, point, modifiers);
        unsafe { *effect = native_effect };
        if selection != drag.selection {
            drag.selection = selection;
            drop(current);
            self.notify(DropEvent::Updated(selection));
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.0.drag.take();
        self.notify(DropEvent::Exited);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        modifiers: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe { *effect = DROPEFFECT_NONE };
        let Some(drag) = self.0.drag.take() else {
            return self.DragLeave();
        };
        let (selection, native_effect) = self.select(&drag, point, modifiers);
        let (Some(target), Some(mode)) = (selection.target, selection.storage) else {
            return self.DragLeave();
        };
        let pending = if drag.promised > 0 {
            let Some(files) = receive_virtual_files(data.ok()?, Vec::new()) else {
                return self.DragLeave();
            };
            Some(files)
        } else {
            None
        };
        let (zone, collection) = destination(target, mode);
        let incoming = IncomingDrop {
            copy: drag.snapshot,
            zone,
            mode,
            collection,
            pending,
            from_sheet: true,
        };
        let handler = self
            .0
            .import
            .lock()
            .ok()
            .and_then(|handler| handler.clone());
        if !handler.is_some_and(|handler| handler(incoming)) {
            return self.DragLeave();
        }
        unsafe {
            *effect = if mode == StorageMode::Moved {
                DROPEFFECT_COPY
            } else {
                native_effect
            };
        }
        if SHAKE_ACTIVE.load(Ordering::Acquire) {
            SHAKE_ACCEPTED.store(true, Ordering::Release);
        }
        self.notify(DropEvent::Dropped);
        Ok(())
    }
}

pub struct DropRegistration {
    hwnd: HWND,
    _target: IDropTarget,
}

impl DropRegistration {
    pub fn new(
        hwnd: *mut std::ffi::c_void,
        import: ImportHandlerSlot,
        updates: DropUpdateSlot,
        collections: impl Fn() -> Vec<DropCollection> + 'static,
    ) -> std::result::Result<Self, String> {
        let hwnd = HWND(hwnd);
        let shared = Rc::new(DropShared {
            hwnd,
            import,
            updates,
            collections: Box::new(collections),
            drag: RefCell::new(None),
        });
        unsafe {
            let _ = RevokeDragDrop(hwnd);
        }
        let target: IDropTarget = NativeDropTarget(shared).into();
        unsafe {
            RegisterDragDrop(hwnd, &target).map_err(|error| error.to_string())?;
        }
        Ok(Self {
            hwnd,
            _target: target,
        })
    }
}

impl Drop for DropRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.hwnd);
        }
    }
}

fn snapshot(data: &IDataObject) -> Option<(ClipboardSnapshot, usize)> {
    let file_paths = read_file_paths(data).unwrap_or_default();
    let (source_app, source_app_name) = super::clipboard::drag_source().unzip();
    let mut snapshot = ClipboardSnapshot {
        formats: Vec::new(),
        file_paths,
        source_app,
        source_app_name,
        allow_external_processing: true,
    };
    if !snapshot.file_paths.is_empty() {
        return Some((snapshot, 0));
    }
    let mut formats = Vec::new();

    if let Some(bytes) = get_hglobal(data, CF_UNICODETEXT.0) {
        if let Some(text) = decode_utf16(&bytes) {
            push_text(&mut formats, &text);
        }
    } else if let Some(bytes) = get_hglobal(data, CF_TEXT.0) {
        let decoded = String::from_utf8_lossy(&bytes);
        let text = decoded.trim_end_matches('\0').to_owned();
        if !text.is_empty() {
            push_text(&mut formats, &text);
        }
    }

    let url_format = unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) };
    if let Some(bytes) = get_hglobal(data, url_format as u16) {
        if let Some(url) = decode_utf16(&bytes) {
            formats.push(Representation {
                item_index: 0,
                type_id: "public.url".into(),
                data: url.into_bytes(),
            });
        }
    }
    let url_ansi_format = unsafe { RegisterClipboardFormatW(w!("UniformResourceLocator")) };
    if let Some(bytes) = get_hglobal(data, url_ansi_format as u16) {
        let decoded = String::from_utf8_lossy(&bytes);
        let url = decoded.trim_end_matches('\0').trim();
        if !url.is_empty() {
            formats.push(Representation {
                item_index: 0,
                type_id: "public.url".into(),
                data: url.as_bytes().to_vec(),
            });
        }
    }

    let uri_format = unsafe { RegisterClipboardFormatW(w!("text/uri-list")) };
    if let Some(bytes) = get_hglobal(data, uri_format as u16) {
        let decoded = String::from_utf8_lossy(&bytes);
        let uri = decoded
            .trim_end_matches('\0')
            .lines()
            .find(|line| !line.trim().is_empty() && !line.starts_with('#'))
            .map(str::trim)
            .unwrap_or_default();
        if !uri.is_empty() {
            formats.push(Representation {
                item_index: 0,
                type_id: "public.url".into(),
                data: uri.as_bytes().to_vec(),
            });
        }
    }

    let html_format = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
    if let Some(bytes) = get_hglobal(data, html_format as u16) {
        formats.push(Representation {
            item_index: 0,
            type_id: "public.html".into(),
            data: bytes,
        });
    }

    let dib = get_hglobal(data, CF_DIBV5.0).or_else(|| get_hglobal(data, CF_DIB.0));
    if let Some(dib) = dib.and_then(|bytes| dib_to_png(&bytes)) {
        formats.push(Representation {
            item_index: 0,
            type_id: "public.png".into(),
            data: dib,
        });
    }

    let promised = if formats
        .iter()
        .any(|format| matches!(format.type_id.as_str(), "public.url" | "public.png"))
    {
        0
    } else {
        virtual_file_count(data).unwrap_or_default()
    };
    if promised == 0 {
        if formats.is_empty() {
            return None;
        }
        snapshot.formats = formats;
    }
    Some((snapshot, promised))
}

fn hover(snapshot: &ClipboardSnapshot, promised: usize) -> Hover {
    Hover {
        files: snapshot.file_paths.len(),
        promised,
        image: snapshot
            .formats
            .iter()
            .any(|format| format.type_id == "public.png"),
        supported: true,
        app: snapshot.source_app.clone(),
        name: snapshot.source_app_name.clone(),
    }
}

fn read_file_paths(data: &IDataObject) -> Option<Vec<PathBuf>> {
    let mut medium = get_medium(data, CF_HDROP.0)?;
    let handle = unsafe { medium.u.hGlobal };
    if handle.0.is_null() {
        unsafe { ReleaseStgMedium(&mut medium) };
        return None;
    }
    let drop = HDROP(handle.0);
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for index in 0..count {
        let length = unsafe { DragQueryFileW(drop, index, None) };
        let mut buffer = vec![0u16; length as usize + 1];
        unsafe { DragQueryFileW(drop, index, Some(&mut buffer)) };
        buffer.truncate(length as usize);
        paths.push(PathBuf::from(String::from_utf16_lossy(&buffer)));
    }
    unsafe { ReleaseStgMedium(&mut medium) };
    Some(paths)
}

fn get_hglobal(data: &IDataObject, format: u16) -> Option<Vec<u8>> {
    let mut medium = get_medium(data, format)?;
    let bytes = hglobal_bytes(unsafe { medium.u.hGlobal });
    unsafe { ReleaseStgMedium(&mut medium) };
    bytes
}

fn get_medium(data: &IDataObject, format: u16) -> Option<STGMEDIUM> {
    get_medium_with(data, format, -1, TYMED_HGLOBAL.0 as u32)
}

fn get_medium_with(data: &IDataObject, format: u16, index: i32, tymed: u32) -> Option<STGMEDIUM> {
    let descriptor = FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed,
    };
    // Try GetData first to support apps that reject QueryGetData (e.g., WeChat)
    let medium = unsafe { data.GetData(&descriptor).ok() };
    if medium.is_some() {
        return medium;
    }
    // Fall back to QueryGetData + GetData for backward compatibility
    let available = unsafe { data.QueryGetData(&descriptor) };
    if available != S_OK {
        return None;
    }
    unsafe { data.GetData(&descriptor).ok() }
}

fn virtual_file_count(data: &IDataObject) -> Option<usize> {
    let format = unsafe { RegisterClipboardFormatW(w!("FileGroupDescriptorW")) } as u16;
    let bytes = get_hglobal(data, format)?;
    if bytes.len() < 4 {
        return None;
    }
    let count = u32::from_le_bytes(bytes[0..4].try_into().ok()?) as usize;
    (count <= 512 && bytes.len() >= 4usize.checked_add(count.checked_mul(592)?)?).then_some(count)
}

fn receive_virtual_files(
    data: &IDataObject,
    mut paths: Vec<PathBuf>,
) -> Option<(
    async_channel::Receiver<PromiseDelivery>,
    Arc<tempfile::TempDir>,
)> {
    let descriptor_format = unsafe { RegisterClipboardFormatW(w!("FileGroupDescriptorW")) } as u16;
    let contents_format = unsafe { RegisterClipboardFormatW(w!("FileContents")) } as u16;
    let descriptors = get_hglobal(data, descriptor_format)?;
    let count = virtual_file_count(data)?;
    let directory = Arc::new(tempfile::tempdir().ok()?);
    let mut incomplete = false;
    for index in 0..count {
        let start = 4usize
            .checked_add(index.checked_mul(592)?)?
            .checked_add(72)?;
        let end = start.checked_add(520)?;
        let name_bytes = descriptors.get(start..end)?;
        let name_units = name_bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect::<Vec<_>>();
        let name = String::from_utf16_lossy(&name_units);
        let Some(name) = Path::new(&name).file_name().map(|name| name.to_owned()) else {
            incomplete = true;
            continue;
        };
        let mut path = directory.path().join(&name);
        if path.exists() {
            let stem = Path::new(&name).file_stem()?.to_string_lossy();
            let extension = Path::new(&name)
                .extension()
                .map(|value| value.to_string_lossy());
            let unique = extension.map_or_else(
                || format!("{stem} {}", index + 1),
                |extension| format!("{stem} {}.{extension}", index + 1),
            );
            path = directory.path().join(unique);
        }
        let Some(mut medium) = get_medium_with(
            data,
            contents_format,
            index as i32,
            TYMED_HGLOBAL.0 as u32 | TYMED_ISTREAM.0 as u32,
        ) else {
            incomplete = true;
            continue;
        };
        let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            hglobal_bytes(unsafe { medium.u.hGlobal })
                .and_then(|bytes| std::fs::write(&path, bytes).ok())
        } else if medium.tymed == TYMED_ISTREAM.0 as u32 {
            let stream = unsafe { &*medium.u.pstm };
            stream
                .as_ref()
                .and_then(|stream| write_stream(stream, &path).ok())
        } else {
            None
        };
        unsafe { ReleaseStgMedium(&mut medium) };
        if result.is_some() {
            paths.push(path);
        } else {
            incomplete = true;
        }
    }
    if paths.is_empty() {
        return None;
    }
    let (sender, receiver) = async_channel::bounded(1);
    let _ = sender.try_send(PromiseDelivery { paths, incomplete });
    Some((receiver, directory))
}

fn write_stream(stream: &IStream, path: &Path) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let mut read: u32 = 0;
        let status = unsafe {
            stream.Read(
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                Some(&mut read),
            )
        };
        if status.is_err() {
            return Err(std::io::Error::other(status.to_string()));
        }
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read as usize])?;
    }
    Ok(())
}

fn hglobal_bytes(handle: windows::Win32::Foundation::HGLOBAL) -> Option<Vec<u8>> {
    if handle.0.is_null() {
        return None;
    }
    let size = unsafe { GlobalSize(handle) };
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        return None;
    }
    if size == 0 {
        let _ = unsafe { GlobalUnlock(handle) };
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec() };
    let _ = unsafe { GlobalUnlock(handle) };
    Some(bytes)
}

fn decode_utf16(bytes: &[u8]) -> Option<String> {
    let units = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect::<Vec<_>>();
    (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
}

fn push_text(formats: &mut Vec<Representation>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let type_id = if text.starts_with("http://") || text.starts_with("https://") {
        "public.url"
    } else {
        "public.utf8-plain-text"
    };
    formats.push(Representation {
        item_index: 0,
        type_id: type_id.into(),
        data: text.as_bytes().to_vec(),
    });
}

fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    if header_size < 40 || header_size as usize > dib.len() {
        return None;
    }
    let width = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let height = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bits = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let colors = u32::from_le_bytes(dib[32..36].try_into().ok()?);
    let pixel_count = i64::from(width)
        .abs()
        .checked_mul(i64::from(height).abs())?;
    if width == 0
        || height == 0
        || pixel_count > 100_000_000
        || dib.len() > 512 * 1_048_576
        || !matches!(bits, 24 | 32)
        || !matches!(compression, 0 | 3)
    {
        return None;
    }
    let masks = if compression == 3 && header_size == 40 {
        12
    } else {
        0
    };
    let palette = if bits <= 8 {
        (if colors == 0 { 1u32 << bits } else { colors }) * 4
    } else {
        0
    };
    let offset = 14u32
        .checked_add(header_size)?
        .checked_add(masks)?
        .checked_add(palette)?;
    let file_size = 14usize.checked_add(dib.len())?;
    let file_size_u32 = u32::try_from(file_size).ok()?;
    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size_u32.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&(offset as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    let image = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).ok()?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

fn selection_for(
    target: Option<DropTarget>,
    files: bool,
    modifiers: MODIFIERKEYS_FLAGS,
    allowed: u32,
) -> (DropSelection, DROPEFFECT) {
    let shortcut = match (modifiers.contains(MK_CONTROL), modifiers.contains(MK_SHIFT)) {
        (true, true) => Some(StorageMode::Reference),
        (false, true) => Some(StorageMode::Moved),
        (true, false) => Some(StorageMode::Copy),
        _ => None,
    };
    let mut selection = DropSelection {
        shortcut,
        ..Default::default()
    };
    let Some(target) = target else {
        return (selection, DROPEFFECT_NONE);
    };
    let requested = if files {
        shortcut.unwrap_or(if target == DropTarget::Shelf {
            StorageMode::Reference
        } else {
            StorageMode::Copy
        })
    } else {
        StorageMode::Copy
    };
    let (mode, effect) = resolve_effect(requested, allowed);
    if effect == DROPEFFECT_NONE || (mode == StorageMode::Moved && allowed & DROPEFFECT_COPY.0 == 0)
    {
        return (selection, DROPEFFECT_NONE);
    }
    selection.target = Some(target);
    selection.storage = Some(mode);
    (selection, effect)
}

fn destination(target: DropTarget, mode: StorageMode) -> (Zone, Option<[u8; 16]>) {
    match target {
        DropTarget::Shelf if mode != StorageMode::Moved => (Zone::Shelf, None),
        DropTarget::Collection(id) => (Zone::Library, Some(id)),
        _ => (Zone::Library, None),
    }
}

fn operation(mode: StorageMode) -> DROPEFFECT {
    match mode {
        StorageMode::Reference => DROPEFFECT_LINK,
        StorageMode::Copy => DROPEFFECT_COPY,
        StorageMode::Moved => DROPEFFECT_MOVE,
    }
}

fn resolve_effect(mode: StorageMode, allowed: u32) -> (StorageMode, DROPEFFECT) {
    let requested = operation(mode);
    if allowed & requested.0 != 0 {
        return (mode, requested);
    }
    if mode == StorageMode::Moved && allowed & DROPEFFECT_COPY.0 != 0 {
        return (StorageMode::Copy, DROPEFFECT_COPY);
    }
    if mode == StorageMode::Reference && allowed & DROPEFFECT_COPY.0 != 0 {
        return (StorageMode::Reference, DROPEFFECT_COPY);
    }
    (mode, DROPEFFECT_NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_file_has_one_representation_and_only_drops_on_visible_targets() {
        use windows::Win32::{
            System::Ole::{OleInitialize, OleUninitialize},
            UI::{
                Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
                WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
            },
        };
        use windows::core::HSTRING;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("单个文件.txt");
        std::fs::write(&path, b"wdrop").unwrap();
        unsafe { OleInitialize(None).unwrap() };
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("wdrop-test"),
                WS_POPUP,
                0,
                0,
                1440,
                316,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        {
            let item: IShellItem = unsafe {
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).unwrap()
            };
            let data: IDataObject = unsafe { item.BindToHandler(None, &BHID_DataObject).unwrap() };
            let (send, received) = std::sync::mpsc::channel();
            let (events, updates) = std::sync::mpsc::channel();
            let registration = DropRegistration::new(
                hwnd.0,
                Arc::new(Mutex::new(Some(Arc::new(move |incoming| {
                    send.send(incoming).is_ok()
                })))),
                Arc::new(Mutex::new(Some(Arc::new(move |event| {
                    events.send(event).unwrap()
                })))),
                || vec![([1; 16], "Work".into(), "blue".into())],
            )
            .unwrap();
            let target = &registration._target;
            let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.;
            let position = |left: f32, top: f32| POINTL {
                x: (left * scale) as i32,
                y: (top * scale) as i32,
            };
            let width = 1440. / scale;
            let height = 316. / scale;
            let shelf = position(width * 0.25, 85.);
            let gap = position(width * 0.5, 85.);
            let folder = position(width * 0.75, height - 77.);
            let allowed = DROPEFFECT_COPY | DROPEFFECT_LINK | DROPEFFECT_MOVE;
            let mut effect = allowed;
            unsafe {
                target
                    .DragEnter(&data, Default::default(), shelf, &mut effect)
                    .unwrap()
            };
            assert_eq!(effect, DROPEFFECT_LINK);
            let DropEvent::Entered { hover, .. } = updates.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!((hover.files, hover.promised), (1, 0));
            unsafe { target.DragOver(MK_SHIFT, shelf, &mut effect).unwrap() };
            assert_eq!(effect, DROPEFFECT_MOVE);
            unsafe {
                target
                    .Drop(&data, Default::default(), gap, &mut effect)
                    .unwrap()
            };
            assert_eq!(effect, DROPEFFECT_NONE);
            assert!(received.try_recv().is_err());
            effect = allowed;
            unsafe {
                target
                    .DragEnter(&data, Default::default(), shelf, &mut effect)
                    .unwrap();
                target
                    .Drop(&data, Default::default(), folder, &mut effect)
                    .unwrap();
            }
            assert_eq!(effect, DROPEFFECT_COPY);
            let incoming = received.try_recv().unwrap();
            assert_eq!(incoming.zone, Zone::Library);
            assert_eq!(incoming.mode, StorageMode::Copy);
            assert_eq!(incoming.collection, Some([1; 16]));
            assert_eq!(incoming.copy.file_paths.len(), 1);
            assert_eq!(incoming.copy.file_paths[0].file_name(), path.file_name());
            assert_eq!(
                std::fs::read(&incoming.copy.file_paths[0]).unwrap(),
                b"wdrop"
            );
            assert!(incoming.copy.formats.is_empty() && incoming.pending.is_none());
        }
        unsafe {
            DestroyWindow(hwnd).unwrap();
            OleUninitialize();
        }
    }

    #[test]
    fn file_shortcuts_redirect_cut_but_web_content_always_copies_to_the_chosen_target() {
        let allowed = (DROPEFFECT_LINK | DROPEFFECT_MOVE | DROPEFFECT_COPY).0;
        let shelf = Some(DropTarget::Shelf);
        let library = Some(DropTarget::Library);
        for (target, files, modifiers, storage, zone) in [
            (
                shelf,
                true,
                Default::default(),
                StorageMode::Reference,
                Zone::Shelf,
            ),
            (shelf, true, MK_CONTROL, StorageMode::Copy, Zone::Shelf),
            (shelf, true, MK_SHIFT, StorageMode::Moved, Zone::Library),
            (
                library,
                true,
                MK_CONTROL | MK_SHIFT,
                StorageMode::Reference,
                Zone::Library,
            ),
            (library, false, MK_SHIFT, StorageMode::Copy, Zone::Library),
            (
                shelf,
                false,
                MK_CONTROL | MK_SHIFT,
                StorageMode::Copy,
                Zone::Shelf,
            ),
        ] {
            let (selection, effect) = selection_for(target, files, modifiers, allowed);
            assert_eq!(selection.storage, Some(storage));
            assert_eq!(effect, operation(storage));
            assert_eq!(destination(selection.target.unwrap(), storage).0, zone);
        }
        assert_eq!(
            selection_for(None, true, MK_SHIFT, allowed).1,
            DROPEFFECT_NONE
        );
    }

    #[test]
    fn text_drop_maps_web_addresses_to_url_representations() {
        let mut formats = Vec::new();
        push_text(&mut formats, "  https://example.invalid/path  ");
        assert_eq!(formats.len(), 1);
        assert_eq!(formats[0].type_id, "public.url");
        assert_eq!(formats[0].data, b"https://example.invalid/path");

        formats.clear();
        push_text(&mut formats, "A note from a text editor");
        assert_eq!(formats[0].type_id, "public.utf8-plain-text");
    }

    #[test]
    fn unicode_text_decoding_stops_at_the_terminator() {
        assert_eq!(decode_utf16(&[b'h', 0, b'i', 0, 0, 0]), Some("hi".into()));
        assert_eq!(decode_utf16(&[0, 0]), None);
    }

    #[test]
    fn requested_drop_operation_respects_source_effect_mask() {
        assert_eq!(
            resolve_effect(StorageMode::Moved, DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0),
            (StorageMode::Moved, DROPEFFECT_MOVE)
        );
        assert_eq!(
            resolve_effect(StorageMode::Moved, DROPEFFECT_COPY.0),
            (StorageMode::Copy, DROPEFFECT_COPY)
        );
        assert_eq!(
            resolve_effect(StorageMode::Reference, DROPEFFECT_COPY.0),
            (StorageMode::Reference, DROPEFFECT_COPY)
        );
        assert_eq!(
            resolve_effect(StorageMode::Copy, DROPEFFECT_LINK.0),
            (StorageMode::Copy, DROPEFFECT_NONE)
        );
    }
}
