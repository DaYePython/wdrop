use gpui::{App, Global, ScrollHandle, Task};
use gpui_updater::{UpdateStatus, Version};
use releases::Catalog;
pub(crate) use releases::ReleaseNotes;
use std::{path::Path, time::Duration};
use wdrop_platform::{Platform, StatusItem};

mod releases;
#[cfg(windows)]
mod windows;

const AUTOMATIC_UPDATES: &str = "updates.automaticallyChecks";
const SKIPPED_UPDATE: &str = "updates.skippedVersion";
const CHECK_INTERVAL: Duration = Duration::from_secs(2 * 60 * 60);

pub(crate) struct UpdateRuntime {
    repository: &'static str,
    pub current: Version,
    #[cfg(windows)]
    updater: gpui::Entity<gpui_updater::Updater>,
    pub automatic: bool,
    skipped_version: String,
    manual_check: bool,
    pub status: UpdateStatus,
    pub offer: Option<Offer>,
}

impl Global for UpdateRuntime {}

pub(crate) struct Offer {
    pub latest: ReleaseNotes,
    pub earlier: Vec<ReleaseNotes>,
    pub selected: usize,
    pub tab_scroll: ScrollHandle,
    pub body_scroll: ScrollHandle,
    pub expanded: bool,
    pub incomplete: bool,
    history_task: Option<Task<()>>,
}

impl Offer {
    fn new(latest: ReleaseNotes) -> Self {
        Self {
            latest,
            earlier: Vec::new(),
            selected: 0,
            tab_scroll: ScrollHandle::new(),
            body_scroll: ScrollHandle::new(),
            expanded: true,
            incomplete: true,
            history_task: None,
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = &ReleaseNotes> {
        std::iter::once(&self.latest).chain(&self.earlier)
    }

    pub fn selected_notes(&self) -> &ReleaseNotes {
        self.entries().nth(self.selected).unwrap_or(&self.latest)
    }

    pub fn loading(&self) -> bool {
        self.history_task.is_some()
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.tab_scroll.scroll_to_item(index);
        self.body_scroll.set_offset(Default::default());
    }

    fn merge(&mut self, mut catalog: Catalog) {
        let selection = self.selected_notes().version.clone();
        let target = &self.latest.version;
        catalog
            .entries
            .retain(|entry| entry.version.cmp_precedence(target).is_le());
        if catalog
            .entries
            .first()
            .is_some_and(|entry| entry.version.cmp_precedence(target).is_eq())
        {
            let latest = catalog.entries.remove(0);
            if !latest.body.trim().is_empty() {
                self.latest.body = latest.body;
            }
        }
        if catalog.incomplete {
            catalog.entries.append(&mut self.earlier);
            releases::sort_versions(&mut catalog.entries);
        }
        self.earlier = catalog.entries;
        self.incomplete = catalog.incomplete;
        let position = self.entries().position(|entry| entry.version == selection);
        let selected = position.unwrap_or(0);
        if selected != self.selected {
            self.select(selected);
        }
    }
}

#[cfg(target_os = "macos")]
fn sparkle_release_notes(display_version: &str) -> Option<ReleaseNotes> {
    let version = display_version
        .split_once(" (")
        .map_or(display_version, |(version, _)| version);
    let version = Version::parse(version).ok()?;
    Some(ReleaseNotes {
        mac_tag: Some(format!("v{version}")),
        version,
        body: String::new(),
    })
}

#[cfg(target_os = "macos")]
fn sync_sparkle_status(cx: &mut App) {
    let runtime = cx.global_mut::<UpdateRuntime>();
    if let Some(version) = Platform::updates()
        .available_version()
        .and_then(|version| sparkle_release_notes(&version))
    {
        runtime.found(version);
    } else if runtime.status == UpdateStatus::Checking {
        runtime.set_status(UpdateStatus::UpToDate);
    }
}

impl UpdateRuntime {
    fn new(
        repository: &'static str,
        current: Version,
        #[cfg(windows)] updater: gpui::Entity<gpui_updater::Updater>,
    ) -> Self {
        Self {
            repository,
            current,
            #[cfg(windows)]
            updater,
            automatic: Platform::preference_bool(AUTOMATIC_UPDATES, true),
            skipped_version: Platform::preference_string(SKIPPED_UPDATE, ""),
            manual_check: false,
            status: UpdateStatus::Idle,
            offer: None,
        }
    }

    fn found(&mut self, latest: ReleaseNotes) {
        let version = latest.version.clone();
        let show = self.manual_check || version.to_string() != self.skipped_version;
        self.manual_check = false;
        self.status = UpdateStatus::Available(version.clone());
        if !show {
            self.offer = None;
        } else if let Some(offer) = &mut self.offer
            && offer.latest.version == version
        {
            offer.expanded = true;
            if !latest.body.is_empty() {
                offer.latest = latest;
            }
        } else {
            self.offer = Some(Offer::new(latest));
        }
        Platform::set_update_available(show);
    }

    fn set_status(&mut self, status: UpdateStatus) {
        if status == UpdateStatus::Checking {
            if let Some(offer) = &mut self.offer {
                offer.history_task = None;
            }
        } else {
            self.manual_check = false;
            if !matches!(&status, UpdateStatus::Errored(error) if error.kind() == gpui_updater::ErrorKind::Network)
            {
                self.offer = None;
                Platform::set_update_available(false);
            }
        }
        self.status = status;
    }
}

pub(crate) fn start(
    database: &Path,
    status: Option<&StatusItem>,
    cx: &mut App,
) -> Option<async_channel::Receiver<()>> {
    #[cfg(target_os = "macos")]
    let sparkle_feed = Platform::updates().has_feed();
    #[cfg(target_os = "macos")]
    let mut sparkle_started = false;
    #[cfg(target_os = "macos")]
    if sparkle_feed {
        if let Some(changes) = Platform::start_updates(database, true, status) {
            sparkle_started = true;
            cx.spawn(async move |cx| {
                while changes.recv().await.is_ok() {
                    if cx
                        .update(|cx| {
                            sync_sparkle_status(cx);
                            cx.refresh_windows();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
    }
    let repository = option_env!("WDROP_UPDATE_REPOSITORY")?;
    let (owner, name) = repository.split_once('/')?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    let version = option_env!("WDROP_UPDATE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    let current = Version::parse(version).ok()?;
    #[cfg(windows)]
    let updater = windows::create(database, owner, name, current.clone(), cx)?;
    #[cfg(windows)]
    cx.observe(&updater, windows::update_status).detach();
    cx.set_global(UpdateRuntime::new(
        repository,
        current,
        #[cfg(windows)]
        updater,
    ));
    schedule(cx);
    #[cfg(target_os = "macos")]
    return if sparkle_started {
        None
    } else {
        Platform::start_release_checks(status)
    };
    #[cfg(windows)]
    Platform::start_updates(database, true, status)
}

fn schedule(cx: &mut App) {
    check(false, cx);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(CHECK_INTERVAL).await;
            if cx.update(|cx| check(false, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

fn check(manual: bool, cx: &mut App) {
    let runtime = cx.global_mut::<UpdateRuntime>();
    if !manual && !runtime.automatic {
        return;
    }
    if runtime.status == UpdateStatus::Checking {
        runtime.manual_check |= manual;
        return;
    }
    if runtime.status.is_busy() {
        return;
    }
    runtime.manual_check = manual;
    runtime.set_status(UpdateStatus::Checking);
    #[cfg(windows)]
    runtime
        .updater
        .clone()
        .update(cx, gpui_updater::Updater::check);
    #[cfg(target_os = "macos")]
    {
        let repository = runtime.repository;
        let current = runtime.current.clone();
        cx.spawn(async move |cx| {
            let result = cx
                .background_executor()
                .spawn(async move { Catalog::fetch(repository, &current)?.for_mac() })
                .await;
            let _ = cx.update(|cx| {
                match result {
                    Ok(Some((latest, catalog))) => {
                        let runtime = cx.global_mut::<UpdateRuntime>();
                        runtime.found(latest);
                        if let Some(offer) = &mut runtime.offer {
                            offer.merge(catalog);
                        }
                    }
                    Ok(None) => cx
                        .global_mut::<UpdateRuntime>()
                        .set_status(UpdateStatus::UpToDate),
                    Err(error) => {
                        #[cfg(target_os = "macos")]
                        if Platform::updates().has_feed() && Platform::updates().started() {
                            sync_sparkle_status(cx);
                        } else {
                            cx.global_mut::<UpdateRuntime>()
                                .set_status(UpdateStatus::Errored(error.into()));
                        }
                        #[cfg(not(target_os = "macos"))]
                        cx.global_mut::<UpdateRuntime>()
                            .set_status(UpdateStatus::Errored(error.into()));
                    }
                }
                cx.refresh_windows();
            });
        })
        .detach();
    }
    cx.refresh_windows();
}

pub(crate) fn load_history(cx: &mut App) {
    let runtime = cx.global::<UpdateRuntime>();
    let Some(offer) = &runtime.offer else { return };
    if offer.loading() || !offer.incomplete || runtime.status.is_busy() {
        return;
    }
    let repository = runtime.repository;
    let current = runtime.current.clone();
    let target = offer.latest.version.clone();
    let task = cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { Catalog::fetch(repository, &current) })
            .await;
        let _ = cx.update(|cx| {
            if let Some(offer) = &mut cx.global_mut::<UpdateRuntime>().offer
                && offer.latest.version == target
            {
                offer.history_task = None;
                if let Ok(catalog) = result {
                    offer.merge(catalog);
                }
                cx.refresh_windows();
            }
        });
    });
    if let Some(offer) = &mut cx.global_mut::<UpdateRuntime>().offer {
        offer.history_task = Some(task);
    }
    cx.refresh_windows();
}

pub(crate) fn show_available(cx: &mut App) {
    if let Some(offer) = &mut cx.global_mut::<UpdateRuntime>().offer {
        offer.select(0);
        offer.expanded = true;
        cx.refresh_windows();
    } else {
        check(true, cx);
    }
}

pub(crate) fn check_manually(cx: &mut App) {
    if cx
        .global::<UpdateRuntime>()
        .offer
        .as_ref()
        .is_some_and(|offer| !offer.expanded)
    {
        show_available(cx);
    } else {
        check(true, cx);
    }
}

pub(crate) fn select(index: usize, cx: &mut App) {
    if let Some(offer) = &mut cx.global_mut::<UpdateRuntime>().offer
        && index <= offer.earlier.len()
    {
        offer.select(index);
        cx.refresh_windows();
    }
}

pub(crate) fn install(cx: &mut App) {
    let runtime = cx.global::<UpdateRuntime>();
    if runtime.status.is_busy() || runtime.offer.is_none() {
        return;
    }
    #[cfg(windows)]
    runtime
        .updater
        .clone()
        .update(cx, gpui_updater::Updater::download_and_install);
    #[cfg(target_os = "macos")]
    if Platform::updates().has_feed() && Platform::updates().started() {
        let _ = Platform::updates().check();
    } else if let Some(tag) = runtime
        .offer
        .as_ref()
        .and_then(|offer| offer.latest.mac_tag.as_ref())
    {
        cx.open_url(&format!(
            "https://github.com/{}/releases/tag/{tag}",
            runtime.repository
        ));
    }
}

pub(crate) fn remind_later(cx: &mut App) {
    let runtime = cx.global_mut::<UpdateRuntime>();
    if let Some(offer) = &mut runtime.offer {
        offer.expanded = false;
        offer.select(0);
    }
    if !runtime.skipped_version.is_empty() {
        runtime.skipped_version.clear();
        Platform::set_preference_string(SKIPPED_UPDATE, "");
    }
    cx.refresh_windows();
}

pub(crate) fn skip(cx: &mut App) {
    let runtime = cx.global_mut::<UpdateRuntime>();
    if let Some(offer) = runtime.offer.take() {
        runtime.skipped_version = offer.latest.version.to_string();
        Platform::set_preference_string(SKIPPED_UPDATE, &runtime.skipped_version);
        Platform::set_update_available(false);
        cx.refresh_windows();
    }
}

pub(crate) fn set_automatic(cx: &mut App, enabled: bool) {
    Platform::set_preference_bool(AUTOMATIC_UPDATES, enabled);
    cx.global_mut::<UpdateRuntime>().automatic = enabled;
    if enabled {
        check(false, cx);
    }
    cx.refresh_windows();
}

#[cfg(all(feature = "native-smoke", target_os = "macos"))]
pub(crate) fn release_fixture(current_patch: u64, manual: bool, cx: &mut App) {
    let mut runtime = UpdateRuntime::new("example/wdrop", Version::new(1, 5, current_patch));
    runtime.manual_check = manual;
    let changelog = include_str!("../../../../CHANGELOG.md");
    let mut entries = (current_patch + 1..=3).rev().map(|patch| {
        let version = Version::new(1, 5, patch);
        let (_, rest) = changelog.split_once(&format!("\n## {version} - ")).unwrap();
        let (_, body) = rest.split_once('\n').unwrap();
        ReleaseNotes {
            mac_tag: Some(format!("v{version}")),
            version,
            body: body.split("\n## ").next().unwrap().trim().to_owned(),
        }
    });
    runtime.found(entries.next().unwrap());
    if let Some(offer) = &mut runtime.offer {
        offer.merge(Catalog {
            entries: entries.collect(),
            incomplete: false,
        });
    }
    cx.set_global(runtime);
    cx.refresh_windows();
}
