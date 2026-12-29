use super::*;
use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, FontWeight, MouseButton, MouseDownEvent, Window, WindowAppearance, WindowBounds,
    WindowOptions, div, rgb, rgba, size,
};
use motion::Feedback;
use std::{collections::HashSet, path::Path};
use wdrop_persistence::{
    DatabaseWriter, ItemQuery, ManagementAction, QueryScope, QuerySort, QuerySortField,
    StorageUsage,
};
use wdrop_platform::MenuEntry;

mod agent;
pub(super) use agent::disable_agent_access;
mod browser;
mod commands;
pub(super) use commands::folder_color;
mod controls;
mod intelligence;
pub(crate) use intelligence::{
    SelectionPlan, add_category_matches, category_name, classification_epoch,
    is_enabled as classification_enabled, recategorize_selection, recognition_unavailable,
    retry_recognition, selectable_categories,
};
mod navigation;
mod onboarding;
mod preview;
#[cfg(all(feature = "native-smoke", target_os = "macos", not(test)))]
pub(super) use preview::smoke_image_preview;
#[cfg(not(target_os = "macos"))]
pub(super) use preview::{PreviewData, close_preview_window, present_preview_window};
pub(super) use preview::{preview_window_active, preview_window_open};
mod settings;
#[cfg(all(feature = "native-smoke", target_os = "macos"))]
pub(super) mod smoke;
mod transfer;

const PAGE_SIZE: u32 = 1_000;
const SETTINGS_GROUPS: [(&str, &[SettingsPage]); 4] = [
    (
        "settings.group.application",
        &[SettingsPage::General, SettingsPage::Sheet],
    ),
    (
        "settings.group.content",
        &[
            SettingsPage::Clipboard,
            SettingsPage::ShelfAndLibrary,
            SettingsPage::Storage,
        ],
    ),
    ("settings.group.privacy", &[SettingsPage::Privacy]),
    (
        "settings.group.ai",
        &[
            SettingsPage::Classification,
            SettingsPage::Categories,
            SettingsPage::Models,
            SettingsPage::AgentAccess,
        ],
    ),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Area {
    Manage,
    Settings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Layout {
    Grid,
    List,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Section {
    Library,
    Collection(uuid::Uuid),
    Category(String),
    RecentlyDeleted,
    Clipboard,
    Settings(SettingsPage),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Destination {
    LastViewed,
    Manage,
    Settings,
    General,
    Storage,
}

#[derive(Clone, Copy)]
pub(super) enum StorageAction {
    ClearCache,
    RemoveIdleShelf,
    EmptyRecentlyDeleted,
}

enum ConfirmationAction {
    ChangeStore(wdrop_persistence::location::Change),
    ClearClipboardHistory(Option<DateTime<Utc>>),
    EmptyRecentlyDeleted,
    DeleteItems(Vec<(i64, uuid::Uuid)>),
    DeleteCollection(uuid::Uuid),
    ReplaceManualCategories(SelectionPlan),
    DeleteCategory(String),
    ClassificationPlan(intelligence::Plan),
    ClearAutomaticCategories,
}

type PromptCallback =
    Box<dyn FnOnce(&mut ManagementWindow, String, Option<String>, &mut Context<ManagementWindow>)>;

struct TextPromptModal {
    title: String,
    subtitle: String,
    confirm_title: String,
    primary_input: text_prompt::State,
    focus_primary: bool,
    allow_read_only: bool,
    secondary: Option<(String, String, Entity<TextInput>)>,
    on_submit: PromptCallback,
}

struct Confirmation {
    title: String,
    message: String,
    confirm_title: String,
    action: ConfirmationAction,
}

#[derive(Default)]
struct SidebarCounts {
    library: u64,
    recently_deleted: u64,
    clipboard: u64,
}

struct Snapshot {
    facets: ItemFacets,
    colors: HashMap<uuid::Uuid, String>,
    header_colors: HashMap<i64, gpui::Rgba>,
    rows: Vec<ItemSummary>,
    total: u64,
    collections: Vec<CollectionSummary>,
    categories: Vec<(String, u64)>,
    counts: SidebarCounts,
}

pub(super) struct ManagementWindow {
    database: PathBuf,
    writable: bool,
    pub(super) chinese: bool,
    focus: FocusHandle,
    search_input: Entity<TextInput>,
    area: Area,
    section: Section,
    last_manage_section: Section,
    last_settings_page: SettingsPage,
    query: String,
    rows: Vec<ItemSummary>,
    total: u64,
    collections: Vec<CollectionSummary>,
    categories: Vec<(String, u64)>,
    counts: SidebarCounts,
    selected: HashSet<i64>,
    layout: Layout,
    sort: QuerySort,
    limit: u32,
    loading: bool,
    error: Option<String>,
    generation: u64,
    row_task: Option<Task<()>>,
    scroll: ScrollHandle,
    shows_inspector: bool,
    intelligence: intelligence::Intelligence,
    agent: agent::Agent,
    storage_usage: Option<StorageUsage>,
    storage_error: Option<String>,
    storage_task: Option<Task<()>>,
    storage_busy: bool,
    pub(super) transfer: transfer::Transfer,
    confirmation: Option<Confirmation>,
    text_prompt: Option<TextPromptModal>,
    shortcut_recording: Option<usize>,
    shortcuts: [String; 3],
    pub(super) failed_login_change: Option<bool>,
    anchor: Option<i64>,
    sidebar_focus: FocusHandle,
    browser: browser::Browser,
    displayed: Option<(Browse, QuerySort)>,
    browse: Browse,
    facets: ItemFacets,
    filter_date: DateTime<chrono::Local>,
    collection_colors: HashMap<uuid::Uuid, String>,
    header_colors: HashMap<i64, gpui::Rgba>,
    categories_expanded: bool,
    observation: Option<Task<()>>,
    mutation_busy: bool,
    notice: Option<String>,
    notice_task: Option<Task<()>>,
    export_task: Option<Task<()>>,
    preview_generation: u64,
    scroll_top: bool,
    shortcut_feedback: Option<String>,
}

impl ManagementWindow {
    fn new(
        database: PathBuf,
        writable: bool,
        chinese: bool,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let search_input = cx.new(|cx| TextInput::new(cx, localized("Search", chinese, false)));
        cx.subscribe(
            &search_input,
            |this: &mut Self, _, event: &TextChanged, cx| {
                if this.query != event.text {
                    this.query.clone_from(&event.text);
                    this.limit = PAGE_SIZE;
                    this.scroll_top = true;
                    this.refresh(cx);
                }
            },
        )
        .detach();

        let mut manager = Self {
            database,
            writable,
            chinese,
            focus,
            search_input,
            area: Area::Manage,
            section: Section::Library,
            last_manage_section: Section::Library,
            last_settings_page: SettingsPage::General,
            query: String::new(),
            rows: Vec::new(),
            total: 0,
            collections: Vec::new(),
            categories: Vec::new(),
            counts: SidebarCounts::default(),
            selected: HashSet::new(),
            layout: Layout::load(false),
            sort: QuerySort {
                field: QuerySortField::Date,
                ascending: false,
            },
            limit: PAGE_SIZE,
            loading: true,
            error: None,
            generation: 0,
            row_task: None,
            scroll: ScrollHandle::new(),
            shows_inspector: Platform::preference_bool("management.showsInspector", false),
            intelligence: intelligence::Intelligence::default(),
            agent: agent::Agent::default(),
            storage_usage: None,
            storage_error: None,
            storage_task: None,
            storage_busy: false,
            transfer: transfer::Transfer::default(),
            confirmation: None,
            text_prompt: None,
            shortcut_recording: None,
            shortcuts: Self::shortcut_labels(cx),
            failed_login_change: None,
            anchor: None,
            sidebar_focus: cx.focus_handle(),
            browser: browser::Browser::default(),
            displayed: None,
            browse: Browse::new(Scope::Library),
            facets: ItemFacets::default(),
            filter_date: chrono::Local::now(),
            collection_colors: HashMap::new(),
            header_colors: HashMap::new(),
            categories_expanded: Platform::preference_bool("management.categoriesExpanded", true),
            observation: None,
            mutation_busy: false,
            notice: None,
            notice_task: None,
            export_task: None,
            preview_generation: 0,
            scroll_top: true,
            shortcut_feedback: None,
        };
        if let Some(previous) = cx
            .try_global::<LastLocation>()
            .filter(|last| last.database == manager.database)
            .cloned()
        {
            manager.last_manage_section = previous.content;
            manager.last_settings_page = previous.settings;
            manager.section = manager.last_manage_section.clone();
            manager.layout = Layout::load(manager.section == Section::Clipboard);
            manager.browse = previous.browse;
            manager.sort = previous.sort;
            manager.filter_date = previous.filter_date;
            manager.query = previous.query;
            manager
                .search_input
                .update(cx, |input, cx| input.set_text(&manager.query, cx));
            manager.limit = previous.limit;
            if previous.area == Area::Settings && destination == Destination::LastViewed {
                manager.set_area(Area::Settings, cx);
            }
        }
        manager.open_destination(destination, cx);
        manager.refresh(cx);
        manager.observe_changes(cx);
        if writable && cx.has_global::<crate::lan::Lan>() {
            cx.observe_global::<crate::lan::Lan>(|manager, cx| {
                if manager.section == Section::Settings(SettingsPage::Clipboard) {
                    cx.notify();
                }
            })
            .detach();
        }
        window.focus(&manager.focus);
        cx.observe_window_activation(window, |manager, window, cx| {
            if !window.is_window_active() {
                manager.shortcut_recording = None;
                manager.dismiss_model_picker(window, cx);
            } else {
                manager.shortcuts = Self::shortcut_labels(cx);
                if manager.failed_login_change.is_some_and(|requested| {
                    Platform::login_item_status().is_registered() == requested
                }) {
                    manager.failed_login_change = None;
                }
            }
            cx.notify();
        })
        .detach();
        if let Some(handle) = cx.try_global::<Runtime>().map(|runtime| runtime.0)
            && let Ok(sheet) = handle.update(cx, |_, _, cx| cx.entity())
        {
            cx.observe(&sheet, |m, _, cx| {
                if m.section == Section::Settings(SettingsPage::Clipboard) {
                    cx.notify();
                }
            })
            .detach();
        }
        cx.on_release(|m, cx| {
            m.commit_model_drafts(cx);
            cx.set_global(LastLocation {
                database: m.database.clone(),
                area: m.area,
                content: m.last_manage_section.clone(),
                settings: m.last_settings_page,
                query: m.query.clone(),
                browse: m.browse.clone(),
                sort: m.sort,
                limit: m.limit,
                filter_date: m.filter_date,
            });
        })
        .detach();
        manager
    }
}

#[derive(Clone)]
struct LastLocation {
    database: PathBuf,
    area: Area,
    content: Section,
    settings: SettingsPage,
    browse: Browse,
    query: String,
    sort: QuerySort,
    limit: u32,
    filter_date: DateTime<chrono::Local>,
}
impl Global for LastLocation {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SettingsPage {
    General,
    Sheet,
    Clipboard,
    ShelfAndLibrary,
    Storage,
    Privacy,
    Classification,
    Categories,
    Models,
    AgentAccess,
}

impl SettingsPage {
    pub(super) fn title(self, chinese: bool) -> String {
        let key = match self {
            Self::General => "General",
            Self::Sheet => "Sheet",
            Self::Clipboard => "Clipboard",
            Self::ShelfAndLibrary => "Shelf & Library",
            Self::Storage => "sidebar.storage",
            Self::Privacy => "Privacy & Permissions",
            Self::Classification => "Smart Categories",
            Self::Categories => "settings.page.categories",
            Self::Models => "Models",
            Self::AgentAccess => "Agent Access",
        };
        localized(key, chinese, false).to_owned()
    }

    pub(super) fn summary(self, chinese: bool) -> String {
        let key = match self {
            Self::General if !CAPABILITIES.updates.available() => {
                if chinese {
                    "启动设置和应用信息。"
                } else {
                    "Startup and application information."
                }
            }
            Self::Sheet if !CAPABILITIES.global_shortcuts.available() => {
                if chinese {
                    "底部栏的打开方式和外观。"
                } else {
                    "How the Sheet opens and looks."
                }
            }
            Self::Privacy if !CAPABILITIES.permission_guide.available() => {
                if chinese {
                    "敏感内容和网络访问。"
                } else {
                    "Sensitive content and network access."
                }
            }
            Self::General => "Startup, the menu bar icon and updates.",
            Self::Sheet => "Shortcuts, how the Sheet opens and when it closes.",
            Self::Clipboard => "What gets recorded and how long it's kept.",
            Self::ShelfAndLibrary => "Cleanup rules for the Shelf and how the Library keeps items.",
            Self::Storage => platform::storage_summary(chinese),
            Self::Privacy => {
                "Permissions, sensitive content and when wdrop connects to the internet."
            }
            Self::Classification => "Let a decision model sort new items into categories.",
            Self::Categories => "The categories items can be sorted into.",
            Self::Models => "The services behind Smart Categories and Suggest Categories.",
            Self::AgentAccess if !CAPABILITIES.agent_access.available() => {
                if chinese {
                    "当前平台未提供 Agent 接入。"
                } else {
                    "Agent access is unavailable on this platform."
                }
            }
            Self::AgentAccess if !cfg!(target_os = "macos") => {
                if chinese {
                    "允许此设备上的 AI Agent 通过 MCP 读取和整理你的条目。"
                } else {
                    "Let AI agents on this computer read and organize your items over MCP."
                }
            }
            Self::AgentAccess => "Let AI agents on this Mac read and organize your items over MCP.",
        };
        localized(key, chinese, false).to_owned()
    }

    fn icon(self) -> &'static str {
        match self {
            Self::General => "gearshape",
            Self::Sheet => "menubar.dock.rectangle",
            Self::Clipboard => "doc.on.clipboard",
            Self::ShelfAndLibrary => "tray.full",
            Self::Storage => "internaldrive",
            Self::Privacy => "hand.raised",
            Self::Classification => "sparkles",
            Self::Categories => "list.bullet.rectangle",
            Self::Models => "cpu",
            Self::AgentAccess => "app.connected.to.app.below.fill",
        }
    }
}

impl Layout {
    fn key(clipboard: bool) -> &'static str {
        if clipboard {
            "management.clipboardLayout"
        } else {
            "management.libraryLayout"
        }
    }

    fn load(clipboard: bool) -> Self {
        match Platform::preference_string(Self::key(clipboard), "").as_str() {
            "grid" => Self::Grid,
            "list" => Self::List,
            _ if clipboard => Self::List,
            _ => Self::Grid,
        }
    }
}

impl ManagementWindow {
    fn open_destination(&mut self, destination: Destination, cx: &mut Context<Self>) {
        match destination {
            Destination::LastViewed => {}
            Destination::Manage => self.set_section(self.last_manage_section.clone(), cx),
            Destination::Settings => self.settings_page(self.last_settings_page, cx),
            Destination::General => self.settings_page(SettingsPage::General, cx),
            Destination::Storage => self.settings_page(SettingsPage::Storage, cx),
        }
    }

    fn set_area(&mut self, area: Area, cx: &mut Context<Self>) {
        self.open_destination(
            match area {
                Area::Manage => Destination::Manage,
                Area::Settings => Destination::Settings,
            },
            cx,
        );
    }

    fn set_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section == section || self.confirmation.is_some() || self.text_prompt.is_some() {
            return;
        }
        self.shortcut_recording = None;
        self.shortcut_feedback = None;
        self.notice = None;
        self.commit_model_drafts(cx);
        let previous_area = self.area;
        if matches!(self.section, Section::Settings(SettingsPage::Categories)) {
            self.intelligence.leave_categories();
        }
        self.section = section.clone();
        if let Section::Settings(page) = section {
            self.area = Area::Settings;
            self.last_settings_page = page;
            match page {
                SettingsPage::Classification | SettingsPage::Categories | SettingsPage::Models => {
                    self.load_intelligence(cx);
                }
                SettingsPage::AgentAccess => self.agent.refresh(&self.database, self.writable, cx),
                SettingsPage::Storage | SettingsPage::Clipboard => self.refresh_storage(cx),
                SettingsPage::Sheet => self.shortcuts = Self::shortcut_labels(cx),
                _ => {}
            }
        } else {
            self.area = Area::Manage;
            if section != self.last_manage_section {
                self.layout = Layout::load(section == Section::Clipboard);
                self.browse = Browse::new(match &section {
                    Section::Clipboard => Scope::Clipboard,
                    Section::Collection(id) => Scope::Collection(*id),
                    Section::RecentlyDeleted => Scope::RecentlyDeleted,
                    _ => Scope::Library,
                });
                self.last_manage_section = section;
                self.selected.clear();
                self.anchor = None;
                self.rows.clear();
                self.total = 0;
                self.query.clear();
                self.search_input
                    .update(cx, |input, cx| input.set_text("", cx));
                self.limit = PAGE_SIZE;
                self.scroll_top = true;
            }
            self.refresh(cx);
        }
        if previous_area != self.area {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.reveal_sidebar();
        cx.notify();
    }

    pub(super) fn settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.set_section(Section::Settings(page), cx);
    }

    pub(crate) fn t(&self, key: &str) -> String {
        localized(key, self.chinese, false).to_owned()
    }

    fn current_query(&self) -> ItemQuery {
        let mut query = self.browse.query(&self.query, self.filter_date);
        query.limit = self.limit;
        query.sort = Some(self.sort);
        if let Section::Category(key) = &self.last_manage_section {
            query.filter.category = Some(key.clone());
        }
        intelligence::add_category_matches(&mut query);
        query
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let database = self.database.clone();
        let query = self.current_query();
        self.loading = true;
        self.error = None;
        self.row_task = Some(cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move { read_snapshot(&database, &query) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(snapshot) => {
                        this.collections = snapshot.collections;
                        this.collection_colors = snapshot.colors;
                        this.header_colors = snapshot.header_colors;
                        this.facets = snapshot.facets;
                        this.categories = snapshot.categories;
                        this.counts = snapshot.counts;
                        if let Section::Collection(id) = this.last_manage_section
                            && !this.collections.iter().any(|c| c.id == id)
                        {
                            if this.area == Area::Manage {
                                this.set_section(Section::Library, cx);
                                return;
                            }
                            this.last_manage_section = Section::Library;
                            this.browse = Browse::new(Scope::Library);
                            this.query.clear();
                            this.search_input
                                .update(cx, |input, cx| input.set_text("", cx));
                            this.limit = PAGE_SIZE;
                        }
                        let old: HashSet<_> = this
                            .rows
                            .iter()
                            .filter(|row| this.selected.contains(&row.row_id))
                            .map(|row| (row.row_id, row.id))
                            .collect();
                        this.rows = snapshot.rows;
                        this.displayed = Some((this.browse.clone(), this.sort));
                        this.total = snapshot.total;
                        this.selected = this
                            .rows
                            .iter()
                            .filter(|row| old.contains(&(row.row_id, row.id)))
                            .map(|row| row.row_id)
                            .collect();
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        this.selected.clear();
                        this.rows.clear();
                        this.total = 0;
                    }
                }
                let scroll_top = std::mem::take(&mut this.scroll_top);
                this.reset_browser(scroll_top, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn observe_changes(&mut self, cx: &mut Context<Self>) {
        let path = self.database.clone();
        self.observation = Some(loading::observe_changes(path, cx, |this, cx| {
            this.refresh(cx);
            if matches!(
                this.section,
                Section::Settings(SettingsPage::Storage | SettingsPage::Clipboard)
            ) {
                this.refresh_storage(cx);
            }
        }));
    }

    fn select(&mut self, row_id: i64, command: bool, shift: bool, cx: &mut Context<Self>) {
        if command {
            if !self.selected.insert(row_id) {
                self.selected.remove(&row_id);
            }
            self.anchor = Some(row_id);
        } else if shift
            && let Some(anchor) = self.anchor
            && let Some(a) = self.rows.iter().position(|row| row.row_id == anchor)
            && let Some(b) = self.rows.iter().position(|row| row.row_id == row_id)
        {
            self.selected
                .extend(self.rows[a.min(b)..=a.max(b)].iter().map(|row| row.row_id));
        } else {
            self.selected = HashSet::from([row_id]);
            self.anchor = Some(row_id);
        }
        cx.notify();
    }

    fn show_more(&mut self, cx: &mut Context<Self>) {
        self.limit = self.limit.saturating_add(PAGE_SIZE);
        self.refresh(cx);
    }

    fn sort_by(&mut self, field: QuerySortField, cx: &mut Context<Self>) {
        let ascending = if self.sort.field == field {
            !self.sort.ascending
        } else {
            field != QuerySortField::Date
        };
        self.sort = QuerySort { field, ascending };
        self.restart_query(cx);
    }

    fn restart_query(&mut self, cx: &mut Context<Self>) {
        self.limit = PAGE_SIZE;
        self.scroll_top = true;
        self.refresh(cx);
    }
}

fn read_snapshot(
    database: &Path,
    query: &ItemQuery,
) -> Result<Snapshot, wdrop_persistence::PersistenceError> {
    let reader = loading::reader(database)?;
    let page = reader.query_items(query)?;
    let library = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 0);
    let counts = SidebarCounts {
        library: reader.query_items(&library)?.total_count,
        recently_deleted: reader
            .query_items(&ItemQuery::new(QueryScope::RecentlyDeleted, "", 0))?
            .total_count,
        clipboard: reader
            .query_items(&ItemQuery::new(QueryScope::Zone(Zone::Clipboard), "", 0))?
            .total_count,
    };
    let colors = reader.collection_colors()?;
    let header_colors = loading::header_colors(&reader, &query.scope, &page.rows, &colors)?;
    Ok(Snapshot {
        rows: page.rows,
        total: page.total_count,
        collections: reader.collections()?,
        colors,
        header_colors,
        categories: reader.facets(&library)?.categories,
        facets: reader.facets(query)?,
        counts,
    })
}

impl Render for ManagementWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(prompt) = &mut self.text_prompt
            && std::mem::take(&mut prompt.focus_primary)
        {
            window.focus(prompt.primary_input.input.read(cx).focus_handle());
        }
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let selection = motion::presence(
            window,
            cx,
            "bulk-actions",
            (!self.selected.is_empty()).then_some(self.selected.len()),
            motion::SELECTION,
        );
        let filter_bar = motion::presence(
            window,
            cx,
            "active-filters",
            self.browse.filtered().then(|| self.browse.clone()),
            motion::SNAPPY,
        );
        let page_progress =
            motion::changed(window, cx, "manager-section", self.section.clone(), false);
        let notice = motion::notice(window, cx, self.notice.as_deref());
        let content = match self.section {
            Section::Settings(page) => div()
                .size_full()
                .pt(px(36.))
                .bg(rgb(if dark { 0x1d1d1d } else { 0xf5f5f5 }))
                .child(super::management_settings::render(self, page, dark, cx))
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.toolbar(dark, window, cx))
                .when_some(filter_bar, |body, (filters, amount)| {
                    body.child(
                        div()
                            .relative()
                            .h(px(30. * amount))
                            .w_full()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .opacity(amount)
                            .child(self.active_filters(&filters, dark, cx))
                            .when(!self.browse.filtered(), |strip| {
                                strip.child(div().absolute().inset_0().occlude())
                            }),
                    )
                })
                .child(self.browser_content(dark, cx))
                .when_some(selection, |body, (count, amount)| {
                    body.child(
                        div()
                            .relative()
                            .h(px(50. * amount))
                            .flex_shrink_0()
                            .opacity(amount)
                            .child(
                                self.selection_bar(count, dark, cx)
                                    .relative()
                                    .top(px(motion::distance(12. * (1. - amount)))),
                            )
                            .when(self.selected.is_empty(), |slot| {
                                slot.child(div().absolute().inset_0().occlude())
                            }),
                    )
                })
                .child(self.status_bar(dark, cx))
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .text_size(px(13.))
            .text_color(primary_text_color(dark))
            .bg(rgb(if dark { 0x242426 } else { 0xffffff }))
            .child(self.sidebar(dark, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .opacity(page_progress)
                    .child(content),
            )
            .when_some(notice, |el, (notice, opacity)| {
                el.child(
                    div()
                        .opacity(opacity)
                        .absolute()
                        .bottom(px(42.))
                        .left(px(240.))
                        .right(px(10.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .max_w_full()
                                .rounded(px(12.))
                                .shadow_lg()
                                .px(px(15.))
                                .py(px(9.))
                                .bg(rgb(if dark { 0x414144 } else { 0xf0f0f2 }))
                                .child(notice),
                        ),
                )
            })
            .children(self.model_picker_overlay(dark, window, cx))
            .when(self.confirmation.is_some(), |root| {
                root.child(self.confirmation_overlay(dark, cx))
            })
            .when(self.text_prompt.is_some(), |root| {
                root.child(self.text_prompt_overlay(dark, window, cx))
            })
    }
}

pub(crate) fn focus_open_window(app: &mut App) -> bool {
    if onboarding::focus_if_open(app) {
        return true;
    }
    let Some(handle) = app
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<ManagementWindow>())
    else {
        return false;
    };
    let _ = handle.update(app, |manager, window, cx| {
        manager.refresh(cx);
        #[cfg(not(test))]
        Platform::present_manager(window);
        #[cfg(test)]
        window.activate_window();
    });
    true
}

pub(super) fn open_or_focus(
    database: PathBuf,
    writable: bool,
    chinese: bool,
    destination: Destination,
    app: &mut App,
) {
    if let Some(handle) = app
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<ManagementWindow>())
    {
        let _ = handle.update(app, |manager, window, cx| {
            manager.open_destination(destination, cx);
            manager.refresh(cx);
            Platform::present_manager(window);
        });
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(1_040.), px(680.)), app)),
        window_min_size: Some(size(px(760.), px(480.))),
        // AppKit may synchronously resign the Sheet during creation. Present only
        // after GPUI finishes the key event and the Sheet's queued dismissal.
        focus: false,
        show: false,
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("wdrop-dev".into()),
            appears_transparent: platform::TRANSPARENT_TITLEBAR,
            traffic_light_position: platform::TRANSPARENT_TITLEBAR.then(|| point(px(12.), px(13.))),
        }),
        ..Default::default()
    };
    match app.open_window(options, move |window, cx| {
        Platform::remember_management_frame(window);
        cx.new(|cx| {
            cx.on_release(|_, cx| {
                if !onboarding::is_open(cx) {
                    Platform::dismiss_manager()
                }
            })
            .detach();
            ManagementWindow::new(database, writable, chinese, destination, window, cx)
        })
    }) {
        Ok(handle) => {
            if let Err(error) = handle.update(app, |_, window, _| Platform::present_manager(window))
            {
                eprintln!("Could not present the management window: {error}");
            }
        }
        Err(error) => {
            eprintln!("Could not open the management window: {error}");
        }
    }
}

pub(crate) fn start_services(database: &Path, writable: bool, autostart: bool, cx: &mut App) {
    if writable {
        agent::start(database, cx);
        intelligence::service(database.to_owned(), cx);
        if !autostart && CAPABILITIES.permission_guide.available() {
            onboarding::start(Platform::accessibility_is_trusted(), cx);
        }
    }
}

impl SheetWindow {
    pub(super) fn open_manager(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide(window, cx);
        let database = self.database.clone();
        let writable = self.writable;
        let chinese = self.chinese;
        cx.spawn(async move |_, app| {
            let _ =
                app.update(move |app| open_or_focus(database, writable, chinese, destination, app));
        })
        .detach();
    }

    pub(super) fn more_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use wdrop_platform::StatusAction;
        let mut entries = vec![];
        if self.pending_save_failure() {
            entries.push(MenuEntry::Item(
                self.t("Retry Saving").into(),
                StatusAction::RetrySaving,
                false,
            ));
        }
        if self.writable && Platform::clipboard_preferences().records_clipboard {
            if self.manually_paused() {
                entries.push(MenuEntry::Item(
                    self.t("Resume Recording").into(),
                    StatusAction::Resume,
                    false,
                ));
            } else {
                for (label, seconds) in [
                    ("Pause for 5 Minutes", Some(300)),
                    ("Pause for 1 Hour", Some(3600)),
                    ("Pause Until Resumed", None),
                ] {
                    entries.push(MenuEntry::Item(
                        self.t(label).into(),
                        StatusAction::Pause(seconds.map(std::time::Duration::from_secs)),
                        false,
                    ));
                }
            }
            entries.push(MenuEntry::Separator);
        }
        entries.push(MenuEntry::Item(
            self.t("Manager & Settings").into(),
            StatusAction::OpenManagement,
            false,
        ));
        if self.writable && Platform::update_available() {
            entries.push(MenuEntry::Item(
                format!("{}  🔴", self.t("Install Update")),
                StatusAction::CheckForUpdates,
                false,
            ));
        }
        cx.spawn_in(window, async move |weak, cx| {
            if let Some(action) = Platform::popup(entries).await {
                let _ = weak.update_in(cx, |sheet, window, cx| match action {
                    StatusAction::OpenManagement => {
                        sheet.open_manager(Destination::LastViewed, window, cx)
                    }
                    StatusAction::CheckForUpdates => {
                        Platform::check_for_updates();
                    }
                    StatusAction::Pause(duration) => sheet.pause(duration, cx),
                    StatusAction::Resume => sheet.resume(cx),
                    StatusAction::RetrySaving => sheet.retry_pending_saves(),
                    _ => {}
                });
            }
        })
        .detach();
    }
}
