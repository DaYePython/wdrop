use super::{ClipboardError, ClipboardSnapshot};
use arboard::{Clipboard, ImageData};
use std::{
    ffi::OsString,
    io::Cursor,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::Mutex,
};
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_domain::Representation;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
            GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
        },
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

static MEDIA_WRITE_SEQUENCE: Mutex<u32> = Mutex::new(0);

pub struct ClipboardReader {
    clipboard: Clipboard,
    sequence: u32,
}

impl ClipboardReader {
    pub fn new() -> Result<Self, ClipboardError> {
        let clipboard =
            Clipboard::new().map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
        Ok(Self {
            clipboard,
            sequence: clipboard_sequence(),
        })
    }

    pub fn reset(&mut self) {
        self.sequence = clipboard_sequence();
    }

    pub fn poll(&mut self, policy: &RegisteredPreferenceDefaults) -> Option<ClipboardSnapshot> {
        let sequence = clipboard_sequence();
        if sequence == 0 || sequence == self.sequence {
            return None;
        }
        if sequence == *MEDIA_WRITE_SEQUENCE.try_lock().ok()? {
            self.sequence = sequence;
            return None;
        }

        let source = clipboard_source();
        if source
            .as_ref()
            .is_some_and(|(id, _)| is_ignored_app(&policy.clipboard_ignored_apps, id))
        {
            self.sequence = sequence;
            return None;
        }

        let text = self.clipboard.get_text();
        let maximum_image_size =
            (policy.clipboard_maximum_item_size_mb.max(1) as usize).saturating_mul(1_048_576);
        let raw_images = registered_image_formats(maximum_image_size);
        let image = if raw_images.is_empty() {
            self.clipboard.get_image().ok()
        } else {
            None
        };
        if text.is_err() && image.is_none() && raw_images.is_empty() {
            return None;
        }

        let mut formats = Vec::with_capacity(raw_images.len() + 2);
        if let Some(text) = text.ok().filter(|text| !text.is_empty()) {
            formats.push(Representation::plain_text(&text));
        }
        formats.extend(raw_images);
        if let Some(image) = image
            && let Some(data) = rgba_to_bmp(image.width, image.height, &image.bytes)
            && data.len() <= maximum_image_size
        {
            formats.push(Representation {
                item_index: 0,
                type_id: "com.microsoft.bmp".into(),
                data,
            });
        }
        self.sequence = sequence;
        if formats.is_empty() {
            return None;
        }
        let (source_app, source_app_name) = source
            .map(|(id, name)| (Some(id), Some(name)))
            .unwrap_or_default();
        Some(ClipboardSnapshot {
            formats,
            file_paths: Vec::new(),
            source_app,
            source_app_name,
        })
    }
}

fn clipboard_image(formats: &[Representation]) -> Option<ImageData<'static>> {
    formats.iter().find_map(|format| {
        if !matches!(
            format.type_id.as_str(),
            "public.png"
                | "public.jpeg"
                | "public.tiff"
                | "public.heic"
                | "com.compuserve.gif"
                | "org.webmproject.webp"
                | "public.webp"
                | "com.microsoft.bmp"
        ) {
            return None;
        }
        let mut reader = image::ImageReader::new(Cursor::new(&format.data))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().ok()?.into_rgba8();
        Some(ImageData {
            width: image.width() as usize,
            height: image.height() as usize,
            bytes: image.into_raw().into(),
        })
    })
}

pub fn write_clipboard_media(formats: &[Representation]) -> Result<(), ClipboardError> {
    let mut sequence = MEDIA_WRITE_SEQUENCE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut clipboard =
        Clipboard::new().map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
    if let Some(image) = clipboard_image(formats) {
        clipboard
            .set_image(image)
            .map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
        *sequence = clipboard_sequence();
        return Ok(());
    }
    let paths = formats
        .iter()
        .filter(|format| format.type_id == "public.file-url")
        .map(|format| {
            gpui::http_client::Url::parse(std::str::from_utf8(&format.data).ok()?)
                .ok()?
                .to_file_path()
                .ok()
        })
        .collect::<Option<Vec<_>>>()
        .filter(|paths| !paths.is_empty())
        .ok_or(ClipboardError::ItemCreation)?;
    clipboard
        .set()
        .file_list(&paths)
        .map_err(|error| ClipboardError::Unavailable(error.to_string()))
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Option<Self> {
        (unsafe { OpenClipboard(std::ptr::null_mut()) } != 0).then_some(Self)
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn registered_image_formats(maximum_size: usize) -> Vec<Representation> {
    let Some(_clipboard) = ClipboardGuard::open() else {
        return Vec::new();
    };
    let mut representations = Vec::new();
    let mut current_format = 0;
    loop {
        let format = unsafe { EnumClipboardFormats(current_format) };
        if format == 0 {
            break;
        }
        current_format = format;
        let Some(name) = clipboard_format_name(format) else {
            continue;
        };
        if !is_registered_image_format(&name) {
            continue;
        }
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            continue;
        }
        let size = unsafe { GlobalSize(handle) };
        if size == 0 || size > maximum_size {
            continue;
        }
        let data = unsafe { GlobalLock(handle) };
        if data.is_null() {
            continue;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec() };
        unsafe {
            GlobalUnlock(handle);
        }
        let Some(representation) = image_representation(&name, bytes) else {
            continue;
        };
        if !representations
            .iter()
            .any(|existing: &Representation| existing.type_id == representation.type_id)
        {
            representations.push(representation);
        }
    }
    representations
}

fn clipboard_format_name(format: u32) -> Option<String> {
    let mut name = [0u16; 256];
    let length = unsafe { GetClipboardFormatNameW(format, name.as_mut_ptr(), name.len() as i32) };
    (length > 0).then(|| String::from_utf16_lossy(&name[..length as usize]))
}

fn is_registered_image_format(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    name.starts_with("image/")
        || matches!(
            name.as_str(),
            "bmp" | "gif" | "jfif" | "jpeg" | "jpg" | "png" | "tif" | "tiff" | "webp"
        )
}

fn image_representation(name: &str, data: Vec<u8>) -> Option<Representation> {
    if !is_registered_image_format(name) {
        return None;
    }
    let type_id = match image::guess_format(&data).ok()? {
        image::ImageFormat::Bmp => "com.microsoft.bmp",
        image::ImageFormat::Gif => "com.compuserve.gif",
        image::ImageFormat::Jpeg => "public.jpeg",
        image::ImageFormat::Png => "public.png",
        image::ImageFormat::Tiff => "public.tiff",
        image::ImageFormat::WebP => "org.webmproject.webp",
        _ => return None,
    };
    Some(Representation {
        item_index: 0,
        type_id: type_id.into(),
        data,
    })
}

fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn clipboard_source() -> Option<(String, String)> {
    let owner = unsafe { GetClipboardOwner() };
    source_process(owner).or_else(|| {
        let foreground = unsafe { GetForegroundWindow() };
        (foreground != owner)
            .then(|| source_process(foreground))
            .flatten()
    })
}

pub(super) fn drag_source() -> Option<(String, String)> {
    source_process(unsafe { GetForegroundWindow() })
}

fn source_process(window: HWND) -> Option<(String, String)> {
    if window.is_null() {
        return None;
    }
    let mut process_id = 0;
    unsafe {
        GetWindowThreadProcessId(window, &mut process_id);
    }
    if process_id == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return None;
    }
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    let queried =
        unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } != 0;
    unsafe {
        CloseHandle(process);
    }
    if !queried || length == 0 {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&path[..length as usize]));
    let is_webview = path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .eq_ignore_ascii_case("msedgewebview2.exe")
    });
    let path = if is_webview {
        super::icons::webview_host_process_path(process_id).unwrap_or(path)
    } else {
        path
    };
    let executable = path.file_name()?.to_string_lossy().into_owned();
    let id = path.to_string_lossy().into_owned();
    let name = application_name(&executable);
    Some((id, name))
}

fn is_ignored_app(ignored_apps: &[String], source_app: &str) -> bool {
    let executable = Path::new(source_app)
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new(source_app))
        .to_string_lossy();
    ignored_apps.iter().any(|ignored| {
        ignored.eq_ignore_ascii_case(source_app) || ignored.eq_ignore_ascii_case(&executable)
    })
}

fn application_name(executable: &str) -> String {
    super::icons::application_name(executable)
}

fn rgba_to_bmp(width: usize, height: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    let width_i32 = i32::try_from(width).ok()?;
    let height_i32 = i32::try_from(height).ok()?;
    if width_i32 == 0 || height_i32 == 0 {
        return None;
    }
    let pixel_bytes = width.checked_mul(height)?.checked_mul(4)?;
    if rgba.len() != pixel_bytes {
        return None;
    }
    let file_size = 54usize.checked_add(pixel_bytes)?;
    let file_size_u32 = u32::try_from(file_size).ok()?;
    let pixel_bytes_u32 = u32::try_from(pixel_bytes).ok()?;
    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size_u32.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&width_i32.to_le_bytes());
    bmp.extend_from_slice(&(-height_i32).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&32u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_bytes_u32.to_le_bytes());
    bmp.extend_from_slice(&[0; 16]);
    for pixel in rgba.chunks_exact(4) {
        bmp.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    Some(bmp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    #[test]
    fn clipboard_image_skips_broken_formats_and_restores_recorded_pixels() {
        let mut formats = vec![Representation {
            item_index: 0,
            type_id: "public.png".into(),
            data: vec![0, 1, 2],
        }];
        assert!(clipboard_image(&formats).is_none());
        let pixels = [10, 20, 30, 255, 70, 80, 90, 255];
        formats.push(Representation {
            item_index: 0,
            type_id: "com.microsoft.bmp".into(),
            data: rgba_to_bmp(1, 2, &pixels).unwrap(),
        });
        let image = clipboard_image(&formats).unwrap();
        assert_eq!((image.width, image.height), (1, 2));
        assert_eq!(image.bytes.as_ref(), pixels);
    }

    #[test]
    fn rgba_images_are_encoded_as_top_down_bmp() {
        let bmp = rgba_to_bmp(1, 1, &[10, 20, 30, 255]).unwrap();

        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 58);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -1);
        assert_eq!(&bmp[54..], &[30, 20, 10, 255]);
        assert!(rgba_to_bmp(2, 1, &[1, 2, 3, 4]).is_none());
    }

    #[test]
    fn common_browser_processes_get_human_readable_names() {
        assert_eq!(application_name("msedge.exe"), "Microsoft Edge");
        assert_eq!(application_name("chrome.exe"), "Google Chrome");
        assert_eq!(application_name("other.exe"), "other");
    }

    #[test]
    fn registered_jpeg_format_preserves_gif_bytes_as_gif() {
        let mut data = Vec::new();
        let frames =
            [(Rgba([255, 0, 0, 255]), 100), (Rgba([0, 0, 255, 255]), 200)].map(|(color, delay)| {
                Frame::from_parts(
                    RgbaImage::from_pixel(16, 8, color),
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay, 1),
                )
            });
        GifEncoder::new(&mut data).encode_frames(frames).unwrap();

        let representation = image_representation("image/jpeg", data.clone()).unwrap();

        assert_eq!(representation.type_id, "com.compuserve.gif");
        assert_eq!(representation.data, data);
        assert!(image_representation("HTML Format", data).is_none());
    }

    #[test]
    fn ignored_app_names_match_full_executable_paths() {
        let ignored = vec!["Ditto.exe".to_owned()];
        assert!(is_ignored_app(
            &ignored,
            r"C:\Program Files\Ditto\Ditto.exe"
        ));
        assert!(is_ignored_app(&ignored, "Ditto.exe"));
        assert!(!is_ignored_app(&ignored, r"C:\Program Files\Other\app.exe"));
    }
}
