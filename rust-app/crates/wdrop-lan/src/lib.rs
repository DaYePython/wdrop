//! Direct, mutually authorized LAN clipboard sessions.
mod connection;
mod discovery;
mod engine;
mod transport;

pub use discovery::Network;
use engine::Engine;
use std::{
    io,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
pub use wdrop_persistence::lan::DeviceId;
use wdrop_persistence::{
    ClipboardExport, ItemSummary, Representation,
    lan::{Body, Store},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub key: DeviceId,
    pub name: String,
    pub route: Option<(Network, Ipv4Addr)>,
    pub paired: bool,
    pub connected: bool,
    pub connecting: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmation {
    pub ticket: Uuid,
    pub name: String,
    pub code: String,
    pub approved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Network,
    Storage,
    Pairing,
    Clipboard,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub enabled: bool,
    pub name: String,
    pub networks: Vec<Network>,
    pub selected: Option<String>,
    pub devices: Vec<Device>,
    pub confirmations: Vec<Confirmation>,
    pub problem: Option<Problem>,
}

pub enum Command {
    Enable(bool),
    Select(Option<String>),
    Refresh,
    Pair(DeviceId),
    Decide(Uuid, bool),
    Unpair(DeviceId),
    Copy(Vec<Uuid>),
    CopyText {
        id: Uuid,
        text: String,
    },
    CopySelection {
        ids: Vec<Uuid>,
        text: String,
    },
    CopyMedia {
        ids: Vec<Uuid>,
        fingerprint: [u8; 32],
    },
}

impl Command {
    /// Bind the complete selection to the export before the local write.
    pub fn from_export(items: &[ItemSummary], export: &ClipboardExport) -> Option<Self> {
        // A local text export can silently skip images or files.
        if items.is_empty()
            || items
                .iter()
                .any(|item| item.is_sensitive || item.is_preview_only)
            || items
                .iter()
                .map(|item| item.id)
                .ne(export.included.iter().copied().map(Some))
        {
            return None;
        }
        if items
            .iter()
            .any(|item| item.is_file || item.kind == "image")
        {
            let files = items.iter().all(|item| item.is_file);
            if !files
                && !items
                    .iter()
                    .all(|item| !item.is_file && item.kind == "image")
            {
                return None;
            }
            return Some(Self::CopyMedia {
                ids: export.included.clone(),
                fingerprint: Body::export_fingerprint(&export.formats, files)?,
            });
        }
        let text = if let [item] = items
            && item.kind == "color"
        {
            // LAN history uses the canonical color value, including for native colors.
            item.search_text.clone()
        } else {
            let plain = export
                .formats
                .iter()
                .find(|format| format.type_id == "public.utf8-plain-text")?;
            std::str::from_utf8(&plain.data).ok()?.to_owned()
        };
        Some(match export.included.as_slice() {
            [id] => Self::CopyText { id: *id, text },
            ids => Self::CopySelection {
                ids: ids.to_vec(),
                text,
            },
        })
    }
}

#[derive(Clone)]
pub struct RemoteCopy {
    formats: Arc<[Representation]>,
    live: Arc<AtomicBool>,
    expires: Instant,
}

impl RemoteCopy {
    pub fn formats(&self) -> Option<&[Representation]> {
        (self.live.load(Ordering::Acquire) && Instant::now() < self.expires)
            .then_some(&self.formats)
    }

    pub fn text(&self) -> Option<&str> {
        let [format] = self.formats()? else {
            return None;
        };
        if format.type_id != "public.utf8-plain-text" {
            return None;
        }
        std::str::from_utf8(&format.data).ok()
    }
}

pub enum Event {
    Status(Status),
    Copy(RemoteCopy),
}

pub struct Service(mpsc::Sender<Command>);

impl Service {
    pub fn start(database: PathBuf) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        let (commands, receiver) = mpsc::channel();
        let (events, updates) = async_channel::bounded(64);
        thread::Builder::new()
            .name("wdrop-lan".into())
            .spawn(move || {
                let mut running = None;
                let mut previous = Status::default();
                let mut next = match Store::enabled(&database) {
                    Ok(true) => Some(Command::Enable(true)),
                    Ok(false) => None,
                    Err(_) => {
                        previous.problem = Some(Problem::Storage);
                        let _ = events.try_send(Event::Status(previous.clone()));
                        None
                    }
                };
                loop {
                    match next.take() {
                        Some(Command::Enable(true)) if running.is_none() => {
                            match Engine::open(&database, events.clone()) {
                                Ok(engine) => running = Some(engine),
                                Err(_) => {
                                    previous.problem = Some(Problem::Storage);
                                    let _ = events.try_send(Event::Status(previous.clone()));
                                }
                            }
                        }
                        Some(Command::Enable(false)) => {
                            let problem = running
                                .take()
                                .and_then(|engine: Engine| engine.disable().err())
                                .map(|_| Problem::Storage);
                            previous = Status {
                                problem,
                                ..Default::default()
                            };
                            let _ = events.send_blocking(Event::Status(previous.clone()));
                        }
                        Some(command) => {
                            if let Some(engine) = &mut running {
                                engine.command(command)
                            }
                        }
                        None => {}
                    }
                    if let Some(engine) = &mut running {
                        engine.tick();
                        let status = engine.status();
                        if status != previous
                            && events.try_send(Event::Status(status.clone())).is_ok()
                        {
                            previous = status;
                        }
                        next = match receiver.recv_timeout(Duration::from_millis(40)) {
                            Ok(command) => Some(command),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        };
                    } else {
                        let Ok(command) = receiver.recv() else { break };
                        next = Some(command);
                    }
                }
            })?;
        Ok((Self(commands), updates))
    }

    pub fn send(&self, command: Command) -> bool {
        self.0.send(command).is_ok()
    }
}
