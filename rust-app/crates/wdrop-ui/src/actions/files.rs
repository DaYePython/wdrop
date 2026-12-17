use super::*;
use wdrop_domain::StorageMode;
use wdrop_persistence::Representation;

impl SheetWindow {
    pub(crate) fn open_card(&mut self, reveal: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .selection
            .current()
            .and_then(|i| self.items().get(i))
            .cloned()
        else {
            return;
        };
        if reveal && item.storage != StorageMode::Reference || !item.is_file && item.kind != "link"
        {
            return;
        }
        self.file_action(vec![item], Some(reveal), window, cx);
    }
    pub(crate) fn copy_paths(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.file_action(self.selected_cards(), None, window, cx);
    }
    fn file_action(
        &mut self,
        items: Vec<ItemSummary>,
        reveal: Option<bool>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading || !self.shown || self.browse.scope == Scope::RecentlyDeleted {
            return;
        }
        let path = self.database.clone();
        let outbox = self.outbox();
        let request = reveal
            .is_none()
            .then(|| PasteRequest::prepare(self.pasteboard.clone()));
        let read = cx.background_spawn(async move {
            let db = loading::reader(&path)?;
            let mut urls = vec![];
            for item in items {
                let id = item.id.ok_or(PersistenceError::ItemUnavailable)?;
                let current = db.item_summary(item.row_id, id)?;
                if current.storage != item.storage
                    || current.kind != item.kind
                    || current.is_sensitive != item.is_sensitive
                    || (reveal != Some(false) && current.storage != StorageMode::Reference)
                {
                    return Err(PersistenceError::ItemUnavailable);
                }
                let link = !item.is_file && item.kind == "link";
                let export = db.clipboard_export(&[item], link, &outbox)?;
                for format in export.formats {
                    let text = std::str::from_utf8(&format.data)
                        .map_err(|_| PersistenceError::ItemUnavailable)?;
                    let url = url::Url::parse(text.trim())
                        .map_err(|_| PersistenceError::ItemUnavailable)?;
                    if link && !matches!(url.scheme(), "https" | "http")
                        || !link && (format.type_id != "public.file-url" || url.scheme() != "file")
                    {
                        return Err(PersistenceError::ItemUnavailable);
                    }
                    urls.push(if reveal.is_none() {
                        url.to_file_path()
                            .map_err(|_| PersistenceError::ItemUnavailable)?
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        url.to_string()
                    });
                }
            }
            Ok(urls)
        });
        self.export_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = read.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if !s.shown {
                    return;
                }
                if let Ok(urls) = result
                    && !urls.is_empty()
                {
                    if let Some(request) = request {
                        if request
                            .write(&[Representation::plain_text(&urls.join("\n"))])
                            .is_ok()
                        {
                            s.show_notice("Copied to the clipboard", cx);
                            return;
                        }
                    } else if Mac::show_urls(&urls, reveal.unwrap_or(false)) {
                        s.hide(w, cx);
                        return;
                    }
                }
                s.show_notice("Unavailable", cx);
            });
        }));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum StorageAction {
    Convert,
    Move,
    Relocate,
    Export,
    PutBack,
}

impl SheetWindow {
    pub(crate) fn check_hovered_reference(&self, row: i64, cx: &mut Context<Self>) {
        if !self.writable || self.browse.scope == Scope::RecentlyDeleted {
            return;
        }
        let Some(id) = self
            .items()
            .iter()
            .find(|item| {
                item.row_id == row && item.storage == StorageMode::Reference && !item.is_stack
            })
            .and_then(|item| item.id)
        else {
            return;
        };
        let path = self.database.clone();
        let check =
            cx.background_spawn(
                async move { DatabaseWriter::open(&path)?.check_reference_health(id) },
            );
        cx.spawn(async move |weak, cx| {
            if let Ok(health) = check.await {
                let _ = weak.update(cx, |s, cx| {
                    let changed = if health == wdrop_domain::ReferenceHealth::Missing {
                        s.missing_files.insert(id)
                    } else {
                        s.missing_files.remove(&id)
                    };
                    if changed {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn storage_action(
        &mut self,
        action: StorageAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use StorageAction::*;
        use wdrop_domain::PreferenceKey;
        if !self.writable
            || !self.shown
            || self.loading
            || self.mutation_busy
            || self.dialog_task.is_some()
            || self.browse.scope == Scope::RecentlyDeleted
        {
            return;
        }
        let cards = self.selected_cards();
        let [item] = cards.as_slice() else {
            return;
        };
        let item = item.clone();
        if !item.is_file || item.id.is_none() {
            return;
        }
        let focus = self
            .native
            .then(|| sheet_view::PromptFocus::capture(window))
            .flatten();
        let explain = action == Move
            && (!self.native || !Mac::preference_bool(PreferenceKey::HAS_EXPLAINED_CUT, false));
        // GPUI's test platform has no open-panel implementation.
        #[cfg(test)]
        if !self.native && matches!(action, Relocate | Export) {
            if let Some(path) = self.fixture_path.take() {
                self.apply_storage(item, action, Some(path), cx);
            }
            return;
        }
        let choose = matches!(action, Relocate | Export).then(|| {
            let directory = action == Export || item.kind == "folder";
            cx.prompt_for_paths(gpui::PathPromptOptions {
                files: !directory,
                directories: directory,
                multiple: false,
                prompt: Some(
                    self.t(if action == Export {
                        "Export"
                    } else {
                        "Relocate"
                    })
                    .into(),
                ),
            })
        });
        let confirm = explain.then(||window.prompt(gpui::PromptLevel::Warning,self.t("Cutting moves files into wdrop"), Some(self.t("Files move into the wdrop library and leave their original location. You can put them back at any time. This message appears only once.")), &[gpui::PromptButton::ok(self.t("Move into Library")),gpui::PromptButton::cancel(self.t("Cancel"))],cx));
        if choose.is_none() && confirm.is_none() {
            self.apply_storage(item, action, None, cx);
            return;
        }
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let destination = match choose {
                Some(paths) => paths
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|mut p| p.pop()),
                None => None,
            };
            let accepted = match confirm {
                Some(answer) => matches!(answer.await, Ok(0)),
                None => destination.is_some(),
            };
            let switched = match focus {
                Some(focus) => !focus.restore().await,
                None => false,
            };
            let _ = weak.update_in(cx, |s, w, cx| {
                s.dialog_task = None;
                if switched {
                    s.hide(w, cx);
                    return;
                }
                if accepted && s.shown && s.writable && !s.mutation_busy {
                    if explain && s.native {
                        Mac::set_preference_bool(PreferenceKey::HAS_EXPLAINED_CUT, true);
                    }
                    s.apply_storage(item, action, destination, cx);
                }
            });
        }));
    }

    fn apply_storage(
        &mut self,
        item: ItemSummary,
        action: StorageAction,
        destination: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        use StorageAction::*;
        let message = match action {
            Convert => "Converted to a copy",
            Move => "Moved into the library",
            PutBack => "Put back in the original location",
            Relocate => "Relocate",
            Export => "Export",
        };
        let database = self.database.clone();
        let outbox = self.outbox();
        self.run_mutation(
            message,
            move |db| {
                let id = item.id.ok_or(PersistenceError::ItemUnavailable)?;
                let reader = loading::reader(&database)?;
                if reader.item_summary(item.row_id, id)? != item {
                    return Err(PersistenceError::ItemUnavailable);
                }
                match action {
                    Convert => db.file_lifecycle().convert_to_copy(id)?,
                    Move => {
                        db.file_lifecycle().move_into_library(id)?;
                        return Ok(Some(CardUndo::PutBack(id)));
                    }
                    PutBack => {
                        db.put_back(id)?;
                    }
                    Relocate => {
                        let path = destination.ok_or(PersistenceError::Cancelled)?;
                        if path.is_dir() != (item.kind == "folder")
                            || item.is_stack
                            || db.check_reference_health(id)?
                                != wdrop_domain::ReferenceHealth::Missing
                        {
                            return Err(PersistenceError::ItemUnavailable);
                        }
                        db.relocate_reference(id, &path)?;
                    }
                    Export => {
                        let directory = destination
                            .ok_or(PersistenceError::Cancelled)?
                            .canonicalize()?;
                        if directory.starts_with(database.parent().unwrap().canonicalize()?)
                            || item.storage == StorageMode::Reference
                        {
                            return Err(PersistenceError::ItemUnavailable);
                        }
                        for path in export_paths(&reader, &item, &outbox)? {
                            copy_to_folder(&path, &directory)?;
                        }
                    }
                }
                Ok(None)
            },
            cx,
        );
    }
}

pub(crate) fn export_paths(
    db: &wdrop_persistence::DatabaseReader,
    item: &ItemSummary,
    outbox: &std::path::Path,
) -> Result<Vec<PathBuf>, PersistenceError> {
    db.clipboard_export(std::slice::from_ref(item), false, outbox)?
        .formats
        .into_iter()
        .map(|f| {
            if f.type_id != "public.file-url" {
                return Err(PersistenceError::ItemUnavailable);
            }
            std::str::from_utf8(&f.data)
                .ok()
                .and_then(|s| url::Url::parse(s).ok())
                .and_then(|url| url.to_file_path().ok())
                .ok_or(PersistenceError::ItemUnavailable)
        })
        .collect()
}

fn copy_to_folder(
    source: &std::path::Path,
    directory: &std::path::Path,
) -> Result<(), PersistenceError> {
    let name = source
        .file_name()
        .ok_or(PersistenceError::ItemUnavailable)?;
    let mut path = directory.join(name);
    for index in 2.. {
        if !path.try_exists()? {
            break;
        }
        let mut new_name = source.file_stem().unwrap().to_owned();
        new_name.push(format!(" {index}"));
        if let Some(ext) = source.extension() {
            new_name.push(".");
            new_name.push(ext);
        }
        path = directory.join(new_name);
    }
    copy_item(source, &path).map_err(|_| PersistenceError::ItemUnavailable)
}

#[cfg(target_os = "macos")]
fn copy_item(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    use objc2_foundation::{NSFileManager, NSURL};

    let source = NSURL::from_file_path(source).ok_or(std::io::ErrorKind::InvalidInput)?;
    let destination = NSURL::from_file_path(destination).ok_or(std::io::ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .copyItemAtURL_toURL_error(&source, &destination)
        .map_err(|_| std::io::ErrorKind::Other.into())
}

#[cfg(not(target_os = "macos"))]
fn copy_item(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    if source.is_dir() {
        copy_directory(source, destination)
    } else {
        std::fs::copy(source, destination).map(|_| ())
    }
}

#[cfg(not(target_os = "macos"))]
fn copy_directory(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
