use gpui::{App, Global};
use std::path::{Path, PathBuf};
use wdrop_lan::{Command, Event, Problem, Service, Status};
use wdrop_persistence::Representation;

pub(crate) struct Lan {
    database: PathBuf,
    service: Service,
    pub status: Status,
}
impl Global for Lan {}

impl Lan {
    pub fn for_store<'a>(database: &Path, cx: &'a App) -> Option<&'a Self> {
        cx.try_global::<Self>()
            .filter(|lan| lan.database == database)
    }

    pub fn send(cx: &mut App, command: Command) {
        if let Some(lan) = cx.try_global::<Self>()
            && !lan.service.send(command)
        {
            cx.global_mut::<Self>().status.problem = Some(Problem::Storage);
        }
    }
}

pub(super) fn start(database: &Path, cx: &mut App) {
    let Ok((service, events)) = Service::start(database.to_owned()) else {
        return;
    };
    cx.set_global(Lan {
        database: database.to_owned(),
        service,
        status: Status::default(),
    });
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            if cx
                .update_global::<Lan, _>(|lan, _| match event {
                    Event::Status(status) => lan.status = status,
                    Event::Copy(copy) => {
                        // The native writer marks the write as ours. Only a local
                        // Copy command calls copied(), never the capture monitor.
                        if lan.status.enabled
                            && let Some(text) = copy.text()
                            && wdrop_platform::write_clipboard(&[Representation::plain_text(text)])
                                .is_err()
                        {
                            lan.status.problem = Some(Problem::Clipboard);
                        }
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

pub(super) fn enabled(database: &Path, cx: &App) -> bool {
    Lan::for_store(database, cx).is_some_and(|lan| lan.status.enabled)
}

pub(super) fn copied(database: &Path, copy: Option<Command>, cx: &mut App) {
    if let Some(command) = copy
        && enabled(database, cx)
    {
        Lan::send(cx, command);
    }
}
