use crate::{PlatformCapabilities, StatusItem};
use objc2::{MainThreadMarker, msg_send, runtime::AnyClass};
use objc2_foundation::{NSBundle, NSString, ns_string};
use std::{cell::OnceCell, path::Path, sync::OnceLock};

struct AgentHandler {
    prepare: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
    resume: Box<dyn Fn() + Send + Sync>,
}

static AGENT: OnceLock<AgentHandler> = OnceLock::new();
static CHANGES: OnceLock<async_channel::Sender<()>> = OnceLock::new();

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

extern "C" fn update_changed() {
    if let Some(tx) = CHANGES.get() {
        let _ = tx.try_send(());
    }
}

thread_local! {
    static DRIVER: OnceCell<Option<&'static AnyClass>> = const { OnceCell::new() };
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
    ) -> Option<async_channel::Receiver<()>> {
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
                        changed: update_changed as extern "C" fn()]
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
        // A single pending change is enough. GPUI rereads the current state on render.
        let (tx, rx) = async_channel::bounded(1);
        CHANGES.set(tx).ok()?;
        Some(rx)
    }

    pub fn updates() -> VerifiedUpdateFlow {
        VerifiedUpdateFlow {
            driver: DRIVER.with(|driver| driver.get().copied().flatten()),
            has_feed: has_feed(),
            _thread: MainThreadMarker::new(),
        }
    }

    pub fn update_available() -> bool {
        Self::updates()
            .driver
            .is_some_and(|driver| unsafe { msg_send![driver, updateAvailable] })
    }

    pub fn check_for_updates() -> bool {
        Self::updates().check().is_ok()
    }
}

impl VerifiedUpdateFlow {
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
