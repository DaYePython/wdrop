use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::{
    collections::HashMap,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
    },
    System::LibraryLoader::GetModuleHandleW,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::{
        Shell::ExtractIconExW,
        WindowsAndMessaging::{
            DI_NORMAL, DestroyIcon, DrawIconEx, HICON, IDI_APPLICATION, LoadIconW,
        },
    },
};

const APP_ICON_RESOURCE_ID: u16 = 101;

pub(super) fn application_icon() -> HICON {
    static ICON: OnceLock<usize> = OnceLock::new();
    *ICON.get_or_init(|| unsafe {
        let instance = GetModuleHandleW(null());
        let icon = if instance.is_null() {
            std::ptr::null_mut()
        } else {
            LoadIconW(instance, APP_ICON_RESOURCE_ID as *const u16)
        };
        let icon = if icon.is_null() {
            LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
        } else {
            icon
        };
        icon as usize
    }) as HICON
}

type SourceApplicationIcon = (Arc<RenderImage>, Option<gpui::Rgba>);

pub fn source_application_icon(source_app: &str) -> Option<SourceApplicationIcon> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<SourceApplicationIcon>>>> = OnceLock::new();
    let key = source_app.to_ascii_lowercase();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(icon) = cache.lock().ok()?.get(&key) {
        return icon.clone();
    }
    let icon = source_executable_path(source_app).and_then(|path| executable_icon(&path));
    if let Ok(mut cache) = cache.lock() {
        cache.insert(key, icon.clone());
    }
    icon
}

fn source_executable_path(source_app: &str) -> Option<PathBuf> {
    let path = Path::new(source_app);
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let executable = path.file_name()?.to_string_lossy();
    running_process_path(&executable)
}

fn running_process_path(executable: &str) -> Option<PathBuf> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot.is_null() || snapshot as isize == -1 {
        return None;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut result = None;
    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if name.eq_ignore_ascii_case(executable)
                    && let Some(path) = process_image_path(entry.th32ProcessID)
                {
                    result = Some(path);
                    break;
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    result
}

fn process_image_path(process_id: u32) -> Option<PathBuf> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return None;
    }
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    let queried =
        unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0 };
    unsafe {
        CloseHandle(process);
    }
    (queried && length > 0).then(|| PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

fn executable_icon(path: &Path) -> Option<SourceApplicationIcon> {
    let path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut icon: HICON = null_mut();
    if unsafe { ExtractIconExW(path.as_ptr(), 0, &mut icon, null_mut(), 1) } == 0 || icon.is_null()
    {
        return None;
    }
    let image = render_icon(icon);
    unsafe {
        DestroyIcon(icon);
    }
    image
}

fn render_icon(icon: HICON) -> Option<SourceApplicationIcon> {
    const EDGE: i32 = 64;
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    if dc.is_null() {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: EDGE,
            biHeight: -EDGE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = null_mut();
    let bitmap = unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0) };
    if bitmap.is_null() || pixels.is_null() {
        if !bitmap.is_null() {
            unsafe { DeleteObject(bitmap as HGDIOBJ) };
        }
        unsafe { DeleteDC(dc) };
        return None;
    }
    let previous = unsafe { SelectObject(dc, bitmap as HGDIOBJ) };
    if previous.is_null() || previous as isize == -1 {
        unsafe {
            DeleteObject(bitmap as HGDIOBJ);
            DeleteDC(dc);
        }
        return None;
    }
    let drawn = unsafe { DrawIconEx(dc, 0, 0, icon, EDGE, EDGE, 0, null_mut(), DI_NORMAL) } != 0;
    let rgba = if drawn {
        let bgra = unsafe {
            std::slice::from_raw_parts(pixels.cast::<u8>(), EDGE as usize * EDGE as usize * 4)
        };
        let mut rgba = Vec::with_capacity(bgra.len());
        for pixel in bgra.chunks_exact(4) {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        Some(rgba)
    } else {
        None
    };
    unsafe {
        SelectObject(dc, previous);
        DeleteObject(bitmap as HGDIOBJ);
        DeleteDC(dc);
    }
    let rgba = rgba?;
    let tint = average_color(&rgba);
    let image = RgbaImage::from_raw(EDGE as u32, EDGE as u32, rgba)?;
    Some((Arc::new(RenderImage::new(vec![Frame::new(image)])), tint))
}

fn average_color(rgba: &[u8]) -> Option<gpui::Rgba> {
    let mut sums = [0u64; 3];
    let mut alpha = 0u64;
    let mut pixels = 0usize;
    for pixel in rgba.chunks_exact(4) {
        let weight = u64::from(pixel[3]);
        alpha += weight;
        pixels += 1;
        for (sum, channel) in sums.iter_mut().zip(&pixel[..3]) {
            *sum += weight * u64::from(*channel);
        }
    }
    if alpha == 0 || pixels == 0 {
        return None;
    }
    Some(gpui::Rgba {
        r: sums[0] as f32 / (alpha as f32 * 255.),
        g: sums[1] as f32 / (alpha as f32 * 255.),
        b: sums[2] as f32 / (alpha as f32 * 255.),
        a: alpha as f32 / (pixels as f32 * 255.),
    })
}

#[cfg(test)]
mod tests {
    use super::{executable_icon, source_application_icon};
    use std::path::PathBuf;

    #[test]
    fn windows_executable_icon_has_visible_pixels() {
        let executable = explorer_executable();
        let (icon, _) = executable_icon(&executable).expect("extract Explorer icon");
        let pixels = icon.as_bytes(0).expect("read rendered icon pixels");
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn source_app_path_resolves_to_a_renderable_icon() {
        let executable = explorer_executable();
        let icon = source_application_icon(&executable.to_string_lossy());
        assert!(icon.is_some());
    }

    fn explorer_executable() -> PathBuf {
        std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("explorer.exe")
    }
}
