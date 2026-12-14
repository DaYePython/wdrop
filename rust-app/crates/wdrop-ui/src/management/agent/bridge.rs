use crate::Mac;
use gpui::{App, Global};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
};
use wdrop_persistence::AppPaths;

pub(super) const LAST_COPY: &str = "agentAccess.lastCopiedHelperPath";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Client {
    pub client_key: String,
    pub display_name: String,
    pub signing_identifier: Option<String>,
    pub executable_path: Option<String>,
    pub last_call_at: f64,
    pub decision: Option<String>,
    pub access: Option<Scope>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Scope {
    pub read_zones: Vec<String>,
    pub may_write: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct Session {
    pub id: String,
    pub name: String,
    pub pid: i32,
}

#[derive(Clone, Deserialize)]
pub(super) struct Activity {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub time: f64,
    pub tool: String,
    pub outcome: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Item {
    pub id: String,
    pub title: Option<String>,
    pub status: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Preview {
    pub id: String,
    pub title: String,
    pub source: String,
    pub text: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct Setup {
    pub id: String,
    pub state: String,
    pub project: bool,
}

#[derive(Clone, Deserialize, Default)]
pub(super) struct Status {
    pub enabled: bool,
    pub failed: bool,
    pub connections: usize,
    pub sessions: Vec<Session>,
    pub helper: String,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Event {
    Status(Status),
    Clients { clients: Vec<Client> },
    Activity { activity: Vec<Activity> },
    Item(Preview),
    Setup(Setup),
    Copied,
    Saved,
    Error { message: String },
}

#[derive(Default)]
pub(super) struct Bridge {
    database: PathBuf,
    input: Option<ChildStdin>,
    pub status: Status,
    pub clients: Vec<Client>,
    pub activity: Vec<Activity>,
    pub preview: Option<Preview>,
    pub setups: HashMap<String, Setup>,
    pub notice: Option<&'static str>,
    configuring: Option<String>,
}

impl Global for Bridge {}

impl Bridge {
    pub fn available(&self, path: &Path, writable: bool) -> bool {
        writable && self.database == path && self.input.is_some()
    }

    pub fn send(&mut self, command: Value) {
        let Some(input) = self.input.as_mut() else {
            return;
        };
        if command["action"] == "configure" {
            if self.configuring.is_some() {
                return;
            }
            self.configuring = command["id"].as_str().map(str::to_owned);
        }
        // The helper has a separate defaults cache. Close the pipe on a failed policy update.
        if (command["action"] == "apply" && !Mac::sync_preferences())
            || writeln!(input, "{command}").is_err()
        {
            *self = Self::default();
        }
    }

    fn accept(&mut self, event: Event) {
        self.notice = None;
        match event {
            Event::Status(status) => self.status = status,
            Event::Clients { clients } => self.clients = clients,
            Event::Activity { activity } => {
                self.preview = None;
                self.activity = activity;
            }
            Event::Item(item) => self.preview = Some(item),
            Event::Setup(setup) => {
                if self.configuring.as_ref() == Some(&setup.id) {
                    self.configuring = None;
                    if setup.state == "configured" {
                        self.notice = Some(
                            "Configuration saved. Reopen the session or restart the client to apply it.",
                        );
                    }
                }
                self.setups.insert(setup.id.clone(), setup);
            }
            Event::Copied => {
                Mac::set_preference_string(LAST_COPY, &self.status.helper);
                self.notice = Some("Copied");
            }
            Event::Saved => {
                Mac::set_preference_string(LAST_COPY, &self.status.helper);
            }
            Event::Error { message } => {
                self.notice = Some(match message.as_str() {
                    "Couldn’t Save Installer" => "Couldn’t Save Installer",
                    "Unavailable" => "Unavailable",
                    _ => "Failed",
                });
            }
        }
    }

    pub fn refresh(&mut self) {
        self.send(json!({"action":"refresh"}));
        self.send(json!({"action":"check"}));
    }
}

fn launch(database: &Path) -> io::Result<Child> {
    let exe = std::env::current_exe()?;
    if !exe.ends_with("Contents/MacOS/wdrop")
        || AppPaths::standard()
            .map(|paths| paths.database())
            .as_deref()
            != Ok(database)
        || database.is_symlink()
        || database.parent().is_none_or(Path::is_symlink)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Command::new(exe.with_file_name("wdrop-agent"))
        .arg(database)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
}

pub(crate) fn start(database: &Path, cx: &mut App) {
    if cx.has_global::<Bridge>() {
        return;
    }
    cx.set_global(Bridge {
        database: database.to_owned(),
        notice: Some("Unavailable"),
        ..Default::default()
    });
    let mut child = match launch(database) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("Agent Access unavailable: {error}");
            return;
        }
    };
    let output = child.stdout.take().expect("piped stdout");
    cx.set_global(Bridge {
        database: database.to_owned(),
        input: child.stdin.take(),
        ..Default::default()
    });
    // Close the only command pipe on quit. The adapter stops its server on EOF.
    cx.on_app_quit(|cx| {
        cx.global_mut::<Bridge>().input.take();
        async {}
    })
    .detach();
    let (sender, receiver) = async_channel::bounded(32);
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            let Ok(event) = serde_json::from_str::<Event>(&line) else {
                break;
            };
            if sender.send_blocking(event).is_err() {
                break;
            }
        }
        drop(sender);
        let _ = child.wait();
    });
    cx.spawn(async move |cx| {
        while let Ok(event) = receiver.recv().await {
            if cx
                .update_global::<Bridge, _>(|bridge, _| bridge.accept(event))
                .is_err()
            {
                return;
            }
        }
        let _ = cx.update(|cx| cx.set_global(Bridge::default()));
    })
    .detach();
}
