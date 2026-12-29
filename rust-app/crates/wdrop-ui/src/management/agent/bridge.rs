use crate::Platform;
use gpui::{App, AppContext, Global};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;
use wdrop_agent::{
    AgentCliConfiguration, AgentPolicySource, AgentService, AgentSettings, AgentSetupClient,
    AgentSetupState, ApprovalCard, ApprovalCoordinator, ApprovalEvent, ApprovalScope,
    CategoryNameSource, Clock, DefaultImagePreview, ImagePreview, PeerIdentity, SystemClock,
    cli_command_for_copy, generic_mcp_json, helper_path, mcp_server_name_for_data_directory,
    sync_helper_endpoint_metadata, write_desktop_installer,
};
use wdrop_agent_ipc::{BridgeServer, CallHandler, Endpoint, PeerAuthorizer};
use wdrop_domain::{
    AgentActivityEntry, AgentActivityItemStatus, AgentClientRecord, Representation, Zone,
};
use wdrop_intelligence::Catalog;
use wdrop_persistence::DatabaseWriter;

pub(super) const LAST_COPY: &str = "agentAccess.lastCopiedHelperPath";

#[derive(Clone)]
pub(super) struct Client {
    pub client_key: String,
    pub display_name: String,
    pub signing_identifier: Option<String>,
    pub executable_path: Option<String>,
    pub last_call_at: f64,
    pub decision: Option<String>,
    pub access: Option<Scope>,
}

#[derive(Clone)]
pub(super) struct Scope {
    pub read_zones: Vec<String>,
    pub may_write: bool,
}

#[derive(Clone)]
pub(super) struct Session {
    pub id: String,
    pub name: String,
    pub pid: i32,
}

#[derive(Clone)]
pub(super) struct Activity {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub time: f64,
    pub tool: String,
    pub outcome: String,
    pub items: Vec<Item>,
}

#[derive(Clone)]
pub(super) struct Item {
    pub id: String,
    pub title: Option<String>,
    pub status: Option<String>,
}

#[derive(Clone)]
pub(super) struct Preview {
    pub id: String,
    pub title: String,
    pub source: String,
    pub text: String,
}

impl Preview {
    fn load(service: &AgentService, id: uuid::Uuid) -> Option<Self> {
        let item = service.item_for_activity(id).ok()??;
        let text = wdrop_domain::item_excerpt(&item.search_text, item.is_file())
            .unwrap_or_default()
            .graphemes(true)
            .take(4_000)
            .collect();
        Some(Self {
            id: id.to_string().to_uppercase(),
            title: item.title,
            source: item.source_app_name.unwrap_or_default(),
            text,
        })
    }
}

#[derive(Clone)]
pub(super) struct Setup {
    pub id: String,
    pub state: String,
    pub project: bool,
}

#[derive(Clone, Default)]
pub(super) struct Status {
    pub enabled: bool,
    pub failed: bool,
    pub connections: usize,
    pub sessions: Vec<Session>,
    pub helper: String,
}

struct ServiceHandler(Arc<AgentService>);

impl CallHandler<PeerIdentity> for ServiceHandler {
    fn handle(
        &self,
        peer: &PeerIdentity,
        call: wdrop_agent_protocol::AgentToolCall,
        token: &wdrop_agent_protocol::CallToken,
    ) -> wdrop_agent_protocol::AgentToolResult {
        self.0.handle(peer, call, token)
    }
}

type ActiveBridgeServer =
    BridgeServer<PeerIdentity, Arc<dyn PeerAuthorizer<PeerIdentity>>, ServiceHandler>;

#[derive(Clone)]
struct Runtime {
    service: Arc<AgentService>,
    endpoint: Endpoint,
    listener: Arc<Mutex<Listener>>,
    approval: Arc<ApprovalCoordinator>,
}

#[derive(Default)]
struct Listener {
    server: Option<ActiveBridgeServer>,
    updating: bool,
}

impl Runtime {
    fn apply(&self, settings: &AgentSettings) {
        let mut listener = self.listener.lock().unwrap();
        if !settings.enabled {
            self.service.suspend();
            listener.server = None;
            self.service.clear_sessions();
            return;
        }
        if listener.updating {
            return;
        }
        self.approval
            .refresh_scope(ApprovalScope::from_settings(settings));
        self.service.resume();
        if listener.server.is_none() {
            match BridgeServer::start(
                &self.endpoint,
                wdrop_platform::agent_authorizer(),
                ServiceHandler(self.service.clone()),
                None,
            ) {
                Ok(server) => listener.server = Some(server),
                Err(error) => eprintln!("无法启动 Agent 监听：{error}"),
            }
        }
    }

    fn cancel_calls(&self, key: &str) {
        if let Some(server) = &self.listener.lock().unwrap().server {
            server.cancel_calls(key);
        }
    }

    fn suspend(&self) {
        let mut listener = self.listener.lock().unwrap();
        listener.updating = true;
        self.service.suspend();
        if let Some(server) = &listener.server {
            server.suspend_and_drain();
        }
    }

    fn resume(&self) {
        {
            let mut listener = self.listener.lock().unwrap();
            listener.updating = false;
            if let Some(server) = &listener.server {
                server.resume();
            }
        }
        self.apply(&PlatformPolicy.settings());
    }
}

#[derive(Clone, Copy)]
enum SetupAction {
    Check,
    Configure(AgentSetupClient, bool),
    Remove(AgentSetupClient),
}

#[derive(Default)]
pub(super) struct Bridge {
    pub(super) database: PathBuf,
    runtime: Option<Runtime>,
    pub setup_busy: bool,
    pub status: Status,
    pub clients: Vec<Client>,
    pub activity: Vec<Activity>,
    pub preview: Option<Preview>,
    pub setups: HashMap<String, Setup>,
    pub notice: Option<&'static str>,
    pub approval: Option<ApprovalCard>,
}

impl Global for Bridge {}

impl Bridge {
    pub fn available(&self, path: &Path, writable: bool) -> bool {
        writable && self.database == path && self.runtime.is_some()
    }

    pub fn send(&mut self, command: Value, cx: &mut App) {
        let action = command["action"].as_str().unwrap_or_default();
        match action {
            "apply" => {
                let settings = PlatformPolicy.settings();
                if let Some(runtime) = &self.runtime {
                    runtime.apply(&settings);
                }
                self.refresh();
            }
            "refresh" => self.refresh(),
            "check" => self.run_setup(SetupAction::Check, cx),
            "decision" => {
                let Some(key) = command["id"].as_str() else {
                    return;
                };
                let Some(value) = command["value"].as_bool() else {
                    return;
                };
                if let Some(runtime) = &self.runtime {
                    let decision = if value {
                        wdrop_domain::AgentDecision::Allowed
                    } else {
                        wdrop_domain::AgentDecision::Denied
                    };
                    match runtime.service.set_decision(key, decision) {
                        Ok(revoked) => {
                            if revoked {
                                runtime.cancel_calls(key);
                            }
                            self.notice = None;
                        }
                        Err(_) => self.notice = Some("Unavailable"),
                    }
                }
                self.refresh();
            }
            "scope" => {
                let Some(key) = command["id"].as_str() else {
                    return;
                };
                let Some(scope) = command["scope"].as_str() else {
                    return;
                };
                let Some(value) = command["value"].as_bool() else {
                    return;
                };
                if let Some(runtime) = &self.runtime {
                    let _ = runtime.service.update_access(key, |access| {
                        if scope == "write" {
                            access.may_write = value;
                        } else if let Ok(zone) =
                            serde_json::from_value::<Zone>(Value::String(scope.to_owned()))
                        {
                            if value {
                                access.read_zones.insert(zone);
                            } else {
                                access.read_zones.remove(&zone);
                            }
                        }
                    });
                }
                self.refresh();
            }
            "revoke" => {
                let Some(id) = command["id"].as_str() else {
                    return;
                };
                if let Some(runtime) = &self.runtime {
                    runtime.service.revoke_session(id);
                    runtime.cancel_calls(id);
                }
                self.refresh();
            }
            "clear" => {
                if let Some(runtime) = &self.runtime {
                    if runtime.service.clear_activity().is_ok() {
                        self.preview = None;
                    }
                }
                self.refresh();
            }
            "view" => {
                let Some(id) = command["id"]
                    .as_str()
                    .and_then(|id| uuid::Uuid::parse_str(id).ok())
                else {
                    return;
                };
                let Some(runtime) = &self.runtime else {
                    return;
                };
                self.preview = Preview::load(&runtime.service, id);
                self.notice = self.preview.is_none().then_some("Unavailable");
            }
            "closePreview" => self.preview = None,
            "copy" => self.copy(command["id"].as_str().unwrap_or_default()),
            "configure" | "remove" => {
                let Some(client) = command["id"].as_str().and_then(AgentSetupClient::from_id)
                else {
                    return;
                };
                let operation = if action == "remove" {
                    SetupAction::Remove(client)
                } else {
                    SetupAction::Configure(client, command["value"].as_bool().unwrap_or(false))
                };
                self.run_setup(operation, cx);
            }
            "installer" => self.save_installer(cx),
            "suspend" => {
                if let Some(runtime) = &self.runtime {
                    runtime.suspend();
                }
            }
            "resume" => {
                if let Some(runtime) = &self.runtime {
                    runtime.resume();
                }
            }
            _ => {}
        }
    }

    fn refresh(&mut self) {
        self.status.enabled = enabled();
        let helper = helper_path();
        if let (Some(helper_bin), Some(data_dir)) = (helper.as_deref(), self.database.parent()) {
            sync_helper_endpoint_metadata(helper_bin, data_dir);
        }
        self.status.helper = helper
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(runtime) = &self.runtime else {
            self.status.failed = true;
            return;
        };
        {
            let listener = runtime.listener.lock().unwrap();
            self.status.failed =
                self.status.helper.is_empty() || (self.status.enabled && listener.server.is_none());
            self.status.connections = listener
                .server
                .as_ref()
                .map_or(0, BridgeServer::connection_count);
        }
        runtime.service.prune_exited_sessions(is_pid_alive);
        self.status.sessions = runtime
            .service
            .active_sessions()
            .into_iter()
            .map(|(id, name, pid)| Session { id, name, pid })
            .collect();
        self.clients = runtime
            .service
            .clients()
            .unwrap_or_default()
            .into_iter()
            .map(client_view)
            .collect();
        self.activity = runtime
            .service
            .activity(20)
            .unwrap_or_default()
            .into_iter()
            .map(activity_view)
            .collect();
        if let Some(preview) = &self.preview {
            self.preview = self
                .activity
                .iter()
                .flat_map(|entry| &entry.items)
                .find(|item| item.id == preview.id && item.status.is_none())
                .and_then(|item| uuid::Uuid::parse_str(&item.id).ok())
                .and_then(|id| Preview::load(&runtime.service, id));
        }
    }

    fn server_name(&self) -> String {
        Platform::app_data_directory()
            .or_else(|| {
                wdrop_persistence::AppPaths::standard()
                    .ok()
                    .map(|paths| paths.root)
            })
            .as_deref()
            .map(mcp_server_name_for_data_directory)
            .unwrap_or_else(|| "wdrop".to_owned())
    }

    fn run_setup(&mut self, action: SetupAction, cx: &mut App) {
        if self.setup_busy {
            return;
        }
        let Some(helper) = helper_path() else {
            self.notice = Some("Unavailable");
            return;
        };
        let name = self.server_name();
        let clients = match action {
            SetupAction::Check => AgentSetupClient::ALL.to_vec(),
            SetupAction::Configure(client, _) | SetupAction::Remove(client) => vec![client],
        };
        let jobs: Vec<_> = clients
            .into_iter()
            .map(|client| {
                let key = format!("agentAccess.lastConfiguredHelperPath.{}", client.id());
                let previous = Platform::preference_string(&key, "");
                (client, key, previous)
            })
            .collect();
        self.setup_busy = true;
        let database = self.database.clone();
        cx.spawn(async move |cx| {
            let (helper, results) = cx.background_spawn(async move {
                let config = AgentCliConfiguration::from_env();
                let results: Vec<_> = jobs.into_iter().map(|(client, key, previous)| {
                    let previous = (!previous.is_empty()).then_some(previous.as_str());
                    let status = match action {
                        SetupAction::Check => config.status(client, &name, &helper, previous),
                        SetupAction::Configure(_, update) => config.configure(client, &name, &helper, previous, update),
                        SetupAction::Remove(_) => config.remove(client, &name, &helper),
                    };
                    (client, key, status)
                }).collect();
                (helper, results)
            }).await;
            let _ = cx.update_global::<Bridge, _>(|bridge, _| {
                if bridge.database != database { return; }
                bridge.setup_busy = false;
                if helper_path().as_ref() != Some(&helper) {
                    bridge.setups.clear();
                    bridge.notice = Some("Unavailable");
                    return;
                }
                for (client, key, status) in results {
                    let configured = status.state == AgentSetupState::Configured;
                    let removed = matches!(action, SetupAction::Remove(_)) && status.state == AgentSetupState::Unconfigured;
                    if configured {
                        Platform::set_preference_string(&key, &helper.to_string_lossy());
                    } else if removed {
                        Platform::set_preference_string(&key, "");
                    }
                    if !matches!(action, SetupAction::Check) {
                        bridge.notice = Some(if removed || (configured && matches!(action, SetupAction::Configure(..))) {
                            "Configuration saved. Reopen the session or restart the client to apply it."
                        } else { "Couldn’t Configure" });
                    }
                    bridge.setups.insert(client.id().into(), Setup {
                        id: client.id().into(), state: status.state.as_str().into(), project: status.project_override,
                    });
                }
            });
        }).detach();
    }

    fn copy(&mut self, id: &str) {
        let Some(helper) = helper_path() else {
            self.notice = Some("Unavailable");
            return;
        };
        let name = self.server_name();
        let text = match id {
            "claude" => cli_command_for_copy(AgentSetupClient::ClaudeCode, &name, &helper),
            "codex" => cli_command_for_copy(AgentSetupClient::Codex, &name, &helper),
            "json" => generic_mcp_json(&name, &helper),
            _ => return,
        };
        if wdrop_platform::write_clipboard(&[Representation::plain_text(&text)]).is_ok() {
            Platform::set_preference_string(LAST_COPY, &helper.to_string_lossy());
            self.notice = Some("Copied");
        } else {
            self.notice = Some("Unavailable");
        }
    }

    fn save_installer(&mut self, cx: &mut App) {
        let Some(helper) = helper_path() else {
            self.notice = Some("Couldn’t Save Installer");
            return;
        };
        self.prompt_installer(helper, cx);
    }

    fn prompt_installer(&self, helper: PathBuf, cx: &mut App) {
        let name = self.server_name();
        let directory = default_downloads_directory()
            .or_else(std::env::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let save = cx.prompt_for_new_path(&directory, Some(&format!("{name}.mcpb")));
        let version = Platform::app_info("CFBundleShortVersionString")
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
        let database = self.database.clone();
        cx.spawn(async move |cx| {
            let saved = match save.await {
                Ok(Ok(None)) => return,
                Ok(Ok(Some(path)))
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("mcpb")) =>
                {
                    let executable = helper.clone();
                    cx.background_spawn(async move {
                        write_desktop_installer(
                            &path,
                            &name,
                            &version,
                            "Connect Claude Desktop to wdrop over a local MCP connection.",
                            &executable,
                        )
                        .ok()
                        .map(|_| path)
                    })
                    .await
                }
                _ => None,
            };
            let _ = cx.update_global::<Bridge, _>(|bridge, cx| {
                if bridge.database != database {
                    return;
                }
                bridge.notice = Some(if let Some(path) = saved {
                    Platform::set_preference_string(LAST_COPY, &helper.to_string_lossy());
                    cx.reveal_path(&path);
                    "Saved"
                } else {
                    "Couldn’t Save Installer"
                });
            });
        })
        .detach();
    }
}

struct PlatformPolicy;

impl AgentPolicySource for PlatformPolicy {
    fn settings(&self) -> AgentSettings {
        let clipboard = Platform::clipboard_preferences();
        let mut excluded_apps: BTreeSet<String> =
            clipboard.clipboard_ignored_apps.into_iter().collect();
        excluded_apps.extend(Platform::preference_strings(
            wdrop_domain::PreferenceKey::AGENT_EXCLUDED_APPS,
        ));
        let excluded_collections =
            Platform::preference_strings(wdrop_domain::PreferenceKey::AGENT_EXCLUDED_COLLECTIONS)
                .into_iter()
                .filter_map(|id| uuid::Uuid::parse_str(&id).ok())
                .collect();
        let mut zones = BTreeSet::new();
        if Platform::preference_bool(wdrop_domain::PreferenceKey::AGENT_READS_SHELF, true) {
            zones.insert(Zone::Shelf);
        }
        if Platform::preference_bool(wdrop_domain::PreferenceKey::AGENT_READS_LIBRARY, true) {
            zones.insert(Zone::Library);
        }
        if Platform::preference_bool(wdrop_domain::PreferenceKey::AGENT_READS_CLIPBOARD, false) {
            zones.insert(Zone::Clipboard);
        }
        AgentSettings {
            enabled: Platform::preference_bool(
                wdrop_domain::PreferenceKey::AGENT_ACCESS_ENABLED,
                false,
            ) && Platform::preference_bool(
                wdrop_domain::PreferenceKey::AGENT_ACCESS_EXPLAINED,
                false,
            ),
            zones,
            clipboard_hours: Platform::preference_integer(
                wdrop_domain::PreferenceKey::AGENT_CLIPBOARD_HOURS,
                24,
            ),
            may_write: Platform::preference_bool(
                wdrop_domain::PreferenceKey::AGENT_MAY_WRITE,
                false,
            ),
            large_file_threshold: Platform::preference_integer(
                wdrop_domain::PreferenceKey::LARGE_FILE_THRESHOLD_MB,
                1_024,
            )
            .max(0)
            .saturating_mul(1_048_576),
            converts_references_when_pinning: Platform::preference_bool(
                wdrop_domain::PreferenceKey::PIN_CONVERTS_REFERENCES,
                true,
            ),
            excluded_apps,
            excluded_collections,
        }
    }
}

struct CategoryNames;

impl CategoryNameSource for CategoryNames {
    fn names(&self) -> BTreeMap<String, Vec<String>> {
        let catalog = Catalog::from_preference(
            Platform::preference_data(wdrop_domain::PreferenceKey::CLASSIFICATION_CATEGORIES)
                .as_deref(),
        );
        catalog.searchable_names()
    }
}

pub(crate) fn start(database: &Path, cx: &mut App) {
    if cx.has_global::<Bridge>() {
        return;
    }
    let mut bridge = Bridge {
        database: database.to_owned(),
        ..Bridge::default()
    };
    let writer = match DatabaseWriter::open(database) {
        Ok(writer) => writer,
        Err(error) => {
            eprintln!("Agent Access unavailable: {error}");
            bridge.status.failed = true;
            bridge.refresh();
            cx.set_global(bridge);
            return;
        }
    };
    let approval = Arc::new(ApprovalCoordinator::new());
    let service = Arc::new(AgentService::new(
        writer,
        Arc::new(PlatformPolicy),
        Arc::new(CategoryNames),
        approval.clone(),
        Arc::new(SystemClock) as Arc<dyn Clock>,
        Arc::new(DefaultImagePreview) as Arc<dyn ImagePreview>,
    ));
    let runtime = Runtime {
        service,
        endpoint: Endpoint::for_data_directory(database.parent().unwrap_or(Path::new("."))),
        listener: Arc::default(),
        approval: approval.clone(),
    };
    runtime.apply(&PlatformPolicy.settings());
    let prepare = runtime.clone();
    let resume = runtime.clone();
    Platform::set_update_agent_handler(
        move || {
            prepare.suspend();
            Ok(())
        },
        move || resume.resume(),
    );
    bridge.runtime = Some(runtime);
    bridge.refresh();
    cx.set_global(bridge);
    let events = approval.events();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            let event_for_ui = event.clone();
            if cx
                .update_global::<Bridge, _>(|bridge, _| match event {
                    ApprovalEvent::Show(card) | ApprovalEvent::Update(card) => {
                        bridge.approval = Some(card);
                    }
                    ApprovalEvent::Hide { id } => {
                        if bridge.approval.as_ref().is_some_and(|card| card.id == id) {
                            bridge.approval = None;
                        }
                    }
                })
                .is_err()
            {
                break;
            }
            let _ = cx.update(|cx| match event_for_ui {
                ApprovalEvent::Show(_) | ApprovalEvent::Update(_) => {
                    if let Some(card) = cx.global::<Bridge>().approval.clone() {
                        super::approval::present(cx, card);
                    }
                }
                ApprovalEvent::Hide { .. } => {
                    if cx.global::<Bridge>().approval.is_none() {
                        super::approval::dismiss(cx);
                    }
                }
            });
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            if cx
                .update_global::<Bridge, _>(|bridge, _| bridge.refresh())
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        if let Some(runtime) = cx.global_mut::<Bridge>().runtime.as_ref() {
            runtime.service.suspend();
            runtime.listener.lock().unwrap().server = None;
        }
        async {}
    })
    .detach();
}

pub(crate) fn submit_approval(cx: &mut App, id: uuid::Uuid, allow: bool) {
    let latest_scope = ApprovalScope::from_settings(&PlatformPolicy.settings());
    if let Some(runtime) = cx.global::<Bridge>().runtime.as_ref() {
        runtime.approval.submit_with_scope(
            id,
            if allow {
                wdrop_domain::AgentDecision::Allowed
            } else {
                wdrop_domain::AgentDecision::Denied
            },
            Some(latest_scope),
        );
    }
}

fn client_view(client: AgentClientRecord) -> Client {
    let access = client.access.map(|access| Scope {
        read_zones: access
            .read_zones
            .iter()
            .map(|zone| zone.as_db_value().to_owned())
            .collect(),
        may_write: access.may_write,
    });
    Client {
        client_key: client.client_key,
        display_name: client.display_name,
        signing_identifier: client.signing_identifier,
        executable_path: client.executable_path,
        last_call_at: client.last_call_at,
        decision: client.decision.map(|decision| {
            match decision {
                wdrop_domain::AgentDecision::Allowed => "allowed",
                wdrop_domain::AgentDecision::Denied => "denied",
            }
            .into()
        }),
        access,
    }
}

fn activity_view(entry: AgentActivityEntry) -> Activity {
    Activity {
        id: entry.record.row_id.unwrap_or_default(),
        key: entry.record.client_key,
        name: entry.record.client_name.unwrap_or_default(),
        time: entry.record.occurred_at,
        tool: entry.record.tool,
        outcome: entry.record.outcome,
        items: entry
            .items
            .into_iter()
            .map(|item| {
                let (title, status) = match item.status {
                    AgentActivityItemStatus::Available(title) => (Some(title), None),
                    AgentActivityItemStatus::Deleted => (None, Some("Deleted Item".to_owned())),
                    AgentActivityItemStatus::Sensitive => (None, Some("Sensitive Item".to_owned())),
                };
                Item {
                    id: item.id.to_string().to_uppercase(),
                    title,
                    status,
                }
            })
            .collect(),
    }
}

fn enabled() -> bool {
    Platform::preference_bool(wdrop_domain::PreferenceKey::AGENT_ACCESS_ENABLED, false)
        && Platform::preference_bool(wdrop_domain::PreferenceKey::AGENT_ACCESS_EXPLAINED, false)
}

fn default_downloads_directory() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)?;
    let dl = home.join("Downloads");
    dl.is_dir().then_some(dl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::BorrowAppContext;

    fn runtime(directory: &Path) -> Runtime {
        let approval = Arc::new(ApprovalCoordinator::new());
        let writer = DatabaseWriter::open(&directory.join("test.sqlite")).unwrap();
        let service = Arc::new(AgentService::new(
            writer,
            Arc::new(PlatformPolicy),
            Arc::new(CategoryNames),
            approval.clone(),
            Arc::new(SystemClock),
            Arc::new(DefaultImagePreview),
        ));
        Runtime {
            service,
            approval,
            endpoint: Endpoint::for_data_directory(directory),
            listener: Arc::default(),
        }
    }

    #[gpui::test]
    fn cancelling_or_selecting_an_unrelated_file_does_not_overwrite_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("notes.txt");
        std::fs::write(&target, "保留").unwrap();
        cx.update(|app| app.set_global(Bridge::default()));
        for choice in [None, Some(target.clone())] {
            let cancelled = choice.is_none();
            cx.update(|app| {
                app.update_global::<Bridge, _>(|bridge, app| {
                    bridge.prompt_installer(std::env::current_exe().unwrap(), app);
                })
            });
            assert!(cx.did_prompt_for_new_path());
            cx.simulate_new_path_selection(|_| choice);
            cx.run_until_parked();
            cx.update(|app| {
                assert_eq!(
                    app.global::<Bridge>().notice,
                    (!cancelled).then_some("Couldn’t Save Installer")
                )
            });
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "保留");
        }
    }

    #[test]
    fn disabled_access_releases_the_endpoint_and_can_restart() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = runtime(directory.path());
        let disabled = AgentSettings::default();
        let enabled = AgentSettings {
            enabled: true,
            ..Default::default()
        };
        for _ in 0..2 {
            runtime.apply(&enabled);
            assert!(runtime.listener.lock().unwrap().server.is_some());
            runtime.apply(&disabled);
            assert!(runtime.listener.lock().unwrap().server.is_none());
            let listener = wdrop_agent_ipc::LocalListener::bind(&runtime.endpoint).unwrap();
            listener.wake();
        }
    }

    #[test]
    fn preview_omits_file_paths_and_rechecks_sensitive_and_deleted_items() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = runtime(directory.path());
        let path = directory.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let row = writer.add_text("这是用于测试活动预览的条目", None).unwrap();
        let connection = rusqlite::Connection::open(&path).unwrap();
        let id = connection
            .query_row("SELECT id FROM item WHERE rowID=?", [row], |record| {
                record.get(0).map(uuid::Uuid::from_bytes)
            })
            .unwrap();
        connection.execute_batch("UPDATE item SET storage='reference',searchText='/private/a.txt'||char(10)||'公开摘录'").unwrap();
        assert_eq!(
            Preview::load(&runtime.service, id).unwrap().text,
            "公开摘录"
        );
        connection
            .execute_batch("UPDATE item SET isSensitive=1")
            .unwrap();
        assert!(Preview::load(&runtime.service, id).is_none());
        connection
            .execute_batch("UPDATE item SET isSensitive=0, deletedAt=createdAt")
            .unwrap();
        assert!(Preview::load(&runtime.service, id).is_none());
    }
}

fn is_pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { kill_probe(pid) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1) // EPERM = 1
    }
    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn GetExitCodeProcess(handle: *mut std::ffi::c_void, code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if handle.is_null() {
                return false;
            }
            let mut exit_code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            let _ = CloseHandle(handle);
            ok != 0 && exit_code == STILL_ACTIVE
        }
    }
}

#[cfg(unix)]
unsafe fn kill_probe(pid: i32) -> i32 {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid, 0) }
}
