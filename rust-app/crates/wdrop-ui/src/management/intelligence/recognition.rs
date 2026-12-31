use super::ManagementWindow;
use gpui::{App, AppContext, AsyncApp, Context, Global};
use gpui_updater::{Version, parse_tag};
use serde::Deserialize;
use std::{
    fs::File,
    io::{Read, copy},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use wdrop_domain::PreferenceKey as Pref;
use wdrop_persistence::{DatabaseWriter, LocalTextRecognizer};
use wdrop_platform::{CAPABILITIES, OcrEngine, Platform, SelectedTextRecognizer};

static RECOGNITION_LOCK: Mutex<()> = Mutex::new(());
const DEFAULT_RELEASE_REPOSITORY: &str = "DaYePython/wdrop";
const PP_OCR_V6_ASSET: &str = "wdrop-ppocrv6-medium-universal.zip";
const OCR_RELEASE_TAG_PREFIX: &str = "ocr-v";
const RELEASE_PAGE_SIZE: usize = 100;
const OCR_UI_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Deserialize)]
struct GitHubOcrRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubOcrReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubOcrReleaseAsset {
    name: String,
    browser_download_url: String,
}

struct LocalEngine(SelectedTextRecognizer);

struct Unavailable(Option<PathBuf>);
impl Global for Unavailable {}

#[derive(Default)]
struct RecognitionUiRefresh {
    last_refresh: Option<Instant>,
    pending: bool,
}

impl RecognitionUiRefresh {
    fn batch_completed(&mut self, now: Instant) -> bool {
        self.pending = true;
        if self
            .last_refresh
            .is_some_and(|last| now.saturating_duration_since(last) < OCR_UI_REFRESH_INTERVAL)
        {
            return false;
        }
        self.last_refresh = Some(now);
        self.pending = false;
        true
    }

    fn queue_idle_delay(&self, now: Instant) -> Option<Duration> {
        self.pending.then(|| {
            self.last_refresh.map_or(Duration::ZERO, |last| {
                OCR_UI_REFRESH_INTERVAL.saturating_sub(now.saturating_duration_since(last))
            })
        })
    }

    fn flush_idle(&mut self, now: Instant) -> bool {
        if !self.pending
            || self
                .last_refresh
                .is_some_and(|last| now.saturating_duration_since(last) < OCR_UI_REFRESH_INTERVAL)
        {
            return false;
        }
        self.last_refresh = Some(now);
        self.pending = false;
        true
    }
}

fn refresh_ocr_search_results(cx: &mut AsyncApp) {
    if let Err(error) = cx.update(crate::refresh_ocr_search_results) {
        eprintln!("Failed to refresh OCR search results: {error}");
    }
}

pub(crate) fn recognition_unavailable(cx: &App) -> bool {
    cx.try_global::<Unavailable>()
        .is_some_and(|state| state.0.is_some())
}

pub(crate) fn retry_recognition(cx: &mut App) {
    if recognition_unavailable(cx)
        && let Some(path) = cx.global_mut::<Unavailable>().0.take()
    {
        start(path, cx);
    }
}

pub(crate) fn ocr_engine() -> OcrEngine {
    let stored = OcrEngine::from_preference(&Platform::preference_string(
        Pref::OCR_ENGINE,
        OcrEngine::System.preference_value(),
    ));
    if stored == OcrEngine::PpOcrV6 && !wdrop_platform::pp_ocr_v6_installed() {
        OcrEngine::System
    } else {
        stored
    }
}

pub(crate) fn ocr_plugin_version() -> Option<String> {
    wdrop_platform::pp_ocr_v6_version()
}

pub(crate) fn ocr_installing(manager: &ManagementWindow) -> bool {
    manager.intelligence.ocr_installing
}

pub(crate) fn ocr_requeueing(manager: &ManagementWindow) -> bool {
    manager.intelligence.ocr_requeueing
}

pub(crate) fn ocr_error(manager: &ManagementWindow) -> Option<String> {
    manager.intelligence.ocr_error.clone()
}

impl LocalTextRecognizer for LocalEngine {
    fn is_available(&self) -> bool {
        true
    }

    fn recognize(&self, path: &Path, bytes: Option<&[u8]>) -> Option<String> {
        if let Some(data) = bytes {
            return self.0.recognize(data);
        }
        let mut data = Vec::new();
        File::open(path)
            .ok()?
            .take(64 * 1024 * 1024)
            .read_to_end(&mut data)
            .ok()?;
        self.0.recognize(&data)
    }
}

pub(super) fn start(database: PathBuf, cx: &mut App) {
    if !CAPABILITIES.text_recognition.available() {
        return;
    }
    cx.spawn(async move |cx| {
        let mut ui_refresh = RecognitionUiRefresh::default();
        let mut selected = String::new();
        let mut engine = None;
        loop {
            let previous_selection = std::mem::take(&mut selected);
            let previous_engine = engine.take();
            let path = database.clone();
            let (next, returned, processed) = cx
                .background_spawn(async move {
                    let _guard = RECOGNITION_LOCK.lock().expect("OCR state lock is poisoned");
                    let next = format!(
                        "{}:{}",
                        Platform::preference_string(
                            Pref::OCR_ENGINE,
                            OcrEngine::System.preference_value(),
                        ),
                        Platform::preference_string(Pref::OCR_PLUGIN_VERSION, ""),
                    );
                    let engine = if previous_selection == next {
                        previous_engine
                    } else {
                        SelectedTextRecognizer::new().map(LocalEngine)
                    };
                    let processed = engine.as_ref().map(|engine| {
                        DatabaseWriter::open(&path)
                            .and_then(|writer| writer.process_recognition_batch(engine, 10))
                    });
                    (next, engine, processed)
                })
                .await;
            selected = next;
            engine = returned;
            let Some(current_engine) = engine.take() else {
                let _ = cx.update(|app| {
                    app.set_global(Unavailable(Some(database)));
                    app.refresh_windows();
                });
                return;
            };
            engine = Some(current_engine);
            let processed = processed.expect("an available OCR engine returns a result");
            let delay = match processed {
                Ok(0) => {
                    if let Some(delay) = ui_refresh.queue_idle_delay(Instant::now()) {
                        cx.background_executor().timer(delay).await;
                        if ui_refresh.flush_idle(Instant::now()) {
                            refresh_ocr_search_results(cx);
                        }
                    }
                    Duration::from_secs(4)
                }
                Ok(_) => {
                    if ui_refresh.batch_completed(Instant::now()) {
                        refresh_ocr_search_results(cx);
                    }
                    Duration::from_millis(250)
                }
                Err(_) => Duration::from_secs(30),
            };
            cx.background_executor().timer(delay).await;
        }
    })
    .detach();
}

pub(crate) fn select_ocr_engine(
    manager: &mut ManagementWindow,
    engine: OcrEngine,
    cx: &mut Context<ManagementWindow>,
) {
    let previous = OcrEngine::from_preference(&Platform::preference_string(
        Pref::OCR_ENGINE,
        OcrEngine::System.preference_value(),
    ));
    if !manager.writable
        || (engine == OcrEngine::PpOcrV6 && !wdrop_platform::pp_ocr_v6_installed())
        || manager.intelligence.ocr_requeueing
        || previous == engine
    {
        return;
    }
    manager.intelligence.ocr_requeueing = true;
    manager.intelligence.ocr_error = None;
    let database = manager.database.clone();
    cx.notify();
    cx.spawn(async move |weak, cx| {
        let result = cx
            .background_spawn(async move {
                let _guard = RECOGNITION_LOCK
                    .lock()
                    .map_err(|_| "OCR state lock is poisoned".to_owned())?;
                Platform::set_preference_string(Pref::OCR_ENGINE, engine.preference_value());
                let result = DatabaseWriter::open(&database)
                    .and_then(|writer| writer.requeue_image_recognition())
                    .map_err(|error| error.to_string());
                if result.is_err() {
                    Platform::set_preference_string(Pref::OCR_ENGINE, previous.preference_value());
                }
                result
            })
            .await;
        let _ = weak.update(cx, |manager, cx| {
            manager.intelligence.ocr_requeueing = false;
            if let Err(error) = result {
                manager.intelligence.ocr_error = Some(error);
            }
            retry_recognition(cx);
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn install_ocr_plugin(
    manager: &mut ManagementWindow,
    cx: &mut Context<ManagementWindow>,
) {
    if !manager.writable
        || manager.intelligence.ocr_installing
        || manager.intelligence.ocr_requeueing
    {
        return;
    }
    manager.intelligence.ocr_installing = true;
    manager.intelligence.ocr_error = None;
    let weak = cx.entity().downgrade();
    cx.notify();
    cx.spawn(async move |_, cx| {
        let result = cx
            .background_spawn(async { download_and_install_pp_ocr_v6() })
            .await;
        let _ = weak.update(cx, |manager, cx| {
            manager.intelligence.ocr_installing = false;
            match result {
                Ok(_) => {
                    Platform::set_preference_string(
                        Pref::OCR_ENGINE,
                        OcrEngine::System.preference_value(),
                    );
                    select_ocr_engine(manager, OcrEngine::PpOcrV6, cx);
                }
                Err(error) => manager.intelligence.ocr_error = Some(error),
            }
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn uninstall_ocr_plugin(
    manager: &mut ManagementWindow,
    cx: &mut Context<ManagementWindow>,
) {
    if !manager.writable
        || manager.intelligence.ocr_installing
        || manager.intelligence.ocr_requeueing
        || !wdrop_platform::pp_ocr_v6_installed()
    {
        return;
    }
    if ocr_engine() == OcrEngine::PpOcrV6 {
        select_ocr_engine(manager, OcrEngine::System, cx);
    }
    manager.intelligence.ocr_installing = true;
    manager.intelligence.ocr_error = None;
    let weak = cx.entity().downgrade();
    cx.notify();
    cx.spawn(async move |_, cx| {
        let result = cx
            .background_spawn(async {
                let _guard = RECOGNITION_LOCK
                    .lock()
                    .map_err(|_| "OCR state lock is poisoned".to_owned())?;
                wdrop_platform::uninstall_pp_ocr_v6()
            })
            .await;
        let _ = weak.update(cx, |manager, cx| {
            manager.intelligence.ocr_installing = false;
            if let Err(error) = result {
                manager.intelligence.ocr_error = Some(error);
            }
            cx.notify();
        });
    })
    .detach();
}

fn ocr_release_version(tag: &str) -> Option<Version> {
    let version = tag.strip_prefix(OCR_RELEASE_TAG_PREFIX)?;
    parse_tag(&format!("v{version}")).ok()
}

fn latest_ocr_release(
    mut read_page: impl FnMut(usize) -> Result<Vec<GitHubOcrRelease>, String>,
) -> Result<(Version, GitHubOcrRelease), String> {
    let mut latest: Option<(Version, GitHubOcrRelease)> = None;
    for page in 1.. {
        let releases = read_page(page)?;
        let last_page = releases.len() < RELEASE_PAGE_SIZE;
        for release in releases {
            if release.draft || release.prerelease {
                continue;
            }
            let Some(version) = ocr_release_version(&release.tag_name) else {
                continue;
            };
            if !version.pre.is_empty() {
                continue;
            }
            let is_newer = latest
                .as_ref()
                .is_none_or(|(current, _)| version.cmp_precedence(current).is_gt());
            if is_newer {
                latest = Some((version, release));
            }
        }
        if last_page {
            break;
        }
    }
    latest.ok_or_else(|| "仓库没有已发布的稳定 PP-OCRv6 版本".to_owned())
}

fn fetch_latest_ocr_release(
    agent: &ureq::Agent,
    repository: &str,
) -> Result<(Version, GitHubOcrRelease), String> {
    latest_ocr_release(|page| {
        let url = format!(
            "https://api.github.com/repos/{repository}/releases?per_page={RELEASE_PAGE_SIZE}&page={page}"
        );
        let mut response = agent
            .get(&url)
            .header("User-Agent", concat!("wdrop/", env!("CARGO_PKG_VERSION")))
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|error| error.to_string())?;
        response
            .body_mut()
            .read_json()
            .map_err(|error| error.to_string())
    })
}

fn download_and_install_pp_ocr_v6() -> Result<String, String> {
    let repository = option_env!("WDROP_UPDATE_REPOSITORY").unwrap_or(DEFAULT_RELEASE_REPOSITORY);
    let (owner, name) = repository
        .split_once('/')
        .ok_or_else(|| "The OCR plugin release repository is invalid".to_owned())?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return Err("The OCR plugin release repository is invalid".to_owned());
    }
    if !wdrop_platform::pp_ocr_v6_supported() {
        return Err("PP-OCRv6 is unavailable for this platform".to_owned());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .https_only(true)
        .build()
        .into();
    let (_, release) = fetch_latest_ocr_release(&agent, repository)?;
    let release_tag = release.tag_name;
    let release_asset_url = |name: &str| {
        release
            .assets
            .iter()
            .find(|candidate| candidate.name == name)
            .map(|candidate| candidate.browser_download_url.as_str())
    };
    let checksum_asset = release_asset_url("SHA256SUMS").ok_or_else(|| {
        format!("PP-OCRv6 Release {release_tag} 缺少 SHA256SUMS，请重新发布插件资产")
    })?;
    let (asset_name, asset_url) = if let Some(url) = release_asset_url(PP_OCR_V6_ASSET) {
        (PP_OCR_V6_ASSET, url)
    } else {
        let legacy_asset = legacy_plugin_asset()
            .ok_or_else(|| "PP-OCRv6 is unavailable for this platform".to_owned())?;
        let url = release_asset_url(legacy_asset).ok_or_else(|| {
            format!(
                "PP-OCRv6 离线插件资产 {PP_OCR_V6_ASSET} 尚未发布到 {release_tag}，请重新发布插件资产"
            )
        })?;
        (legacy_asset, url)
    };
    let mut checksum_response = agent
        .get(checksum_asset)
        .header("User-Agent", concat!("wdrop/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|error| release_download_error(error, repository, &release_tag))?;
    let checksum_text = checksum_response
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    let expected = wdrop_platform::parse_pp_ocr_checksum(&checksum_text, asset_name)?;
    let archive = download_plugin_archive(&agent, asset_url, repository, &release_tag)?;
    wdrop_platform::install_pp_ocr_v6(archive.path(), &expected)
        .map_err(|error| format!("PP-OCRv6 插件包解包或校验失败：{error}"))
}

fn download_plugin_archive(
    agent: &ureq::Agent,
    asset_url: &str,
    repository: &str,
    release_tag: &str,
) -> Result<tempfile::NamedTempFile, String> {
    const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    const DOWNLOAD_ATTEMPTS: usize = 3;
    let mut last_error = String::new();
    for attempt in 1..=DOWNLOAD_ATTEMPTS {
        let mut response = agent
            .get(asset_url)
            .header("User-Agent", concat!("wdrop/", env!("CARGO_PKG_VERSION")))
            .call()
            .map_err(|error| release_download_error(error, repository, release_tag))?;
        let mut archive = tempfile::NamedTempFile::new()
            .map_err(|error| format!("无法创建 PP-OCRv6 下载暂存文件：{error}"))?;
        let mut reader = response.body_mut().as_reader().take(MAX_DOWNLOAD_BYTES + 1);
        match copy(&mut reader, archive.as_file_mut()) {
            Ok(downloaded) if downloaded <= MAX_DOWNLOAD_BYTES => return Ok(archive),
            Ok(_) => return Err("PP-OCRv6 插件包超过 2 GiB 限制".to_owned()),
            Err(error) => {
                last_error = format!("下载 PP-OCRv6 插件包时网络流中断：{error}");
                if attempt < DOWNLOAD_ATTEMPTS {
                    std::thread::sleep(Duration::from_secs(attempt as u64));
                }
            }
        }
    }
    Err(format!(
        "PP-OCRv6 插件包下载重试 {DOWNLOAD_ATTEMPTS} 次后仍失败：{last_error}"
    ))
}

fn release_download_error(error: ureq::Error, repository: &str, release_tag: &str) -> String {
    match error {
        ureq::Error::StatusCode(404) => format!(
            "PP-OCRv6 离线插件在 {repository} 的 {release_tag} Release 中不存在，请发布对应插件资产后重试"
        ),
        error => error.to_string(),
    }
}

fn legacy_plugin_asset() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("wdrop-ppocrv6-medium-macos-arm64.zip"),
        ("windows", "x86_64") => Some("wdrop-ppocrv6-medium-windows-x86_64.zip"),
        ("linux", "x86_64") => Some("wdrop-ppocrv6-medium-linux-x86_64.zip"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ocr_release(tag: &str) -> GitHubOcrRelease {
        GitHubOcrRelease {
            tag_name: tag.to_owned(),
            draft: false,
            prerelease: false,
            assets: Vec::new(),
        }
    }

    #[test]
    fn ocr_release_defaults_to_the_published_repository() {
        assert_eq!(DEFAULT_RELEASE_REPOSITORY, "DaYePython/wdrop");
    }

    #[test]
    fn missing_ocr_release_is_explained_without_raw_http_status() {
        let message = release_download_error(
            ureq::Error::StatusCode(404),
            DEFAULT_RELEASE_REPOSITORY,
            "ocr-v1.5.7",
        );
        assert!(message.contains("PP-OCRv6"));
        assert!(message.contains("不存在"));
        assert!(!message.contains("http status"));
    }

    #[test]
    fn latest_ocr_release_ignores_app_drafts_and_prereleases_across_pages() {
        let mut draft = ocr_release("ocr-v4.0.0");
        draft.draft = true;
        let mut prerelease = ocr_release("ocr-v3.0.0-beta.1");
        prerelease.prerelease = true;
        let mut first_page = vec![
            ocr_release("v9.0.0"),
            ocr_release("ocr-v2.0.0-beta.1"),
            draft,
            prerelease,
            ocr_release("ocr-v1.2.0"),
        ];
        first_page.resize_with(RELEASE_PAGE_SIZE, || ocr_release("v1.5.8"));
        let second_page = vec![ocr_release("ocr-v1.0.0"), ocr_release("ocr-v1.4.0")];
        let mut pages = [first_page, second_page].into_iter();

        let (version, release) =
            latest_ocr_release(|_| Ok(pages.next().expect("test page is available"))).unwrap();

        assert_eq!(version.to_string(), "1.4.0");
        assert_eq!(release.tag_name, "ocr-v1.4.0");
    }

    #[test]
    fn latest_ocr_release_requires_a_stable_ocr_tag() {
        let error = latest_ocr_release(|_| {
            let mut draft = ocr_release("ocr-v2.0.0");
            draft.draft = true;
            Ok(vec![
                ocr_release("v9.0.0"),
                ocr_release("ocr-v3.0.0-preview.1"),
                draft,
                ocr_release("ocr-invalid"),
            ])
        })
        .unwrap_err();

        assert!(error.contains("稳定 PP-OCRv6"));
    }

    #[test]
    fn recognition_search_refreshes_are_throttled_and_flushed_when_idle() {
        let start = Instant::now();
        let mut refresh = RecognitionUiRefresh::default();
        assert!(refresh.batch_completed(start));
        assert!(!refresh.batch_completed(start + Duration::from_millis(500)));
        assert!(refresh.batch_completed(start + Duration::from_secs(1)));
        assert!(!refresh.batch_completed(start + Duration::from_millis(1_250)));
        assert_eq!(
            refresh.queue_idle_delay(start + Duration::from_millis(1_500)),
            Some(Duration::from_millis(500))
        );
        assert!(!refresh.flush_idle(start + Duration::from_millis(1_999)));
        assert!(refresh.flush_idle(start + Duration::from_secs(2)));
        assert!(!refresh.flush_idle(start + Duration::from_secs(3)));
    }
}
