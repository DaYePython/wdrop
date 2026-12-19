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
        Shell::{ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW},
        WindowsAndMessaging::{
            DI_NORMAL, DestroyIcon, DrawIconEx, HICON, IDI_APPLICATION, LoadIconW,
        },
    },
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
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

#[derive(Clone, Copy)]
struct ApplicationAlias {
    executable: Option<&'static str>,
    name: &'static str,
}

struct ProcessEntry {
    process_id: u32,
    parent_process_id: u32,
    executable: String,
}

pub fn source_application_icon(source_app: &str) -> Option<SourceApplicationIcon> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<SourceApplicationIcon>>>> = OnceLock::new();
    let key = source_app.to_ascii_lowercase();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(Some(icon)) = cache.lock().ok()?.get(&key) {
        return Some(icon.clone());
    }
    let icon = source_executable_path(source_app)
        .and_then(|path| executable_icon(&path))
        .or_else(|| {
            application_alias(source_app)
                .is_none_or(|alias| alias.executable.is_some())
                .then(generic_application_icon)
                .flatten()
        });
    if let Some(icon) = &icon {
        if let Ok(mut cache) = cache.lock() {
            cache.insert(key, Some(icon.clone()));
        }
    }
    icon
}

pub fn source_application_name(source_app: &str) -> Option<String> {
    if let Some(alias) = application_alias(source_app) {
        return Some(alias.name.to_owned());
    }
    if is_bundle_identifier(source_app) {
        return source_app
            .rsplit('.')
            .next()
            .filter(|component| !component.is_empty())
            .map(bundle_component_name);
    }
    let executable = Path::new(source_app)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| source_app.to_owned());
    let name = application_name(&executable);
    (!name.is_empty()).then_some(name)
}

fn source_executable_path(source_app: &str) -> Option<PathBuf> {
    if let Some(alias) = application_alias(source_app) {
        return alias.executable.and_then(find_executable_path);
    }
    if is_bundle_identifier(source_app) {
        return None;
    }
    let path = Path::new(source_app);
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let executable = path.file_name()?.to_string_lossy();
    find_executable_path(&executable)
}

fn application_alias(source_app: &str) -> Option<ApplicationAlias> {
    let identifier = source_app.trim().to_ascii_lowercase();
    let (executable, name) = match identifier.as_str() {
        "com.1password.1password" | "com.agilebits.onepassword7" => {
            (Some("1Password.exe"), "1Password")
        }
        "com.bitwarden.desktop" => (Some("Bitwarden.exe"), "Bitwarden"),
        "com.apple.passwords" => (None, "Passwords"),
        "com.apple.keychainaccess" => (None, "Keychain Access"),
        "com.google.chrome" => (Some("chrome.exe"), "Google Chrome"),
        "org.mozilla.firefox" => (Some("firefox.exe"), "Mozilla Firefox"),
        "com.microsoft.edgemac" => (Some("msedge.exe"), "Microsoft Edge"),
        "com.microsoft.vscode" => (Some("Code.exe"), "Visual Studio Code"),
        "com.tinyspeck.slackmacgap" => (Some("slack.exe"), "Slack"),
        "com.tencent.qq" | "com.tencent.qqmac" => (Some("QQ.exe"), "QQ"),
        "com.tencent.xinwechat" | "com.tencent.wechat" => (Some("WeChat.exe"), "WeChat"),
        "com.apple.finder" => (None, "Finder"),
        "com.apple.notes" => (None, "Notes"),
        _ => return None,
    };
    Some(ApplicationAlias { executable, name })
}

fn is_bundle_identifier(source_app: &str) -> bool {
    !source_app.contains('/')
        && !source_app.contains(char::from(92))
        && !source_app.to_ascii_lowercase().ends_with(".exe")
        && source_app.split('.').count() >= 2
}

fn bundle_component_name(component: &str) -> String {
    let mut characters = component.chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    first.to_uppercase().chain(characters).collect()
}

fn find_executable_path(executable: &str) -> Option<PathBuf> {
    registered_executable_path(executable)
        .or_else(|| running_process_path(executable))
        .or_else(|| path_executable_path(executable))
        .or_else(|| {
            (!executable.to_ascii_lowercase().ends_with(".exe"))
                .then(|| find_executable_path(&format!("{executable}.exe")))
                .flatten()
        })
}

fn registered_executable_path(executable: &str) -> Option<PathBuf> {
    let key_path = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{executable}");
    let value = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|hive| {
            RegKey::predef(hive)
                .open_subkey(&key_path)
                .ok()?
                .get_value::<String, _>("")
                .ok()
        })?;
    let path = PathBuf::from(value.trim().trim_matches('"'));
    path.is_file().then_some(path)
}

fn path_executable_path(executable: &str) -> Option<PathBuf> {
    let search_path = std::env::var_os("PATH")?;
    std::env::split_paths(&search_path)
        .map(|directory| directory.join(executable))
        .find(|path| path.is_file())
}

fn running_process_path(executable: &str) -> Option<PathBuf> {
    process_entries()?
        .into_iter()
        .filter(|entry| entry.executable.eq_ignore_ascii_case(executable))
        .find_map(|entry| process_image_path(entry.process_id))
}

pub(super) fn webview_host_process_path(process_id: u32) -> Option<PathBuf> {
    let entries = process_entries()?;
    let host_id = webview_host_process_id(process_id, &entries)?;
    process_image_path(host_id)
}

fn process_entries() -> Option<Vec<ProcessEntry>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot.is_null() || snapshot as isize == -1 {
        return None;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut processes = Vec::new();
    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(entry.szExeFile.len());
                processes.push(ProcessEntry {
                    process_id: entry.th32ProcessID,
                    parent_process_id: entry.th32ParentProcessID,
                    executable: String::from_utf16_lossy(&entry.szExeFile[..end]),
                });
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    Some(processes)
}

fn webview_host_process_id(process_id: u32, processes: &[ProcessEntry]) -> Option<u32> {
    let mut current = processes
        .iter()
        .find(|entry| entry.process_id == process_id)?;
    if !current
        .executable
        .eq_ignore_ascii_case("msedgewebview2.exe")
    {
        return None;
    }
    loop {
        let parent = processes
            .iter()
            .find(|entry| entry.process_id == current.parent_process_id)?;
        if !parent.executable.eq_ignore_ascii_case("msedgewebview2.exe") {
            return Some(parent.process_id);
        }
        current = parent;
    }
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
        icon = shell_icon(path.as_ptr())?;
    }
    let image = render_icon(icon);
    unsafe {
        DestroyIcon(icon);
    }
    image
}

fn generic_application_icon() -> Option<SourceApplicationIcon> {
    let icon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
    (!icon.is_null()).then(|| render_icon(icon)).flatten()
}

fn shell_icon(path: *const u16) -> Option<HICON> {
    let mut info = SHFILEINFOW::default();
    let returned = unsafe {
        SHGetFileInfoW(
            path,
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    (returned != 0 && !info.hIcon.is_null()).then_some(info.hIcon)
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
    unsafe {
        std::ptr::write_bytes(
            pixels.cast::<u8>(),
            0,
            EDGE as usize * EDGE as usize * std::mem::size_of::<u32>(),
        );
    }
    let drawn = unsafe { DrawIconEx(dc, 0, 0, icon, EDGE, EDGE, 0, null_mut(), DI_NORMAL) } != 0;
    let bgra = if drawn {
        let pixels = unsafe {
            std::slice::from_raw_parts(pixels.cast::<u8>(), EDGE as usize * EDGE as usize * 4)
        };
        Some(pixels.to_vec())
    } else {
        None
    };
    unsafe {
        SelectObject(dc, previous);
        DeleteObject(bitmap as HGDIOBJ);
        DeleteDC(dc);
    }
    let bgra = bgra?;
    let tint = average_color(&bgra);
    let image = RgbaImage::from_raw(EDGE as u32, EDGE as u32, bgra)?;
    Some((Arc::new(RenderImage::new(vec![Frame::new(image)])), tint))
}

fn average_color(bgra: &[u8]) -> Option<gpui::Rgba> {
    let mut sums = [0u64; 3];
    let mut alpha = 0u64;
    let mut pixels = 0usize;
    for pixel in bgra.chunks_exact(4) {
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
    let [b, g, r] = sums.map(|sum| sum as f32 / (alpha as f32 * 255.));
    Some(gpui::Rgba {
        r,
        g,
        b,
        a: alpha as f32 / (pixels as f32 * 255.),
    })
}

pub(super) fn application_name(executable: &str) -> String {
    let lower = executable.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "chrome" => "Google Chrome".into(),
        "msedge" => "Microsoft Edge".into(),
        "msedgewebview2" => "Microsoft Edge WebView2".into(),
        "firefox" => "Mozilla Firefox".into(),
        "brave" => "Brave".into(),
        "opera" => "Opera".into(),
        "iexplore" => "Internet Explorer".into(),
        "explorer" => "File Explorer".into(),
        "winword" => "Microsoft Word".into(),
        "excel" => "Microsoft Excel".into(),
        "powerpnt" => "Microsoft PowerPoint".into(),
        "qq" | "com.tencent.qq" => "QQ".into(),
        "qqbrowser" => "QQ Browser".into(),
        "wechat" | "weixin" | "com.tencent.weixin" => "WeChat".into(),
        "code" => "Visual Studio Code".into(),
        "devenv" => "Visual Studio".into(),
        "slack" => "Slack".into(),
        "discord" => "Discord".into(),
        "telegram" => "Telegram".into(),
        "notepad" => "Notepad".into(),
        _ if lower.ends_with(".exe") => executable[..executable.len() - 4].to_owned(),
        _ => executable.to_owned(),
    }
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

    #[test]
    fn source_application_names_cover_process_aliases() {
        assert_eq!(
            super::source_application_name(r"C:\QQ\Bin\QQ.exe"),
            Some("QQ".into())
        );
        assert_eq!(
            super::source_application_name("msedgewebview2"),
            Some("Microsoft Edge WebView2".into())
        );
        assert_eq!(
            super::source_application_name("com.tencent.qq"),
            Some("QQ".into())
        );
        assert_eq!(
            super::source_application_name("com.1password.1password"),
            Some("1Password".into())
        );
        assert_eq!(
            super::source_application_name("com.apple.Passwords"),
            Some("Passwords".into())
        );
        assert_eq!(
            super::source_application_name("com.apple.keychainaccess"),
            Some("Keychain Access".into())
        );
        assert!(super::source_application_icon("com.apple.Passwords").is_none());
        assert!(super::source_application_icon("org.example.unavailable-app").is_some());
        assert_eq!(
            super::application_alias("com.1password.1password").and_then(|alias| alias.executable),
            Some("1Password.exe")
        );
    }

    #[test]
    fn nested_webview_processes_resolve_to_the_host_application() {
        let processes = [
            super::ProcessEntry {
                process_id: 10,
                parent_process_id: 1,
                executable: "Teams.exe".into(),
            },
            super::ProcessEntry {
                process_id: 20,
                parent_process_id: 10,
                executable: "msedgewebview2.exe".into(),
            },
            super::ProcessEntry {
                process_id: 30,
                parent_process_id: 20,
                executable: "msedgewebview2.exe".into(),
            },
        ];
        assert_eq!(super::webview_host_process_id(30, &processes), Some(10));
        assert_eq!(super::webview_host_process_id(10, &processes), None);
    }

    fn explorer_executable() -> PathBuf {
        std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("explorer.exe")
    }
}
