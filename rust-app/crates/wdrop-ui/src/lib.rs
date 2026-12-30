use gpui::prelude::*;
use gpui::{
    App, Application, Bounds, Context, Entity, FocusHandle, Global, KeyDownEvent, ScrollHandle,
    Task, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, point, px,
    size,
};
use std::collections::HashMap;
use std::path::PathBuf;
use wdrop_domain::{SearchHighlight, SheetCardSize, StorageMode, Zone};
use wdrop_persistence::{AppPaths, CollectionSummary, ItemFacets, ItemSummary};
use wdrop_platform::{
    CAPABILITIES, DropCollection, DropEvent, DropLayout, DropSelection, DropTarget, Hover,
    Platform, SendToRequest,
};

mod actions;
#[cfg_attr(target_os = "macos", path = "platform/macos/card_media/mod.rs")]
#[cfg_attr(not(target_os = "macos"), path = "platform/desktop/card_media.rs")]
mod card_media;
mod cards;
mod code_syntax;
mod drag;
mod drop_view;
mod lan;
mod loading;
mod management;
mod management_settings;
mod menus;
mod motion;
#[cfg(all(feature = "native-smoke", target_os = "macos"))]
pub mod native_smoke;
mod platform;
#[cfg_attr(target_os = "macos", path = "platform/macos/preview.rs")]
#[cfg_attr(not(target_os = "macos"), path = "platform/desktop/preview.rs")]
mod preview;
mod services;
mod sheet_motion;
mod sheet_state;
mod sheet_view;
mod storage;
mod symbol;
#[cfg(test)]
mod tests;
mod text_input;
mod text_prompt;
mod theme;
#[cfg(any(windows, target_os = "macos"))]
mod updates;

use menus::Popup;
use sheet_state::{Browse, CardLayout, Choice, Scope, Selection};
use text_input::{TextChanged, TextInput, TextNavigation};
use theme::*;
include!(concat!(env!("OUT_DIR"), "/strings.rs"));

struct Runtime(gpui::WindowHandle<SheetWindow>);
impl Global for Runtime {}

pub(crate) fn refresh_ocr_search_results(cx: &mut App) {
    let Some(handle) = cx.try_global::<Runtime>().map(|runtime| runtime.0.clone()) else {
        return;
    };
    if let Err(error) = handle.update(cx, |sheet, _, cx| {
        if !sheet.query.trim().is_empty() {
            sheet.refresh(true, cx);
        }
    }) {
        eprintln!("Failed to refresh OCR search results: {error}");
    }
}

#[derive(Clone, Debug)]
struct DropSession {
    hover: Hover,
    selection: DropSelection,
    collections: Vec<DropCollection>,
    shaken: bool,
}

fn prepare_store(
    explicit_root: Option<PathBuf>,
) -> Result<(AppPaths, Option<storage::ActiveStore>), wdrop_persistence::backup::TransferError> {
    if let Some(root) = explicit_root {
        return Ok((AppPaths { root }, None));
    }
    storage::open()
}

#[derive(Default)]
pub struct LaunchOptions {
    pub data_directory: Option<PathBuf>,
    pub autostart: bool,
    pub send_to: Option<SendToRequest>,
}

pub fn run(options: LaunchOptions) {
    #[cfg(windows)]
    let _instance = match wdrop_platform::acquire_instance() {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            eprintln!("无法检查 wdrop 是否已在运行：{error}");
            std::process::exit(1);
        }
    };
    let (paths, active) = match prepare_store(options.data_directory) {
        Ok(store) => store,
        Err(error) => {
            storage::recover(error);
            return;
        }
    };
    let writable = active.is_some();
    let app = Application::new();
    app.on_reopen(|cx| {
        if management::focus_open_window(cx) {
            return;
        }
        if let Some(panel) = cx
            .windows()
            .into_iter()
            .find_map(|handle| handle.downcast::<SheetWindow>())
        {
            let _ = panel.update(cx, |sheet, window, cx| {
                if !sheet.shown
                    && sheet
                        .status
                        .as_ref()
                        .is_some_and(|status| !status.is_visible())
                {
                    sheet.open_manager(management::Destination::General, window, cx);
                } else {
                    sheet.show(Platform::opening_sheet_tab(), window, cx);
                }
            });
        }
    });
    app.run(move |cx: &mut App| {
        let autostart = options.autostart || Platform::launched_at_login();
        let mut destination = match std::env::var("WDROP_OPEN_WINDOW").as_deref() {
            Ok("management") => Some(management::Destination::Manage),
            Ok("settings") => Some(management::Destination::Settings),
            _ => None,
        };
        if let Some(active) = active {
            if active.notice.is_some() {
                destination = Some(management::Destination::Storage);
            }
            cx.set_global(active);
        }
        let show_sheet_on_launch = std::env::var("WDROP_OPEN_WINDOW").as_deref() == Ok("sheet");
        Platform::install_application_icon();
        TextInput::bind_keys(cx);
        let panel = open_sheet(
            paths,
            Platform::opening_sheet_tab(),
            Platform::sheet_card_size(),
            Platform::prefers_simplified_chinese(),
            show_sheet_on_launch,
            cx,
        );
        match panel {
            Some(handle) => {
                services::start(handle, writable, autostart, options.send_to.clone(), cx);
                #[cfg(windows)]
                let _ = handle.update(cx, |sheet, _, cx| platform::show_startup_notice(sheet, cx));
                if let Some(destination) = destination {
                    let _ = handle.update(cx, |sheet, window, cx| {
                        sheet.open_manager(destination, window, cx)
                    });
                }
            }
            None => cx.quit(),
        }
    });
}

fn open_sheet(
    paths: AppPaths,
    tab: Zone,
    card_size: SheetCardSize,
    chinese: bool,
    initially_shown: bool,
    cx: &mut App,
) -> Option<gpui::WindowHandle<SheetWindow>> {
    let Some(screen) =
        Platform::sheet_display_bounds().or_else(|| cx.primary_display().map(|d| d.bounds()))
    else {
        eprintln!("No display is available for the Sheet");
        return None;
    };

    let height = px(CardLayout::from(card_size).window_height());
    let bounds = Bounds::new(
        point(screen.left(), screen.bottom() - height),
        size(screen.size.width, height),
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let handle = cx
        .open_window(options, move |window, cx| {
            cx.new(|cx| {
                let mut sheet = SheetWindow::build(
                    paths.database(),
                    tab,
                    card_size,
                    chinese,
                    initially_shown,
                    window,
                    cx,
                );
                sheet.native = true;
                if initially_shown {
                    sheet.begin_presentation(window, cx);
                }
                cx.observe_window_activation(window, |this, window, cx| {
                    #[cfg(target_os = "macos")]
                    if this.preview_is_visible() {
                        return;
                    }
                    if !window.is_window_active()
                        && this.shown
                        && !this.save_prompt_open
                        && !this.drag.active
                        && this.drop_session.is_none()
                        && this.dialog_task.is_none()
                        && !(CAPABILITIES.quick_preview
                            == wdrop_platform::CapabilitySupport::Fallback
                            && this.quick_look.is_some()
                            && management::preview_window_active(cx))
                    {
                        this.hide(window, cx);
                    }
                    if CAPABILITIES.quick_preview == wdrop_platform::CapabilitySupport::Fallback
                        && window.is_window_active()
                        && this.quick_look.is_some()
                        && !management::preview_window_open(cx)
                    {
                        this.quick_look = None;
                        cx.notify();
                    }
                })
                .detach();
                sheet
            })
        })
        .map_err(|error| eprintln!("Failed to open Sheet: {error}"))
        .ok()?;
    if initially_shown {
        let _ = handle.update(cx, |sheet, window, cx| sheet.present(window, true, cx));
    }
    Some(handle)
}

struct SheetWindow {
    database: PathBuf,
    native: bool,
    shown: bool,
    motion: sheet_motion::SheetMotion,
    chinese: bool,
    size: SheetCardSize,
    layout: CardLayout,
    focus_handle: FocusHandle,
    search_input: Entity<TextInput>,
    browse: Browse,
    popup: Option<Popup>,
    quick_look: Option<preview::QuickLook>,
    query: String,
    generation: u64,
    row_task: Option<Task<()>>,
    menu_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
    media_tasks: HashMap<i64, Task<()>>,
    stack_task: Option<Task<()>>,
    observation: Option<Task<()>>,
    rows: Vec<ItemSummary>,
    expanded: Option<(i64, Vec<ItemSummary>)>,
    highlight: Option<SearchHighlight>,
    #[cfg(test)]
    fixture_path: Option<PathBuf>,
    missing_files: std::collections::HashSet<uuid::Uuid>,
    previews: HashMap<i64, Option<String>>,
    facets: ItemFacets,
    collections: Vec<CollectionSummary>,
    header_colors: HashMap<i64, gpui::Rgba>,
    selection: Selection,
    hovered: Option<i64>,
    drag: drag::CardGesture,
    media: HashMap<i64, (ItemSummary, card_media::CardMedia)>,
    command_held: bool,
    scroll: ScrollHandle,
    loading: bool,
    error: Option<String>,
    status: Option<wdrop_platform::StatusItem>,
    writable: bool,
    mutation_busy: bool,
    undo: Option<actions::CardUndo>,
    dialog_task: Option<Task<()>>,
    collection_prompt: Option<actions::CollectionPrompt>,
    monitor: Option<wdrop_platform::ClipboardMonitor>,
    recorder: services::Recorder,
    capture_task: Option<Task<()>>,
    maintenance_task: Option<Task<()>>,
    paused: bool,
    save_prompt_open: bool,
    resume_task: Option<Task<()>>,
    notice: Option<String>,
    notice_task: Option<Task<()>>,
    export_task: Option<Task<()>>,
    paste_task: Option<Task<()>>,
    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    paste_fixture: Option<std::rc::Rc<wdrop_platform::PasteFixture>>,
    pasteboard: Option<wdrop_platform::Pasteboard>,
    drop_session: Option<DropSession>,
}

impl SheetWindow {
    #[cfg(test)]
    fn new(
        database: PathBuf,
        tab: Zone,
        size: SheetCardSize,
        chinese: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(database, tab, size, chinese, true, window, cx)
    }

    fn build(
        database: PathBuf,
        tab: Zone,
        size: SheetCardSize,
        chinese: bool,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        if shown {
            window.focus(&focus_handle);
        }
        let search_input = cx.new(|cx| {
            TextInput::new(cx, localized("Search", chinese, false))
                .with_navigation_events()
                .with_ime_focus_parent(focus_handle.clone())
        });
        let search_focus = search_input.read(cx).focus_handle().clone();
        cx.on_focus(&search_focus, window, |_, _, cx| cx.notify())
            .detach();
        cx.on_blur(&search_focus, window, |_, _, cx| cx.notify())
            .detach();
        cx.subscribe(
            &search_input,
            |this: &mut Self, _, event: &TextChanged, cx| {
                if this.query != event.text {
                    this.query.clone_from(&event.text);
                    if this.shown {
                        this.refresh(false, cx);
                    }
                }
            },
        )
        .detach();
        cx.subscribe(
            &search_input,
            |this: &mut Self, _, event: &TextNavigation, cx| {
                this.step(event.delta, event.extend, cx);
            },
        )
        .detach();
        let mut sheet = Self {
            database,
            native: false,
            shown,
            motion: Default::default(),
            chinese,
            size,
            layout: size.into(),
            focus_handle,
            search_input,
            browse: Browse::new(tab.into()),
            popup: None,
            quick_look: None,
            query: String::new(),
            generation: 0,
            row_task: None,
            menu_task: None,
            preview_task: None,
            stack_task: None,
            observation: None,
            rows: Vec::new(),
            expanded: None,
            highlight: None,
            #[cfg(test)]
            fixture_path: None,
            missing_files: Default::default(),
            previews: HashMap::new(),
            facets: ItemFacets::default(),
            collections: Vec::new(),
            header_colors: HashMap::new(),
            selection: Selection::default(),
            hovered: None,
            drag: Default::default(),
            media: HashMap::new(),
            media_tasks: HashMap::new(),
            command_held: false,
            scroll: ScrollHandle::new(),
            loading: true,
            error: None,
            status: None,
            writable: false,
            mutation_busy: false,
            undo: None,
            dialog_task: None,
            collection_prompt: None,
            monitor: None,
            recorder: services::Recorder::default(),
            capture_task: None,
            maintenance_task: None,
            paused: false,
            save_prompt_open: false,
            resume_task: None,
            notice: None,
            notice_task: None,
            export_task: None,
            paste_task: None,
            #[cfg(all(feature = "native-smoke", target_os = "macos"))]
            paste_fixture: None,
            pasteboard: None,
            drop_session: None,
        };
        if shown {
            sheet.refresh(false, cx);
            sheet.observe_database(cx);
        }
        sheet
    }

    fn t(&self, key: &'static str) -> &'static str {
        localized(key, self.chinese, false)
    }

    fn present(&mut self, window: &Window, activate: bool, cx: &mut Context<Self>) {
        if !self.native {
            return;
        }
        #[cfg(windows)]
        let result =
            Platform::prepare_sheet(window, self.layout.window_height(), activate).map(|show| {
                cx.spawn(async move |weak, cx| {
                    if let Err(error) = show() {
                        eprintln!("无法显示底部栏：{error}");
                        let _ = weak.update(cx, |sheet, cx| {
                            sheet.shown = false;
                            sheet.finish_hiding(cx);
                        });
                    }
                })
                .detach();
            });
        #[cfg(not(windows))]
        let result = {
            let _ = activate;
            Platform::show_sheet(window, self.layout.window_height())
        };
        if let Err(error) = result {
            self.shown = false;
            self.finish_hiding(cx);
            eprintln!("Cannot present Sheet: {error}");
        }
    }

    fn show(&mut self, tab: Zone, window: &mut Window, cx: &mut Context<Self>) {
        self.show_with_activation(tab, true, window, cx);
    }

    fn show_for_drop(&mut self, tab: Zone, window: &mut Window, cx: &mut Context<Self>) {
        self.show_with_activation(tab, false, window, cx);
    }

    fn show_with_activation(
        &mut self,
        tab: Zone,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown {
            return;
        }
        self.begin_presentation(window, cx);
        if self.browse.scope.zone() != tab {
            self.release_cards(cx);
            self.browse = Browse::new(tab.into());
            self.query.clear();
        }
        if self.native {
            self.size = Platform::sheet_card_size();
            self.layout = self.size.into();
        }
        self.paste_task = None;
        self.drop_session = None;
        self.shown = true;
        self.search_input
            .update(cx, |input, cx| input.set_text(&self.query, cx));
        if activate {
            window.focus(&self.focus_handle);
        }
        self.refresh(false, cx);
        self.observe_database(cx);
        self.present(window, activate, cx);
    }

    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        if self.native {
            if let Err(error) = Platform::begin_sheet_dismissal(window) {
                eprintln!("Cannot hide Sheet: {error}");
                return;
            }
            Platform::remember_sheet_tab(self.browse.scope.zone());
        }
        self.shown = false;
        if !self.drag.active {
            self.drag = drag::CardGesture::default();
        }
        self.close_preview(cx);
        self.undo = None;
        self.dialog_task = None;
        self.export_task = None;
        self.cancel_queries();
        self.observation = None;
        self.popup = None;
        self.collection_prompt = None;
        self.hovered = None;
        self.command_held = false;
        window.focus(&self.focus_handle);
        self.begin_dismissal(window, cx);
        cx.notify();
    }

    fn release_cards(&mut self, cx: &mut Context<Self>) {
        self.expanded = None;
        self.retain_sheet_images(cx);
        self.rows.clear();
        self.header_colors.clear();
        self.previews.clear();
        self.selection.reset(0);
    }

    fn finish_hiding(&mut self, cx: &mut Context<Self>) {
        self.release_cards(cx);
        self.drop_session = None;
        self.motion = Default::default();
        cx.notify();
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.popup = None;
        let previous = self.browse.clone();
        self.browse.choose(choice);
        if self.browse != previous {
            self.refresh(false, cx);
        } else {
            cx.notify();
        }
    }

    fn items(&self) -> &[ItemSummary] {
        self.expanded
            .as_ref()
            .map_or(&self.rows, |(_, members)| members)
    }

    fn step(&mut self, delta: i32, extend: bool, cx: &mut Context<Self>) {
        if self.loading || self.items().is_empty() {
            return;
        }
        self.selection.step(self.items().len(), delta, extend);
        self.scroll_to_selection(cx);
        cx.notify();
    }

    fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(self.search_input.read(cx).focus_handle());
        self.search_input
            .update(cx, |input, cx| input.select_all_text(cx));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        let key = event.keystroke.key.as_str();
        if let Some(prompt) = &self.collection_prompt {
            if let Some(action) = prompt.prompt.key_action(event, window, cx) {
                match action {
                    text_prompt::KeyAction::Focus(focus) => window.focus(&focus),
                    text_prompt::KeyAction::Cancel => self.cancel_collection_prompt(window, cx),
                    text_prompt::KeyAction::Confirm => self.submit_collection_prompt(window, cx),
                    text_prompt::KeyAction::Block => {}
                }
                window.prevent_default();
                cx.stop_propagation();
            }
            return;
        }
        if self.search_input.read(cx).is_composing() {
            return;
        }
        let mods = event.keystroke.modifiers;
        let focused = self.search_input.read(cx).focus_handle().is_focused(window);
        if self.popup.is_some() {
            self.menu_key(key, window, cx);
        } else if key == "escape" {
            if self.quick_look.is_some() {
                self.close_preview(cx);
            } else if self.expanded.is_some() {
                self.collapse(cx);
            } else if focused || !self.query.is_empty() {
                self.search_input
                    .update(cx, |input, cx| input.set_text("", cx));
                window.focus(&self.focus_handle);
            } else {
                self.hide(window, cx);
            }
        } else if mods.control || mods.alt {
            return;
        } else if mods.platform && !mods.shift {
            match key {
                "," => self.open_manager(management::Destination::Settings, window, cx),
                "f" => self.focus_search(window, cx),
                "o" | "r" => self.open_card(key == "r", window, cx),
                "e" => self.edit_card(false, window, cx),
                "p" => self.change_cards(wdrop_persistence::ManagementAction::Pin, window, cx),
                "backspace" if !focused => self.delete_cards(window, cx),
                "z" if !focused => self.undo_cards(cx),
                "c" if !focused || !self.search_input.read(cx).has_selection() => {
                    self.export_selection(None, false, false, window, cx)
                }
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => self.export_selection(
                    Some((key.as_bytes()[0] - b'1') as usize),
                    true,
                    false,
                    window,
                    cx,
                ),
                "left" | "right" => {
                    self.choose(Choice::View(self.browse.scope.adjacent(key == "right")), cx)
                }
                _ => return,
            }
        } else if !mods.platform {
            match key {
                "enter" => self.export_selection(None, true, mods.shift, window, cx),
                "tab" => self.choose(Choice::View(self.browse.scope.adjacent(!mods.shift)), cx),
                "left" | "right" if !focused => {
                    self.step(if key == "left" { -1 } else { 1 }, mods.shift, cx)
                }
                #[cfg(windows)]
                "space" if !focused => {
                    // 空格属于搜索文字，空搜索时也先聚焦搜索框。
                    self.focus_search(window, cx);
                    return;
                }
                #[cfg(not(windows))]
                "space" if !mods.shift && (!focused || self.query.is_empty()) => {
                    self.toggle_preview(cx)
                }
                _ => return,
            }
        } else {
            return;
        }
        cx.stop_propagation();
    }

    fn begin_shake_drop(&mut self, hover: Hover, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown {
            return;
        }
        self.show_for_drop(Platform::opening_sheet_tab(), window, cx);
        if !self.shown {
            return;
        }
        #[cfg(windows)]
        {
            let (app, name) = Platform::drag_source().unzip();
            self.drop_session = Some(DropSession {
                hover: Hover {
                    app,
                    name,
                    ..hover.clone()
                },
                selection: DropSelection::default(),
                collections: services::drop_collections(self.database.clone())(),
                shaken: true,
            });
        }
        Platform::begin_shake_drop(window, hover);
        cx.notify();
    }

    fn update_drop_event(&mut self, event: DropEvent, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        match event {
            DropEvent::Entered {
                hover,
                collections,
                selection,
            } => {
                let shaken = self
                    .drop_session
                    .as_ref()
                    .is_some_and(|session| session.shaken);
                self.drop_session = Some(DropSession {
                    hover,
                    collections,
                    selection,
                    shaken,
                });
            }
            DropEvent::Updated(selection) => {
                if let Some(session) = &mut self.drop_session {
                    session.selection = selection;
                }
            }
            DropEvent::Exited => {
                if let Some(session) = &mut self.drop_session
                    && session.shaken
                {
                    session.selection = DropSelection::default();
                } else {
                    self.drop_session = None;
                }
            }
            DropEvent::Dropped => self.drop_session = None,
        }
        cx.notify();
    }
}
