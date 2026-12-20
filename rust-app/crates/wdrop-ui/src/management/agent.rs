use super::{
    ManagementWindow,
    settings::{button, row, section, switch},
};
use crate::management_settings::controls;
use bridge::{Activity, Bridge, Client, Preview, Scope, Session, Setup, Status};
use gpui::{AnyElement, App, Context, ElementId, div, prelude::*, px};
use serde_json::json;
use std::{collections::HashSet, path::Path};
use wdrop_domain::PreferenceKey as Pref;
use wdrop_platform::Platform;

mod approval;
mod bridge;

const ENABLED: &str = Pref::AGENT_ACCESS_ENABLED;
const EXPLAINED: &str = Pref::AGENT_ACCESS_EXPLAINED;
const READS_SHELF: &str = Pref::AGENT_READS_SHELF;
const READS_LIBRARY: &str = Pref::AGENT_READS_LIBRARY;
const READS_CLIPBOARD: &str = Pref::AGENT_READS_CLIPBOARD;
const CLIPBOARD_HOURS: &str = Pref::AGENT_CLIPBOARD_HOURS;
const MAY_WRITE: &str = Pref::AGENT_MAY_WRITE;
const EXCLUDED_APPS: &str = Pref::AGENT_EXCLUDED_APPS;
const EXCLUDED_COLLECTIONS: &str = Pref::AGENT_EXCLUDED_COLLECTIONS;

#[derive(Default)]
pub(super) struct Agent {
    database: std::path::PathBuf,
    writable: bool,
    observing: bool,
    enabled: bool,
    explained: bool,
    reads_shelf: bool,
    reads_library: bool,
    reads_clipboard: bool,
    clipboard_hours: i64,
    may_write: bool,
    excluded_apps: Vec<String>,
    excluded_collections: HashSet<String>,
    status: Status,
    clients: Vec<Client>,
    sessions: Vec<Session>,
    activity: Vec<Activity>,
    setups: Vec<Setup>,
    setup_busy: bool,
    preview: Option<Preview>,
    notice: Option<String>,
    expanded: HashSet<String>,
    disclosure: bool,
    show_apps: bool,
    show_collections: bool,
    helper_available: bool,
}

impl Agent {
    pub(super) fn refresh(
        &mut self,
        database: &Path,
        writable: bool,
        cx: &mut Context<ManagementWindow>,
    ) {
        self.database = database.to_owned();
        self.writable = writable;
        self.enabled = enabled();
        self.explained = Platform::preference_bool(EXPLAINED, false);
        self.reads_shelf = Platform::preference_bool(READS_SHELF, true);
        self.reads_library = Platform::preference_bool(READS_LIBRARY, true);
        self.reads_clipboard = Platform::preference_bool(READS_CLIPBOARD, false);
        self.clipboard_hours = Platform::preference_integer(CLIPBOARD_HOURS, 24);
        self.may_write = Platform::preference_bool(MAY_WRITE, false);
        self.excluded_apps = Platform::preference_strings(EXCLUDED_APPS);
        self.excluded_collections = Platform::preference_strings(EXCLUDED_COLLECTIONS)
            .into_iter()
            .map(|id| id.to_ascii_uppercase())
            .collect();
        let connected = helper_backend_supported() && writable && cx.has_global::<Bridge>();
        if connected {
            cx.read_global::<Bridge, _>(|bridge, _| self.sync(bridge));
        } else {
            self.helper_available = false;
            self.disclosure = false;
            self.clients.clear();
            self.sessions.clear();
            self.activity.clear();
            self.preview = None;
            self.setups.clear();
            self.notice = None;
        }
        if connected && !self.observing {
            cx.observe_global::<Bridge>(|manager, cx| {
                cx.read_global::<Bridge, _>(|bridge, _| manager.agent.sync(bridge));
                cx.notify();
            })
            .detach();
            self.observing = true;
        }
        if connected {
            cx.update_global::<Bridge, _>(|bridge, cx| {
                if bridge.available(database, writable) {
                    bridge.send(json!({"action":"apply"}), cx);
                    bridge.send(json!({"action":"check"}), cx);
                }
            });
        }
    }

    fn sync(&mut self, bridge: &Bridge) {
        if !self.writable || self.database != bridge.database {
            return;
        }
        self.enabled = enabled();
        self.helper_available =
            bridge.available(&self.database, self.writable) && !bridge.status.helper.is_empty();
        if !self.helper_available {
            self.disclosure = false;
        }
        self.status = bridge.status.clone();
        self.clients = bridge.clients.clone();
        self.sessions = bridge.status.sessions.clone();
        self.activity = bridge.activity.clone();
        self.preview = bridge.preview.clone();
        self.setups = bridge.setups.values().cloned().collect();
        self.setup_busy = bridge.setup_busy;
        self.notice = bridge.notice.map(str::to_owned);
    }

    fn send(&mut self, command: serde_json::Value, cx: &mut Context<ManagementWindow>) {
        if !self.writable || !cx.has_global::<Bridge>() {
            return;
        }
        cx.update_global::<Bridge, _>(|bridge, cx| {
            if bridge.available(&self.database, self.writable) {
                bridge.send(command, cx);
            }
        });
    }

    fn set_bool(&mut self, key: &'static str, value: bool, cx: &mut Context<ManagementWindow>) {
        Platform::set_preference_bool(key, value);
        if key == ENABLED {
            self.enabled = value;
            if !value {
                apply_preferences(cx);
                cx.notify();
                return;
            }
        }
        if key == READS_SHELF {
            self.reads_shelf = value;
        }
        if key == READS_LIBRARY {
            self.reads_library = value;
        }
        if key == READS_CLIPBOARD {
            self.reads_clipboard = value;
        }
        if key == MAY_WRITE {
            self.may_write = value;
        }
        self.send(json!({"action":"apply"}), cx);
        cx.notify();
    }

    fn toggle_excluded_collection(&mut self, id: String, excluded: bool) {
        if excluded {
            self.excluded_collections.insert(id);
        } else {
            self.excluded_collections.remove(&id);
        }
        let mut values: Vec<_> = self.excluded_collections.iter().cloned().collect();
        values.sort();
        Platform::set_preference_strings(EXCLUDED_COLLECTIONS, &values);
    }
}

pub(crate) fn start(database: &Path, cx: &mut App) {
    bridge::start(database, cx);
    publish_status(cx);
    cx.observe_global::<Bridge>(|cx| publish_status(cx))
        .detach();
}

fn enabled() -> bool {
    helper_backend_supported()
        && Platform::preference_bool(ENABLED, false)
        && Platform::preference_bool(EXPLAINED, false)
}

fn helper_backend_supported() -> bool {
    wdrop_platform::CAPABILITIES.agent_access.available()
}

fn unavailable_label(chinese: bool) -> String {
    if chinese {
        "当前平台未提供 Agent 接入".into()
    } else {
        "Agent access is unavailable on this platform.".into()
    }
}

fn menu_status(status: &Status, chinese: bool) -> Option<String> {
    enabled().then(|| connection_label(status, chinese))
}

fn connection_label(status: &Status, chinese: bool) -> String {
    let key = if status.failed || !status.enabled {
        "Couldn’t Start Agent Access"
    } else if status.connections == 0 {
        "Waiting for an Agent"
    } else {
        "%lld Connected"
    };
    crate::localized(key, chinese, false).replace("%lld", &status.connections.to_string())
}

fn publish_status(cx: &App) {
    let bridge = cx.global::<Bridge>();
    crate::services::with_status(cx, |item, chinese| {
        item.set_agent_status(menu_status(&bridge.status, chinese).as_deref());
    });
}

pub(crate) fn disable_agent_access(cx: &mut App) {
    Platform::set_preference_bool(ENABLED, false);
    apply_preferences(cx);
}

pub(super) fn apply_preferences(cx: &mut App) {
    if cx.has_global::<Bridge>() {
        cx.update_global::<Bridge, _>(|bridge, cx| bridge.send(json!({"action":"apply"}), cx));
    }
}

pub(super) fn sections(
    manager: &ManagementWindow,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> Vec<AnyElement> {
    let agent = &manager.agent;
    let can_toggle = manager.writable && (agent.enabled || agent.helper_available);
    let mut sections = vec![section(
        "",
        vec![
            controls::icon_row(
                "app.connected.to.app.below.fill",
                &manager.t("Enable Agent Access"),
                Some(&manager.t("Sensitive items stay private")),
                switch("agent-access-enabled", agent.enabled)
                    .when(!can_toggle, |control| {
                        control.opacity(0.45).cursor_default()
                    })
                    .on_click(cx.listener(|manager, _, _, cx| {
                        if !manager.writable
                            || (!manager.agent.enabled && !manager.agent.helper_available)
                        {
                            return;
                        }
                        if !manager.agent.enabled && !manager.agent.explained {
                            manager.agent.disclosure = true;
                        } else {
                            let next = !manager.agent.enabled;
                            manager.agent.set_bool(ENABLED, next, cx);
                        }
                        cx.notify();
                    })),
                dark,
            ),
            status_row(manager, dark),
        ],
        dark,
    )];

    if agent.disclosure {
        sections.push(disclosure(manager, dark, cx));
    }
    let mut read_access = vec![
        preference_switch(
            manager,
            "tray",
            "Shelf",
            READS_SHELF,
            agent.reads_shelf,
            dark,
            cx,
        ),
        preference_switch(
            manager,
            "archivebox",
            "Library",
            READS_LIBRARY,
            agent.reads_library,
            dark,
            cx,
        ),
        preference_switch(
            manager,
            "doc.on.clipboard",
            "Clipboard History",
            READS_CLIPBOARD,
            agent.reads_clipboard,
            dark,
            cx,
        ),
    ];
    if agent.reads_clipboard {
        read_access.push(choice_row(
            manager,
            "clock",
            "Clipboard History Range",
            agent.clipboard_hours,
            dark,
            cx,
        ));
        read_access.push(
            value_label(
                &manager.t("Screenshots aren’t checked for sensitive content."),
                dark,
            )
            .into_any_element(),
        );
    }
    sections.push(section(&manager.t("Read Access"), read_access, dark));
    sections.push(section(
        &manager.t("Write Access"),
        vec![preference_switch(
            manager,
            "square.and.pencil",
            "Allow Agents to Add and Organize Items",
            MAY_WRITE,
            agent.may_write,
            dark,
            cx,
        )],
        dark,
    ));
    sections.push(exclusions(manager, dark, cx));
    sections.push(connection(manager, dark, cx));
    sections.push(clients(manager, dark, cx));
    sections.push(activities(manager, dark, cx));

    sections
}

fn status_row(manager: &ManagementWindow, dark: bool) -> AnyElement {
    let agent = &manager.agent;
    let label = if !agent.writable {
        manager.t("Read-only (cannot add or edit)")
    } else if agent.enabled && agent.status.failed {
        manager.t("Couldn’t Start Agent Access")
    } else if !agent.helper_available {
        unavailable_label(manager.chinese)
    } else if !agent.enabled {
        manager.t("Off")
    } else {
        connection_label(&agent.status, manager.chinese)
    };
    let icon = if !agent.helper_available || !agent.writable {
        "questionmark.circle.fill"
    } else if label == manager.t("Off") {
        "pause.circle.fill"
    } else if label == manager.t("Couldn’t Start Agent Access") {
        "exclamationmark.triangle.fill"
    } else if label == manager.t("Waiting for an Agent") {
        "clock.fill"
    } else {
        "checkmark.circle.fill"
    };
    let color = if icon == "checkmark.circle.fill" {
        gpui::rgb(0x34c759)
    } else if icon == "exclamationmark.triangle.fill" {
        gpui::rgb(0xff3b30)
    } else if icon == "clock.fill" {
        gpui::rgb(0xff9f0a)
    } else if dark {
        gpui::rgb(0xa9a9ae)
    } else {
        gpui::rgb(0x68686e)
    };
    controls::icon_row(
        "dot.radiowaves.left.and.right",
        &manager.t("Status"),
        None,
        controls::status_badge(label, icon, color, dark),
        dark,
    )
}

fn preference_switch(
    manager: &ManagementWindow,
    icon: &'static str,
    title: &str,
    key: &'static str,
    current: bool,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let active = manager.writable && manager.agent.enabled && manager.agent.helper_available;
    let control = switch(key, current);
    let control = if active {
        crate::management_settings::controls::focusable(control, dark)
    } else {
        control.opacity(0.45).cursor_default()
    };
    controls::icon_row(
        icon,
        &manager.t(title),
        None,
        control.on_click(cx.listener(move |manager, _, _, cx| {
            if !manager.writable || !manager.agent.helper_available || !manager.agent.enabled {
                return;
            }
            let value = !Platform::preference_bool(key, current);
            manager.agent.set_bool(key, value, cx);
        })),
        dark,
    )
}

fn choice_row(
    manager: &ManagementWindow,
    icon: &'static str,
    title: &str,
    value: i64,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let options = [
        (1, "1 Hour"),
        (24, "24 Hours"),
        (168, "7 Days"),
        (0, "All History"),
    ];
    let selected = options.iter().position(|(hours, _)| *hours == value);
    let labels = options.map(|(_, label)| manager.t(label));
    let active = manager.writable && manager.agent.enabled && manager.agent.helper_available;
    let (control, bounds) = crate::management_settings::controls::track_bounds(
        button("agent-hours", labels[selected.unwrap_or(1)].clone(), dark)
            .gap(px(6.))
            .child(crate::tinted_symbol(
                "chevron.down",
                crate::primary_text_color(dark),
                9.,
            )),
    );
    let control = if active {
        crate::management_settings::controls::focusable(control, dark)
    } else {
        control.opacity(0.45).cursor_default()
    };
    let control = control.on_click(cx.listener(move |m, event, window, cx| {
        if m.agent.enabled && m.agent.helper_available {
            let anchor =
                crate::management_settings::controls::picker_origin(&bounds, event, selected);
            m.show_picker(
                labels.to_vec(),
                selected,
                anchor,
                window,
                cx,
                move |m, index, cx| {
                    if !m.agent.enabled || !m.agent.helper_available {
                        return;
                    }
                    let hours = options[index].0;
                    Platform::set_preference_integer(CLIPBOARD_HOURS, hours);
                    m.agent.clipboard_hours = hours;
                    m.agent.send(json!({"action":"apply"}), cx);
                    cx.notify();
                },
            );
        }
    }));
    controls::icon_row(icon, &manager.t(title), None, control, dark)
}

fn exclusions(
    manager: &ManagementWindow,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let mut rows = Vec::new();
    let add = button("agent-add-app", manager.t("Add App"), dark).on_click(cx.listener(
        |manager, _, _, cx| {
            if !manager.writable {
                return;
            }
            let chinese = manager.chinese;
            cx.spawn(async move |weak, cx| {
                let picked = Platform::choose_apps(chinese).await;
                let _ = weak.update(cx, |manager, cx| {
                    let mut apps: HashSet<_> = manager.agent.excluded_apps.drain(..).collect();
                    apps.extend(picked);
                    manager.agent.excluded_apps = apps.into_iter().collect();
                    manager.agent.excluded_apps.sort();
                    Platform::set_preference_strings(EXCLUDED_APPS, &manager.agent.excluded_apps);
                    apply_preferences(cx);
                    cx.notify();
                });
            })
            .detach();
        },
    ));
    let show_apps = controls::disclosure_row(
        "toggle-apps",
        manager.t("Excluded Apps"),
        manager.agent.show_apps,
        dark,
    )
    .on_click(cx.listener(|m, _, _, cx| {
        m.agent.show_apps = !m.agent.show_apps;
        cx.notify();
    }));
    rows.push(show_apps.into_any_element());
    if manager.agent.show_apps {
        rows.push(row("", None, add, dark));
        for (index, app) in manager.agent.excluded_apps.iter().enumerate() {
            let app_id = app.clone();
            let display = app.rsplit(['/', '\\']).next().unwrap_or(app);
            let remove = button(
                ElementId::Name(format!("remove-app-{index}").into()),
                manager.t("Remove"),
                dark,
            )
            .on_click(cx.listener(move |manager, _, _, cx| {
                if !manager.writable {
                    return;
                }
                manager.agent.excluded_apps.retain(|entry| entry != &app_id);
                Platform::set_preference_strings(EXCLUDED_APPS, &manager.agent.excluded_apps);
                apply_preferences(cx);
                cx.notify();
            }));
            rows.push(row(display, Some(app), remove, dark));
        }
    }
    if !manager.collections.is_empty() {
        let show = controls::disclosure_row(
            "toggle-collections",
            manager.t("Excluded Collections"),
            manager.agent.show_collections,
            dark,
        )
        .on_click(cx.listener(|m, _, _, cx| {
            m.agent.show_collections = !m.agent.show_collections;
            cx.notify();
        }));
        rows.push(show.into_any_element());
    }
    if manager.agent.show_collections {
        for collection in &manager.collections {
            let id = collection.id.to_string().to_ascii_uppercase();
            let excluded = manager.agent.excluded_collections.contains(&id);
            let collection_id = id.clone();
            let control = switch(
                ElementId::Name(format!("exclude-collection-{id}").into()),
                excluded,
            )
            .on_click(cx.listener(move |manager, _, _, cx| {
                if !manager.writable {
                    return;
                }
                manager
                    .agent
                    .toggle_excluded_collection(collection_id.clone(), !excluded);
                apply_preferences(cx);
                cx.notify();
            }));
            rows.push(row(&collection.name, None, control, dark));
        }
    }
    section(&manager.t("Agent Exclusions"), rows, dark)
}

fn connection(
    manager: &ManagementWindow,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let available = manager.agent.helper_available;
    if !available {
        return section(
            &manager.t("Connect via MCP"),
            vec![controls::icon_row(
                "terminal",
                &unavailable_label(manager.chinese),
                None,
                div(),
                dark,
            )],
            dark,
        );
    }
    let mut rows = Vec::new();
    for (id, label) in [("claude", "Claude Code"), ("codex", "Codex")] {
        let status = manager.agent.setups.iter().find(|setup| setup.id == id);
        let state =
            status.map_or(
                if !available { "Unavailable" } else { "…" },
                |setup| match setup.state.as_str() {
                    "configured" => "Configured",
                    "moved" => "Update Configuration",
                    "conflict" => "Different Configuration",
                    "missingCLI" => "CLI Not Found",
                    "failed" => "One-Click Setup",
                    _ => "One-Click Setup",
                },
            );
        let setup_id = id.to_owned();
        let action = button(
            ElementId::Name(format!("agent-configure-{id}").into()),
            manager.t(state),
            dark,
        )
        .on_click(cx.listener(move |manager, _, _, cx| {
            if !manager.writable || !manager.agent.helper_available {
                return;
            }
            let Some(status) = manager.agent.setups.iter().find(|item| item.id == setup_id) else {
                return;
            };
            if !matches!(status.state.as_str(), "moved" | "unconfigured" | "failed") {
                return;
            }
            let update = status.state == "moved";
            manager.agent.send(
                json!({"action":"configure", "id":setup_id, "value":update}),
                cx,
            );
        }));
        let copy_id = id.to_owned();
        let copy = button(
            ElementId::Name(format!("agent-copy-{id}").into()),
            manager.t("Copy"),
            dark,
        )
        .on_click(cx.listener(move |manager, _, _, cx| {
            if manager.agent.helper_available {
                manager
                    .agent
                    .send(json!({"action":"copy", "id":copy_id}), cx);
            }
        }));
        let can_configure = !manager.agent.setup_busy
            && status.is_some_and(|setup| {
                matches!(setup.state.as_str(), "moved" | "unconfigured" | "failed")
            });
        let action = if manager.agent.setup_busy {
            value_label(&manager.t("Working"), dark).into_any_element()
        } else if can_configure {
            action.into_any_element()
        } else {
            value_label(&manager.t(state), dark).into_any_element()
        };
        let mut controls = div().flex().gap(px(6.)).child(copy).child(action);
        if !manager.agent.setup_busy && status.is_some_and(|setup| setup.state == "configured") {
            let remove = button(
                ElementId::Name(format!("agent-remove-{id}").into()),
                manager.t("Remove"),
                dark,
            )
            .on_click(cx.listener(move |manager, _, _, cx| {
                manager.agent.send(json!({"action":"remove", "id":id}), cx);
            }));
            controls = controls.child(remove);
        }
        let notice = if status.is_some_and(|setup| setup.state == "failed") {
            Some(manager.t("Couldn’t Configure"))
        } else if status.is_some_and(|setup| setup.state == "conflict") {
            Some(manager.t("Review the existing wdrop entry in this client."))
        } else if status.is_some_and(|setup| setup.project) {
            Some(manager.t("A project-specific entry may take precedence."))
        } else if id == "claude" {
            Some(manager.t("All Projects for This User"))
        } else {
            None
        };
        rows.push(controls::icon_row(
            "terminal",
            label,
            notice.as_deref(),
            controls,
            dark,
        ));
    }
    let json_copy = button("agent-copy-json", manager.t("Copy"), dark).on_click(cx.listener(
        |manager, _, _, cx| {
            if manager.agent.helper_available {
                manager
                    .agent
                    .send(json!({"action":"copy", "id":"json"}), cx);
            }
        },
    ));
    rows.push(controls::icon_row(
        "curlybraces",
        &manager.t("Generic MCP Configuration"),
        None,
        json_copy,
        dark,
    ));
    let desktop = button("agent-installer", manager.t("Save Installer"), dark).on_click(
        cx.listener(|manager, _, _, cx| {
            if manager.agent.helper_available {
                manager.agent.send(json!({"action":"installer"}), cx);
            }
        }),
    );
    rows.push(controls::icon_row(
        "macwindow",
        "Claude Desktop",
        Some(&manager.t("Connect Claude Desktop to wdrop over a local MCP connection.")),
        desktop,
        dark,
    ));
    let previous = Platform::preference_string(bridge::LAST_COPY, "");
    if available && !previous.is_empty() && previous != manager.agent.status.helper {
        rows.push(row(
            &manager.t("Update Configuration"),
            Some(if manager.chinese {
                "wdrop 的路径已变更，请重新复制配置或保存安装包。"
            } else {
                "wdrop moved. Copy the configuration or save the installer again."
            }),
            value_label("", dark),
            dark,
        ));
    }
    if let Some(notice) = &manager.agent.notice {
        rows.push(row(&manager.t(notice), None, value_label("", dark), dark));
    }
    section(&manager.t("Connect via MCP"), rows, dark)
}

fn clients(
    manager: &ManagementWindow,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let mut rows = Vec::new();
    if manager.agent.clients.is_empty() && manager.agent.sessions.is_empty() {
        rows.push(row(
            &manager.t("No Agents Yet"),
            None,
            value_label("", dark),
            dark,
        ));
    }
    for client in &manager.agent.clients {
        let key = client.client_key.clone();
        let allowed = client.decision.as_deref() == Some("allowed");
        let label = match client.decision.as_deref() {
            Some("allowed") => "Allowed",
            Some("denied") => "Denied",
            _ => "Needs Approval",
        };
        let action_key = key.clone();
        let action_label = if allowed {
            "Revoke Access"
        } else if client.decision.as_deref() == Some("denied") {
            "Restore Access"
        } else {
            "Allow"
        };
        let action = button(
            ElementId::Name(format!("agent-decision-{}", rows.len()).into()),
            manager.t(action_label),
            dark,
        )
        .on_click(cx.listener(move |manager, _, _, cx| {
            manager.agent.send(
                json!({"action":"decision", "id":action_key, "value":!allowed}),
                cx,
            );
        }));
        let age = relative(client.last_call_at, manager.chinese);
        let identity = client
            .signing_identifier
            .as_deref()
            .or(client.executable_path.as_deref())
            .unwrap_or(&client.client_key);
        let detail = format!("{identity} · {age}");
        rows.push(row(
            &client.display_name,
            Some(&detail),
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(controls::status_badge(
                    manager.t(label),
                    decision_icon(label),
                    decision_color(label),
                    dark,
                ))
                .child(action),
            dark,
        ));
        if allowed {
            let open = manager.agent.expanded.contains(&key);
            let disclosure_key = key.clone();
            let disclosure = controls::disclosure_row(
                ElementId::Name(format!("agent-scope-{key}").into()),
                manager
                    .t("Permissions for %@")
                    .replace("%@", &client.display_name),
                open,
                dark,
            )
            .on_click(cx.listener(move |manager, _, _, cx| {
                if !manager.agent.expanded.insert(disclosure_key.clone()) {
                    manager.agent.expanded.remove(&disclosure_key);
                }
                cx.notify();
            }));
            rows.push(disclosure.into_any_element());
            if open {
                for (zone, title, globally_allowed) in [
                    ("shelf", "Shelf", manager.agent.reads_shelf),
                    ("library", "Library", manager.agent.reads_library),
                    (
                        "clipboard",
                        "Clipboard History",
                        manager.agent.reads_clipboard,
                    ),
                ] {
                    let default = zone_scope(client.access.as_ref(), zone);
                    let value = globally_allowed && default;
                    let target = key.clone();
                    let action = switch(
                        ElementId::Name(format!("client-{}-{zone}", rows.len()).into()),
                        value,
                    )
                    .opacity(if globally_allowed { 1. } else { 0.45 })
                    .on_click(cx.listener(move |manager, _, _, cx| {
                        if globally_allowed && manager.writable {
                            manager.agent.send(
                                json!({"action":"scope","id":target,"scope":zone,"value":!value}),
                                cx,
                            );
                        }
                    }));
                    rows.push(row(&manager.t(title), None, action, dark));
                }
                let target = key.clone();
                let value = manager.agent.may_write
                    && client.access.as_ref().is_none_or(|scope| scope.may_write);
                let action = switch(
                    ElementId::Name(format!("client-{}-write", rows.len()).into()),
                    value,
                )
                .opacity(if manager.agent.may_write { 1. } else { 0.45 })
                .on_click(cx.listener(move |manager, _, _, cx| {
                    if manager.agent.may_write && manager.writable {
                        manager.agent.send(
                            json!({"action":"scope","id":target,"scope":"write","value":!value}),
                            cx,
                        );
                    }
                }));
                rows.push(row(&manager.t("Write Access"), None, action, dark));
            }
        }
    }
    for session in &manager.agent.sessions {
        let session_id = session.id.clone();
        let revoke = button(
            ElementId::Name(format!("agent-session-{}", session.pid).into()),
            manager.t("Revoke Access"),
            dark,
        )
        .on_click(cx.listener(move |manager, _, _, cx| {
            manager
                .agent
                .send(json!({"action":"revoke","id":session_id}), cx)
        }));
        rows.push(row(
            &session.name,
            Some(
                &manager
                    .t("Current Session · PID %lld")
                    .replace("%lld", &session.pid.to_string()),
            ),
            revoke,
            dark,
        ));
    }
    section(&manager.t("Agents"), rows, dark)
}

fn activities(
    manager: &ManagementWindow,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let mut rows = Vec::new();
    if manager.agent.activity.is_empty() {
        rows.push(row(
            &manager.t("No Activity Yet"),
            None,
            value_label("", dark),
            dark,
        ));
    }
    for activity in &manager.agent.activity {
        let name = if activity.name.is_empty() {
            manager
                .agent
                .clients
                .iter()
                .find(|client| client.client_key == activity.key)
                .map_or("", |client| client.display_name.as_str())
        } else {
            &activity.name
        };
        let title = tool_title(&activity.tool);
        let detail = format!("{}  {}", name, relative(activity.time, manager.chinese));
        let outcome = activity_label(&activity.outcome);
        rows.push(row(
            &manager.t(title),
            Some(&detail),
            controls::status_badge(
                manager.t(outcome),
                activity_icon(outcome),
                activity_color(outcome),
                dark,
            ),
            dark,
        ));
        for (index, item) in activity.items.iter().enumerate() {
            let target = item.id.clone();
            if let Some(status) = &item.status {
                rows.push(row("", None, value_label(&manager.t(status), dark), dark));
            } else if let Some(title) = &item.title {
                let view = button(
                    ElementId::Name(format!("agent-activity-item-{}-{index}", activity.id).into()),
                    if title.is_empty() {
                        manager.t("View Item")
                    } else {
                        title.clone()
                    },
                    dark,
                )
                .on_click(cx.listener(move |manager, _, _, cx| {
                    manager.agent.send(json!({"action":"view","id":target}), cx)
                }));
                rows.push(row("", None, view, dark));
            }
        }
    }
    if let Some(preview) = &manager.agent.preview {
        rows.push(row(
            &preview.title,
            Some(&preview.source),
            button("agent-close-preview", manager.t("Close"), dark).on_click(cx.listener(
                |manager, _, _, cx| {
                    manager.agent.send(json!({"action":"closePreview"}), cx);
                },
            )),
            dark,
        ));
        rows.push(
            div()
                .id(ElementId::Name(
                    format!("agent-preview-{}", preview.id).into(),
                ))
                .max_h(px(180.))
                .overflow_y_scroll()
                .text_size(px(11.))
                .child(preview.text.clone())
                .into_any_element(),
        );
    }
    let clear = button("agent-clear-activity", manager.t("Clear Activity"), dark).on_click(
        cx.listener(|manager, _, _, cx| {
            manager.agent.send(json!({"action":"clear"}), cx);
        }),
    );
    if !manager.agent.activity.is_empty() {
        rows.push(row("", None, clear, dark));
    }
    section(&manager.t("Recent Agent Activity"), rows, dark)
}

fn disclosure(
    manager: &ManagementWindow,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> AnyElement {
    let accept = button("agent-disclosure-enable", manager.t("Enable"), dark).on_click(
        cx.listener(|manager, _, _, cx| {
            manager.agent.disclosure = false;
            if !manager.writable || !manager.agent.helper_available {
                cx.notify();
                return;
            }
            Platform::set_preference_bool(EXPLAINED, true);
            manager.agent.explained = true;
            manager.agent.set_bool(ENABLED, true, cx);
        }),
    );
    let cancel = button("agent-disclosure-cancel", manager.t("Cancel"), dark).on_click(
        cx.listener(|manager, _, _, cx| {
            manager.agent.disclosure = false;
            cx.notify();
        }),
    );
    section(&manager.t("Allow Agent Access?"), vec![
        row(&manager.t("wdrop shares data over a local connection. Agents may send what they read to their model services. By default they can read the Shelf and Library. Sensitive items stay private."),
            None, div().flex().gap(px(7.)).child(cancel).child(accept), dark),
    ], dark)
}

fn value_label(value: &str, dark: bool) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(if dark {
            gpui::rgb(0xa9a9ae)
        } else {
            gpui::rgb(0x68686e)
        })
        .child(value.to_owned())
}

fn zone_scope(scope: Option<&Scope>, zone: &str) -> bool {
    scope.is_none_or(|scope| scope.read_zones.iter().any(|item| item == zone))
}

fn relative(timestamp: f64, chinese: bool) -> String {
    Platform::relative_time(timestamp, chrono::Utc::now().timestamp() as f64, chinese)
}

fn tool_title(tool: &str) -> &'static str {
    match tool {
        "search_items" => "Search Items",
        "get_item" => "Read Item",
        "export_item_file" => "Export File",
        "list_collections" => "List Collections",
        "add_to_shelf" => "Add to Shelf",
        "pin_to_library" => "Pin to Library",
        "add_to_collection" => "Add to Collection",
        "set_category" => "Set Category",
        _ => "Agent Tool",
    }
}

fn activity_label(outcome: &str) -> &'static str {
    match outcome {
        "ok" => "Completed",
        "approval_required" => "Needs Approval",
        "access_denied" | "write_not_allowed" | "zone_not_allowed" => "Denied",
        "not_found" | "file_unavailable" => "Unavailable",
        "rate_limited" => "Rate Limited",
        "needs_user" => "Needs Your Input",
        _ => "Failed",
    }
}

fn decision_icon(label: &str) -> &'static str {
    match label {
        "Allowed" => "checkmark.circle.fill",
        "Denied" => "xmark.circle.fill",
        _ => "exclamationmark.circle.fill",
    }
}

fn decision_color(label: &str) -> gpui::Rgba {
    match label {
        "Allowed" => gpui::rgb(0x34c759),
        "Denied" => gpui::rgb(0xff3b30),
        _ => gpui::rgb(0xff9f0a),
    }
}

fn activity_icon(outcome: &str) -> &'static str {
    match outcome {
        "Completed" => "checkmark.circle.fill",
        "Needs Approval" | "Rate Limited" | "Needs Your Input" => "clock.fill",
        "Denied" => "xmark.circle.fill",
        "Unavailable" => "questionmark.circle.fill",
        _ => "exclamationmark.triangle.fill",
    }
}

fn activity_color(outcome: &str) -> gpui::Rgba {
    match outcome {
        "Completed" => gpui::rgb(0x34c759),
        "Denied" | "Failed" => gpui::rgb(0xff3b30),
        "Unavailable" => gpui::rgb(0x8e8e93),
        _ => gpui::rgb(0xff9f0a),
    }
}

#[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
#[gpui::test]
fn status_menu_requires_consent_and_turns_off_agent_access(cx: &mut gpui::TestAppContext) {
    Platform::isolate_smoke_preferences();
    Platform::set_preference_bool(ENABLED, true);
    Platform::set_preference_bool(EXPLAINED, false);
    let mut state = Status {
        enabled: true,
        ..Default::default()
    };
    assert_eq!(menu_status(&state, false), None);
    Platform::set_preference_bool(EXPLAINED, true);
    assert_eq!(
        menu_status(&state, false).as_deref(),
        Some("Waiting for an Agent")
    );
    state.connections = 2;
    assert_eq!(menu_status(&state, true).as_deref(), Some("已连接 2 个"));
    state.failed = true;
    assert_eq!(
        menu_status(&state, false).as_deref(),
        Some("Couldn’t Start Agent Access")
    );
    cx.update(|app| {
        app.set_global(Bridge::default());
        super::disable_agent_access(app);
    });
    assert_eq!(menu_status(&state, false), None);
    assert!(!Platform::preference_bool(ENABLED, true));
    assert!(Platform::preference_bool(EXPLAINED, false));
    Platform::remove_preference(ENABLED);
    Platform::remove_preference(EXPLAINED);
}
