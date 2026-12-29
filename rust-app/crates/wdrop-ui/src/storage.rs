use super::*;
use crate::management_settings::controls::button;
use gpui::{WindowAppearance, WindowBounds, WindowOptions, div, rgb};
use wdrop_persistence::{
    backup::{Result, TransferError},
    location::Locations,
};

pub(crate) struct ActiveStore {
    pub locations: Locations,
    pub notice: Option<&'static str>,
    pub previous: Option<PathBuf>,
}
impl Global for ActiveStore {}

fn locations() -> Result<Locations> {
    let legacy = match Platform::app_data_directory() {
        Some(root) => root,
        None => {
            AppPaths::standard()
                .map_err(|_| TransferError::InvalidStore)?
                .root
        }
    };
    let config = wdrop_agent_ipc::location_file(&legacy);
    Locations::new(legacy, &std::env::current_exe()?, config)
}

pub(super) fn open() -> Result<(AppPaths, Option<ActiveStore>)> {
    let locations = locations()?;
    let mut restored = false;
    let opened = locations.open(|| {
        Platform::set_preference_bool(wdrop_domain::PreferenceKey::AGENT_ACCESS_ENABLED, false);
        if !Platform::sync_preferences() {
            return Err(TransferError::InvalidStore);
        }
        restored = true;
        Ok(())
    })?;
    let notice = if restored {
        Some(
            "Library restored. Review Agent Access and local network sync before turning them back on.",
        )
    } else if opened.fallback {
        Some("The installation folder is read-only. Using your user data folder.")
    } else if opened.changed {
        Some("Data folder changed. Your previous library is still available.")
    } else {
        None
    };
    Ok((
        opened.paths,
        Some(ActiveStore {
            locations,
            notice,
            previous: opened.previous,
        }),
    ))
}

pub(crate) fn error_text(error: &TransferError, chinese: bool) -> String {
    let key = match error {
        TransferError::Busy => "The data folder is busy. Finish pending saves and try again.",
        TransferError::Overlap => "Choose a separate folder outside the current library.",
        TransferError::Decryption => "Incorrect passphrase or damaged backup.",
        TransferError::InvalidArchive | TransferError::Json(_) | TransferError::Zip(_) => {
            "The backup is incomplete or incompatible."
        }
        TransferError::Locked => "Enter a passphrase.",
        TransferError::Cancelled => "Cancelled",
        TransferError::InvalidStore => "Choose an empty folder or a valid wdrop library.",
        _ => "Check the folder, available space and permissions, then try again.",
    };
    let message = localized(key, chinese, false);
    match error {
        TransferError::Io(_) | TransferError::Sqlite(_) | TransferError::Storage(_) => {
            format!("{message} ({error})")
        }
        _ => message.to_owned(),
    }
}

pub(super) fn recover(error: TransferError) {
    let chinese = Platform::prefers_simplified_chinese();
    let message = error_text(&error, chinese);
    Application::new().run(move |cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(560.), px(330.)), cx)),
            ..Default::default()
        };
        if let Err(error) = cx.open_window(options, |window, cx| {
            Platform::present_manager(window);
            window.on_window_should_close(cx, |_, cx| {
                cx.quit();
                true
            });
            cx.new(|_| Recovery {
                message,
                chinese,
                locations: locations().ok(),
            })
        }) {
            eprintln!("Cannot show data recovery: {error}");
            cx.quit();
        }
    });
}

struct Recovery {
    message: String,
    chinese: bool,
    locations: Option<Locations>,
}

impl Recovery {
    fn select(&mut self, target: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(locations) = &self.locations else {
            return;
        };
        match locations.recover(target.as_deref()) {
            Ok(()) => cx.restart(),
            Err(error) => {
                self.message = error_text(&error, self.chinese);
                cx.notify();
            }
        }
    }
}

impl Render for Recovery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let label = |key| localized(key, self.chinese, false).to_owned();
        let (active, previous) = self
            .locations
            .as_ref()
            .map(Locations::recovery_paths)
            .unwrap_or_default();
        let pending = self.locations.as_ref().is_some_and(Locations::has_pending);
        let mut actions = div().flex().flex_wrap().gap(px(8.)).child(
            button("retry-store", label("Try Again"), dark).on_click(|_, _, cx| cx.restart()),
        );
        if pending {
            actions = actions.child(
                button("undo-store", label("Return to Original Library"), dark)
                    .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
            );
        } else if let Some(previous) = previous {
            actions = actions.child(
                button("previous-store", label("Use Previous Folder"), dark).on_click(
                    cx.listener(move |this, _, _, cx| this.select(Some(previous.clone()), cx)),
                ),
            );
        }
        if self.locations.is_some() {
            actions = actions.child(
                button("choose-store", label("Choose Folder…"), dark).on_click(cx.listener(
                    |_, _, _, cx| {
                        let choose = cx.prompt_for_paths(gpui::PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: None,
                        });
                        cx.spawn(async move |weak, cx| {
                            if let Ok(Ok(Some(mut paths))) = choose.await
                                && let Some(target) = paths.pop()
                            {
                                let _ = weak.update(cx, |this, cx| this.select(Some(target), cx));
                            }
                        })
                        .detach();
                    },
                )),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(16.))
            .p(px(30.))
            .bg(rgb(if dark { 0x242426 } else { 0xffffff }))
            .text_color(primary_text_color(dark))
            .text_size(px(14.))
            .child(
                div()
                    .text_size(px(19.))
                    .child(label("Couldn’t open the data folder")),
            )
            .child(active.display().to_string())
            .child(self.message.clone())
            .child(actions)
    }
}
