use crate::Platform;
use gpui::{App, Global};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    process::ChildStdin,
};
#[cfg(target_os = "macos")]
use std::{
    io::{self, BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};
#[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
    #[serde(default)]
    editing: bool,
}

#[derive(Clone, Deserialize, Default)]
pub(super) struct Status {
    pub enabled: bool,
    pub failed: bool,
    pub connections: usize,
    pub sessions: Vec<Session>,
    pub helper: String,
}

#[cfg(target_os = "macos")]
#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Event {
    Status(Status),
    Update { id: String },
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
    #[cfg(target_os = "macos")]
    pending_update: Option<(String, mpsc::Sender<()>)>,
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
        if command["action"] == "view" {
            self.preview = None;
        }
        if command["action"] == "configure" || command["action"] == "remove" {
            if self.configuring.is_some() {
                return;
            }
            self.notice = None;
            self.configuring = command["id"].as_str().map(str::to_owned);
        }
        // The helper has a separate defaults cache. Close the pipe on a failed policy update.
        if (command["action"] == "apply" && !Platform::sync_preferences())
            || writeln!(input, "{command}").is_err()
        {
            *self = Self::default();
        }
    }

    #[cfg(target_os = "macos")]
    fn accept(&mut self, event: Event) {
        match event {
            Event::Update { id } => {
                if self
                    .pending_update
                    .as_ref()
                    .is_some_and(|(expected, _)| expected == &id)
                    && let Some((_, reply)) = self.pending_update.take()
                {
                    let _ = reply.send(());
                }
            }
            Event::Status(status) => self.status = status,
            Event::Clients { clients } => self.clients = clients,
            Event::Activity { activity } => {
                self.preview = None;
                self.activity = activity;
            }
            Event::Item(item) => self.preview = Some(item),
            Event::Setup(setup) => {
                if setup.editing && self.configuring.as_ref() == Some(&setup.id) {
                    self.configuring = None;
                    if matches!(setup.state.as_str(), "configured" | "unconfigured") {
                        self.notice = Some(
                            "Configuration saved. Reopen the session or restart the client to apply it.",
                        );
                    }
                }
                self.setups.insert(setup.id.clone(), setup);
            }
            Event::Copied => {
                Platform::set_preference_string(LAST_COPY, &self.status.helper);
                self.notice = Some("Copied");
            }
            Event::Saved => {
                Platform::set_preference_string(LAST_COPY, &self.status.helper);
            }
            Event::Error { message } => {
                self.preview = None;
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

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
struct UpdateRequest {
    action: &'static str,
    reply: mpsc::Sender<()>,
}

// Sparkle calls these serially on a worker. Only GPUI owns the command pipe,
// so quitting still closes it even though the callbacks live for the process.
#[cfg(target_os = "macos")]
fn install_update_handler(cx: &mut App) {
    let (requests, receiver) = async_channel::unbounded::<UpdateRequest>();
    let request = move |action: &'static str| -> Result<(), String> {
        let (reply, result) = mpsc::channel();
        requests
            .try_send(UpdateRequest { action, reply })
            .map_err(|_| "Agent bridge closed".to_owned())?;
        result
            .recv_timeout(Duration::from_secs(30))
            .map_err(|error| format!("Agent {action}: {error}"))
    };
    let prepare = request.clone();
    Platform::set_update_agent_handler(
        move || prepare("suspend"),
        move || {
            if let Err(error) = request("resume") {
                eprintln!("{error}");
            }
        },
    );
    cx.spawn(async move |cx| {
        while let Ok(request) = receiver.recv().await {
            if cx
                .update_global::<Bridge, _>(|bridge, _| {
                    if bridge.input.is_some() {
                        let id = uuid::Uuid::new_v4().to_string();
                        bridge.pending_update = Some((id.clone(), request.reply));
                        bridge.send(json!({"action":request.action, "id":id}));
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

#[cfg(not(target_os = "macos"))]
pub(crate) fn start(_database: &Path, cx: &mut App) {
    if !cx.has_global::<Bridge>() {
        cx.set_global(Bridge::default());
    }
}

#[cfg(target_os = "macos")]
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
    install_update_handler(cx);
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

#[cfg(all(test, not(target_os = "macos")))]
#[gpui::test]
fn unsupported_agent_backend_initializes_bridge_state(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        start(Path::new("unused"), app);
        assert!(app.has_global::<Bridge>());
    });
}
