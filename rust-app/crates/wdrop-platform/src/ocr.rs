use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write as IoWrite},
    path::{Component, Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Mutex, OnceLock},
};
use wdrop_domain::PreferenceKey as Pref;
use wdrop_platform_api::{ImageTextWord, OcrEngine, OcrResult};

#[cfg(target_os = "macos")]
type SystemTextRecognizer = wdrop_platform_macos::TextRecognizer;
#[cfg(windows)]
type SystemTextRecognizer = wdrop_platform_windows::TextRecognizer;
#[cfg(target_os = "linux")]
type SystemTextRecognizer = wdrop_platform_linux::TextRecognizer;

const PLUGIN_DIRECTORY: &str = "ocr/ppocrv6";
const PLUGIN_PROTOCOL: u32 = 1;
const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginManifest {
    engine: String,
    model: String,
    version: String,
    protocol_version: u32,
    #[serde(default)]
    executable: Option<String>,
    #[serde(default)]
    executables: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginRequest<'a> {
    request_id: u64,
    format: &'a str,
    width: Option<u32>,
    height: Option<u32>,
    image_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginResponse {
    request_id: u64,
    text: String,
    #[serde(default)]
    words: Vec<ImageTextWord>,
    error: Option<String>,
}

pub struct SelectedTextRecognizer {
    system: Option<SystemTextRecognizer>,
    pp_ocr: bool,
}

impl SelectedTextRecognizer {
    pub fn new() -> Option<Self> {
        let pp_ocr = OcrEngine::from_preference(&crate::Platform::preference_string(
            Pref::OCR_ENGINE,
            OcrEngine::System.preference_value(),
        )) == OcrEngine::PpOcrV6
            && pp_ocr_v6_installed();
        let system = SystemTextRecognizer::new();
        (pp_ocr || system.is_some()).then_some(Self { system, pp_ocr })
    }

    pub fn uses_pp_ocr(&self) -> bool {
        self.pp_ocr
    }

    pub fn recognize(&self, data: &[u8]) -> Option<String> {
        if data.is_empty() || data.len() > MAX_IMAGE_BYTES {
            return None;
        }
        if self.pp_ocr
            && let Some(result) = plugin_request(data, "encoded", None, None)
            && !result.text.trim().is_empty()
        {
            return Some(result.text);
        }
        self.system.as_ref()?.recognize(data)
    }

    pub fn preview_words(
        &self,
        width: u32,
        height: u32,
        gray: Vec<u8>,
    ) -> Option<Vec<ImageTextWord>> {
        if width == 0 || height == 0 || gray.len() > MAX_IMAGE_BYTES {
            return None;
        }
        if self.pp_ocr
            && let Some(result) = plugin_request(&gray, "gray8", Some(width), Some(height))
            && !result.words.is_empty()
        {
            return Some(result.words);
        }
        #[cfg(any(windows, target_os = "linux"))]
        return self.system.as_ref()?.preview_words(width, height, gray);
        #[cfg(target_os = "macos")]
        None
    }
}

pub fn pp_ocr_v6_installed() -> bool {
    installed_plugin().is_some()
}

pub fn pp_ocr_v6_supported() -> bool {
    plugin_target().is_some()
}

pub fn pp_ocr_v6_version() -> Option<String> {
    installed_plugin().map(|(manifest, _)| manifest.version)
}

pub fn install_pp_ocr_v6(archive_path: &Path, expected_sha256: &str) -> Result<String, String> {
    verify_sha256(archive_path, expected_sha256)?;
    let root =
        plugin_root().ok_or_else(|| "Application data directory is unavailable".to_owned())?;
    let staging = root.join(format!(
        ".staging-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos()
    ));
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
    let result = extract_archive(archive_path, &staging).and_then(|()| {
        let manifest = read_manifest(&staging)?;
        let executable = executable_path(&staging, &manifest)?;
        if !executable.is_file() {
            return Err("PP-OCRv6 helper is missing from the package".to_owned());
        }
        make_executable(&executable)?;
        let version = manifest.version.clone();
        let version_directory = root.join(&version);
        if version_directory.exists() {
            if let Ok(mut host) = plugin_host().lock() {
                host.stop();
            }
            let backup = root.join(format!(".previous-{}", std::process::id()));
            if backup.exists() {
                fs::remove_dir_all(&backup).map_err(|error| error.to_string())?;
            }
            fs::rename(&version_directory, &backup).map_err(|error| error.to_string())?;
            if let Err(error) = fs::rename(&staging, &version_directory) {
                let _ = fs::rename(&backup, &version_directory);
                return Err(error.to_string());
            }
            let _ = fs::remove_dir_all(backup);
        } else {
            fs::rename(&staging, &version_directory).map_err(|error| error.to_string())?;
        }
        crate::Platform::set_preference_string(Pref::OCR_PLUGIN_VERSION, &manifest.version);
        if let Ok(mut host) = plugin_host().lock() {
            host.stop();
        }
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_str() != Some(version.as_str())
                    && name
                        .to_str()
                        .is_some_and(|name| safe_component(name) && !name.starts_with('.'))
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(manifest.version)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

pub fn uninstall_pp_ocr_v6() -> Result<(), String> {
    if let Ok(mut host) = plugin_host().lock() {
        host.stop();
    }
    if let Some(root) = plugin_root()
        && root.exists()
    {
        fs::remove_dir_all(root).map_err(|error| error.to_string())?;
    }
    crate::Platform::remove_preference(Pref::OCR_PLUGIN_VERSION);
    Ok(())
}

fn plugin_request(
    image: &[u8],
    format: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> Option<OcrResult> {
    let mut host = plugin_host().lock().ok()?;
    host.request(image, format, width, height)
}

struct PluginHost {
    executable: Option<PathBuf>,
    child: Option<Child>,
    input: Option<ChildStdin>,
    output: Option<BufReader<ChildStdout>>,
    next_request_id: u64,
}

impl PluginHost {
    fn request(
        &mut self,
        image: &[u8],
        format: &str,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Option<OcrResult> {
        let (_, executable) = installed_plugin()?;
        if self.executable.as_ref() != Some(&executable) || self.child.is_none() {
            self.stop();
            self.start(executable).ok()?;
        }
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let request_id = self.next_request_id;
        let request = PluginRequest {
            request_id,
            format,
            width,
            height,
            image_base64: STANDARD.encode(image),
        };
        let response = match self.exchange(&request) {
            Ok(response) => response,
            Err(_) => {
                self.stop();
                return None;
            }
        };
        if response.request_id != request_id || response.error.is_some() {
            self.stop();
            return None;
        }
        let words = response
            .words
            .into_iter()
            .filter(|word| {
                !word.text.trim().is_empty()
                    && [word.left, word.top, word.width, word.height]
                        .into_iter()
                        .all(f32::is_finite)
                    && word.left >= 0.
                    && word.top >= 0.
                    && word.width > 0.
                    && word.height > 0.
                    && word.left + word.width <= 1.001
                    && word.top + word.height <= 1.001
            })
            .collect();
        Some(OcrResult {
            text: response.text,
            words,
        })
    }

    fn start(&mut self, executable: PathBuf) -> Result<(), String> {
        let mut child = Command::new(&executable)
            .arg("--stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        self.input = child.stdin.take();
        self.output = child.stdout.take().map(BufReader::new);
        self.executable = Some(executable);
        self.child = Some(child);
        if self.input.is_none() || self.output.is_none() {
            self.stop();
            return Err("PP-OCRv6 helper did not open its standard streams".to_owned());
        }
        Ok(())
    }

    fn exchange(&mut self, request: &PluginRequest<'_>) -> Result<PluginResponse, String> {
        let input = self
            .input
            .as_mut()
            .ok_or_else(|| "PP-OCRv6 helper input is closed".to_owned())?;
        serde_json::to_writer(&mut *input, request).map_err(|error| error.to_string())?;
        input.write_all(b"\n").map_err(|error| error.to_string())?;
        input.flush().map_err(|error| error.to_string())?;
        let mut line = String::new();
        self.output
            .as_mut()
            .ok_or_else(|| "PP-OCRv6 helper output is closed".to_owned())?
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if line.is_empty() {
            return Err("PP-OCRv6 helper exited before returning a result".to_owned());
        }
        serde_json::from_str(&line).map_err(|error| error.to_string())
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.input = None;
        self.output = None;
        self.executable = None;
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.stop();
    }
}

fn plugin_host() -> &'static Mutex<PluginHost> {
    static HOST: OnceLock<Mutex<PluginHost>> = OnceLock::new();
    HOST.get_or_init(|| {
        Mutex::new(PluginHost {
            executable: None,
            child: None,
            input: None,
            output: None,
            next_request_id: 0,
        })
    })
}

fn installed_plugin() -> Option<(PluginManifest, PathBuf)> {
    let root = plugin_root()?;
    let version = crate::Platform::preference_string(Pref::OCR_PLUGIN_VERSION, "");
    if !safe_component(&version) {
        return None;
    }
    let version_root = root.join(&version);
    let manifest = read_manifest(&version_root).ok()?;
    if manifest.version != version {
        return None;
    }
    let executable = executable_path(&version_root, &manifest).ok()?;
    executable.is_file().then_some((manifest, executable))
}

fn read_manifest(root: &Path) -> Result<PluginManifest, String> {
    let manifest_path = root.join("manifest.json");
    let manifest = serde_json::from_slice::<PluginManifest>(
        &fs::read(manifest_path).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    if manifest.engine != "ppOcrV6"
        || manifest.model != "medium"
        || manifest.protocol_version != PLUGIN_PROTOCOL
        || !safe_component(&manifest.version)
    {
        return Err("PP-OCRv6 package manifest is incompatible".to_owned());
    }
    Ok(manifest)
}

fn executable_path(root: &Path, manifest: &PluginManifest) -> Result<PathBuf, String> {
    let target =
        plugin_target().ok_or_else(|| "PP-OCRv6 is not supported on this platform".to_owned())?;
    executable_path_for_target(root, manifest, target)
}

fn executable_path_for_target(
    root: &Path,
    manifest: &PluginManifest,
    target: &str,
) -> Result<PathBuf, String> {
    let executable = if manifest.executables.is_empty() {
        manifest.executable.as_deref()
    } else {
        manifest.executables.get(target).map(String::as_str)
    }
    .ok_or_else(|| format!("PP-OCRv6 package has no runtime for {target}"))?;
    let relative = Path::new(executable);
    if relative
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("PP-OCRv6 executable path is invalid".to_owned());
    }
    Ok(root.join(relative))
}

fn plugin_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("macos-arm64"),
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        _ => None,
    }
}

fn plugin_root() -> Option<PathBuf> {
    crate::Platform::app_data_directory().map(|directory| directory.join(PLUGIN_DIRECTORY))
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
}

pub fn parse_pp_ocr_checksum(text: &str, asset_name: &str) -> Result<String, String> {
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(digest) = fields.next() else {
            continue;
        };
        let Some(name) = fields.next().map(|value| value.trim_start_matches('*')) else {
            continue;
        };
        let name = Path::new(name)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if name == asset_name
            && digest.len() == 64
            && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Ok(digest.to_owned());
        }
    }
    Err("PP-OCRv6 release checksum file does not contain the expected package".to_owned())
}

fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("PP-OCRv6 package checksum is invalid".to_owned());
    }
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let actual = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("PP-OCRv6 package checksum does not match".to_owned());
    }
    Ok(())
}

fn extract_archive(path: &Path, staging: &Path) -> Result<(), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    let mut expanded = 0_u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|error| error.to_string())?;
        let relative = entry
            .enclosed_name()
            .ok_or_else(|| "PP-OCRv6 package contains an unsafe path".to_owned())?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("PP-OCRv6 package contains a symbolic link".to_owned());
        }
        let destination = staging.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(destination).map_err(|error| error.to_string())?;
            continue;
        }
        let parent = destination
            .parent()
            .ok_or_else(|| "PP-OCRv6 package file has no parent directory".to_owned())?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|error| error.to_string())?;
        let remaining = MAX_ARCHIVE_BYTES - expanded;
        let mut limited = entry.take(remaining + 1);
        let copied = std::io::copy(&mut limited, &mut output).map_err(|error| error.to_string())?;
        if copied > remaining {
            return Err("PP-OCRv6 package expands beyond the supported size".to_owned());
        }
        expanded += copied;
        output.flush().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())
}

#[cfg(windows)]
fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_response_keeps_text_and_normalized_word_boxes() {
        let response: PluginResponse = serde_json::from_value(serde_json::json!({
            "requestId": 7,
            "text": "收据",
            "words": [{
                "text": "收据",
                "line": 0,
                "left": 0.1,
                "top": 0.2,
                "width": 0.3,
                "height": 0.08,
            }],
        }))
        .unwrap();
        assert_eq!(response.request_id, 7);
        assert_eq!(response.text, "收据");
        assert_eq!(response.words.len(), 1);
        assert_eq!(response.words[0].line, 0);
    }

    #[test]
    fn plugin_versions_are_safe_directory_components() {
        assert!(safe_component("1.5.7"));
        assert!(safe_component("1.5.7-beta.1"));
        assert!(!safe_component("../1.5.7"));
        assert!(!safe_component(".."));
        assert!(!safe_component("."));
        assert!(!safe_component(""));
    }

    #[test]
    fn universal_manifest_selects_the_requested_platform_helper() {
        let manifest = PluginManifest {
            engine: "ppOcrV6".to_owned(),
            model: "medium".to_owned(),
            version: "1.5.8".to_owned(),
            protocol_version: PLUGIN_PROTOCOL,
            executable: None,
            executables: BTreeMap::from([
                (
                    "macos-arm64".to_owned(),
                    "bin/macos-arm64/wdrop-ppocrv6/wdrop-ppocrv6".to_owned(),
                ),
                (
                    "windows-x86_64".to_owned(),
                    "bin/windows-x86_64/wdrop-ppocrv6/wdrop-ppocrv6.exe".to_owned(),
                ),
            ]),
        };
        let root = Path::new("/plugins/1.5.8");
        assert_eq!(
            executable_path_for_target(root, &manifest, "windows-x86_64").unwrap(),
            root.join("bin/windows-x86_64/wdrop-ppocrv6/wdrop-ppocrv6.exe")
        );
        assert!(executable_path_for_target(root, &manifest, "linux-x86_64").is_err());
    }

    #[test]
    fn legacy_manifest_uses_its_single_platform_helper() {
        let manifest: PluginManifest = serde_json::from_value(serde_json::json!({
            "engine": "ppOcrV6",
            "model": "medium",
            "version": "1.5.8",
            "protocolVersion": PLUGIN_PROTOCOL,
            "executable": "bin/wdrop-ppocrv6/wdrop-ppocrv6"
        }))
        .unwrap();
        assert_eq!(
            executable_path_for_target(Path::new("/plugins/1.5.8"), &manifest, "macos-arm64")
                .unwrap(),
            Path::new("/plugins/1.5.8/bin/wdrop-ppocrv6/wdrop-ppocrv6")
        );
    }

    #[test]
    fn universal_manifest_rejects_parent_directory_executable_paths() {
        let manifest = PluginManifest {
            engine: "ppOcrV6".to_owned(),
            model: "medium".to_owned(),
            version: "1.5.8".to_owned(),
            protocol_version: PLUGIN_PROTOCOL,
            executable: None,
            executables: BTreeMap::from([(
                "linux-x86_64".to_owned(),
                "bin/../../escaped".to_owned(),
            )]),
        };
        assert!(
            executable_path_for_target(Path::new("/plugins"), &manifest, "linux-x86_64").is_err()
        );
    }

    #[test]
    fn archive_extraction_rejects_parent_directory_paths() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let directory = tempfile::tempdir().unwrap();
        let archive_path = directory.path().join("malicious.zip");
        let file = File::create(&archive_path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        archive
            .start_file("../escaped.txt", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"outside").unwrap();
        archive.finish().unwrap();
        let staging = directory.path().join("staging");
        fs::create_dir(&staging).unwrap();

        assert!(extract_archive(&archive_path, &staging).is_err());
        assert!(!directory.path().join("escaped.txt").exists());
    }

    #[test]
    fn checksum_reader_selects_the_requested_asset_entry() {
        let checksums = concat!(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  unrelated.zip\n",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *wdrop-ppocrv6-medium-universal.zip\n",
        );
        assert_eq!(
            parse_pp_ocr_checksum(checksums, "wdrop-ppocrv6-medium-universal.zip").unwrap(),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        );
        assert!(parse_pp_ocr_checksum(checksums, "missing.zip").is_err());
    }
}
