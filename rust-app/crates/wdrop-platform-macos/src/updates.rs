use crate::{PlatformCapabilities, StatusItem};
use gpui_updater::{Asset, DriverEvent, DriverEvents, Release, UpdateDriver, Version};
use objc2::{MainThreadMarker, msg_send, runtime::AnyClass};
use objc2_foundation::{NSBundle, NSString, ns_string};
use std::{
    cell::{Cell, OnceCell},
    ffi::CStr,
    os::raw::c_char,
    path::Path,
    sync::{Mutex, OnceLock},
};

struct AgentHandler {
    prepare: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
    resume: Box<dyn Fn() + Send + Sync>,
}

static AGENT: OnceLock<AgentHandler> = OnceLock::new();
#[derive(Clone, Debug)]
pub struct UpdateSnapshot {
    available: bool,
    version: Option<String>,
}

static CHANGES: OnceLock<Mutex<Vec<async_channel::Sender<UpdateSnapshot>>>> = OnceLock::new();

extern "C" fn prepare_agent() -> i32 {
    if let Some(agent) = AGENT.get()
        && let Err(error) = (agent.prepare)()
    {
        eprintln!("Could not suspend Agent Access for the update: {error}");
        return 0;
    }
    1
}

extern "C" fn resume_agent() {
    if let Some(agent) = AGENT.get() {
        (agent.resume)();
    }
}

extern "C" fn update_changed(available: i32, version: *const c_char) {
    let version = if version.is_null() {
        None
    } else {
        Some(
            unsafe { CStr::from_ptr(version) }
                .to_string_lossy()
                .into_owned(),
        )
    };
    let snapshot = UpdateSnapshot {
        available: available != 0,
        version,
    };
    if let Some(senders) = CHANGES.get()
        && let Ok(mut senders) = senders.lock()
    {
        senders.retain(|sender| sender.try_send(snapshot.clone()).is_ok());
    }
}

thread_local! {
    static DRIVER: OnceCell<Option<&'static AnyClass>> = const { OnceCell::new() };
    static RELEASE_CHECKS: OnceCell<async_channel::Sender<()>> = const { OnceCell::new() };
    static RELEASE_AVAILABLE: Cell<bool> = const { Cell::new(false) };
}

/// A view of the app's single Sparkle session. AppKit and Sparkle are main-thread only.
pub struct VerifiedUpdateFlow {
    driver: Option<&'static AnyClass>,
    has_feed: bool,
    _thread: Option<MainThreadMarker>,
}

fn has_feed() -> bool {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(ns_string!("SUFeedURL"))
        .and_then(|value| value.downcast::<NSString>().ok())
        .is_some_and(|url| !url.to_string().trim().is_empty())
}

impl PlatformCapabilities {
    /// Install once at Agent startup. Both callbacks run serially on a worker.
    /// `prepare` must wait for pending calls. Even a failed attempt gets a `resume`.
    pub fn set_update_agent_handler(
        prepare: impl Fn() -> Result<(), String> + Send + Sync + 'static,
        resume: impl Fn() + Send + Sync + 'static,
    ) {
        let _ = AGENT.set(AgentHandler {
            prepare: Box::new(prepare),
            resume: Box::new(resume),
        });
    }

    /// Start once for the writable app, even if menu installation failed. An imported
    /// store must not load the plugin, schedule a check or change updater preferences.
    pub fn start_updates(
        database: &Path,
        writable: bool,
        status: Option<&StatusItem>,
    ) -> Option<async_channel::Receiver<UpdateSnapshot>> {
        if !writable || MainThreadMarker::new().is_none() || !has_feed() {
            return None;
        }
        DRIVER.with(|driver| {
            driver.get_or_init(|| {
                let plugins = NSBundle::mainBundle().builtInPlugInsURL()?;
                let url = plugins.URLByAppendingPathComponent(ns_string!("WdropUpdates.bundle"))?;
                let bundle = NSBundle::bundleWithURL(&url)?;
                // SAFETY: The plugin is nested code in the signed app bundle. Its class and
                // selectors are defined by rust-app/native/updates/WdropUpdater.swift.
                unsafe { bundle.loadAndReturnError() }.ok()?;
                let class = bundle.classNamed(ns_string!("WdropUpdater"))?;
                let path = NSString::from_str(database.to_str()?);
                let started: bool = unsafe {
                    msg_send![class, startWithDatabase: &*path,
                        prepare: prepare_agent as extern "C" fn() -> i32,
                        resume: resume_agent as extern "C" fn(),
                        changed: update_changed as extern "C" fn(i32, *const c_char)]
                };
                started.then_some(class)
            });
        });
        if !Self::updates().started() {
            return None;
        }
        if let Some(status) = status {
            status.set_update_handler(Self::update_available, Self::check_for_updates);
        }
        let (tx, rx) = async_channel::unbounded();
        CHANGES
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .ok()?
            .push(tx.clone());
        let current = Self::updates();
        tx.try_send(UpdateSnapshot {
            available: Self::update_available(),
            version: current.available_version(),
        })
        .ok()?;
        Some(rx)
    }

    pub fn updates() -> VerifiedUpdateFlow {
        VerifiedUpdateFlow {
            driver: DRIVER.with(|driver| driver.get().copied().flatten()),
            has_feed: has_feed(),
            _thread: MainThreadMarker::new(),
        }
    }

    pub fn start_release_checks(
        status: Option<&StatusItem>,
    ) -> Option<async_channel::Receiver<()>> {
        let (sender, receiver) = async_channel::bounded(1);
        RELEASE_CHECKS.with(|checks| checks.set(sender).ok())?;
        if let Some(status) = status {
            status.set_update_handler(Self::update_available, Self::check_for_updates);
        }
        Some(receiver)
    }

    pub fn set_update_available(available: bool) {
        RELEASE_AVAILABLE.set(available);
    }

    pub fn update_available() -> bool {
        RELEASE_AVAILABLE.get()
            || Self::updates()
                .driver
                .is_some_and(|driver| unsafe { msg_send![driver, updateAvailable] })
    }

    pub fn check_for_updates() -> bool {
        RELEASE_CHECKS.with(|checks| match checks.get() {
            Some(sender) => sender.try_send(()).is_ok(),
            None => Self::updates().check().is_ok(),
        })
    }
}

pub struct SparkleUpdateDriver {
    database: std::path::PathBuf,
    writable: bool,
}

impl SparkleUpdateDriver {
    pub fn new(database: &Path, writable: bool) -> Self {
        Self {
            database: database.to_owned(),
            writable,
        }
    }
}

impl UpdateDriver for SparkleUpdateDriver {
    fn start(&mut self, events: DriverEvents) {
        let Some(changes) =
            PlatformCapabilities::start_updates(&self.database, self.writable, None)
        else {
            return;
        };
        std::thread::spawn(move || {
            while let Ok(snapshot) = changes.recv_blocking() {
                emit_sparkle_snapshot(&events, snapshot);
            }
        });
    }

    fn check(&mut self) {
        PlatformCapabilities::check_for_updates();
    }

    fn install(&mut self) {
        self.check();
    }

    fn relaunch(&mut self) {
        self.check();
    }
}

fn emit_sparkle_snapshot(events: &DriverEvents, snapshot: UpdateSnapshot) {
    let event = if snapshot.available
        && let Some(display_version) = snapshot.version
    {
        let version = display_version
            .split_once(" (")
            .map_or(display_version.as_str(), |(version, _)| version);
        let Ok(version) = Version::parse(version) else {
            return;
        };
        let repository = option_env!("WDROP_UPDATE_REPOSITORY")
            .filter(|repository| repository.contains('/'))
            .unwrap_or("DaYePython/wdrop");
        let url = format!(
            "https://github.com/{repository}/releases/download/v{version}/wdrop-{version}.dmg"
        );
        DriverEvent::Found(
            Release::new(
                version.clone(),
                Asset::new(format!("wdrop-{version}.dmg"), url, 0),
            )
            .with_release_url(format!(
                "https://github.com/{repository}/releases/tag/v{version}"
            )),
        )
    } else {
        DriverEvent::UpToDate
    };
    events.emit(event);
}

impl VerifiedUpdateFlow {
    pub fn available_version(&self) -> Option<String> {
        let driver = self.driver?;
        let value: Option<objc2::rc::Retained<NSString>> =
            unsafe { msg_send![driver, currentAvailableVersion] };
        value.map(|value| value.to_string())
    }

    pub fn has_feed(&self) -> bool {
        self.has_feed
    }
    pub fn started(&self) -> bool {
        self.driver.is_some()
    }

    pub fn can_check(&self) -> bool {
        self.driver
            .is_some_and(|driver| unsafe { msg_send![driver, canCheckForUpdates] })
    }

    pub fn automatic(&self) -> bool {
        self.driver
            .is_some_and(|driver| unsafe { msg_send![driver, automaticallyChecks] })
    }

    pub fn set_automatic(&self, enabled: bool) -> Result<(), &'static str> {
        let driver = self.driver.ok_or("Updater unavailable")?;
        unsafe {
            let _: () = msg_send![driver, setAutomaticallyChecks: enabled];
        }
        Ok(())
    }

    pub fn check(&self) -> Result<(), &'static str> {
        let driver = self.driver.ok_or("Updater unavailable")?;
        let accepted: bool = unsafe { msg_send![driver, checkForUpdates] };
        accepted.then_some(()).ok_or("Updater busy")
    }
}
