use super::{ClipboardError, ClipboardSnapshot};
use arboard::Clipboard;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_domain::Representation;
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        DataExchange::{GetClipboardOwner, GetClipboardSequenceNumber},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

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

        let source = clipboard_source();
        if source
            .as_ref()
            .is_some_and(|(id, _)| is_ignored_app(&policy.clipboard_ignored_apps, id))
        {
            self.sequence = sequence;
            return None;
        }

        let text = self.clipboard.get_text();
        let image = self.clipboard.get_image();
        if text.is_err() && image.is_err() {
            return None;
        }

        let mut formats = Vec::with_capacity(2);
        if let Some(text) = text.ok().filter(|text| !text.is_empty()) {
            formats.push(Representation::plain_text(&text));
        }
        if let Some(image) = image.ok()
            && let Some(data) = rgba_to_bmp(image.width, image.height, &image.bytes)
            && data.len()
                <= (policy.clipboard_maximum_item_size_mb.max(1) as usize).saturating_mul(1_048_576)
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

fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn clipboard_source() -> Option<(String, String)> {
    let owner = unsafe { GetClipboardOwner() };
    if owner.is_null() {
        return None;
    }
    let mut process_id = 0;
    unsafe {
        GetWindowThreadProcessId(owner, &mut process_id);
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
    match executable.to_ascii_lowercase().as_str() {
        "chrome.exe" => "Google Chrome".into(),
        "msedge.exe" => "Microsoft Edge".into(),
        "firefox.exe" => "Mozilla Firefox".into(),
        "brave.exe" => "Brave".into(),
        "opera.exe" => "Opera".into(),
        "iexplore.exe" => "Internet Explorer".into(),
        "explorer.exe" => "File Explorer".into(),
        "winword.exe" => "Microsoft Word".into(),
        "excel.exe" => "Microsoft Excel".into(),
        "powerpnt.exe" => "Microsoft PowerPoint".into(),
        _ => executable
            .strip_suffix(".exe")
            .unwrap_or(executable)
            .to_owned(),
    }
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
