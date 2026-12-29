use super::*;
mod edit;
pub(super) mod files;
pub(super) use files::StorageAction;
mod transform;
pub(super) use transform::TextTransform;

pub(super) enum CardUndo {
    PutBack(uuid::Uuid),
    Library(LibraryUndo),
    Edit(Box<edit::Change>),
}
use chrono::Utc;
use std::time::Duration;
use wdrop_persistence::{ClipboardExport, DatabaseWriter};
use wdrop_platform::{PasteOutcome, PasteRequest};

impl SheetWindow {
    pub(super) fn show_notice(&mut self, message: &'static str, cx: &mut Context<Self>) {
        self.show_notice_text(self.t(message).to_owned(), cx);
    }

    pub(super) fn show_notice_text(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(status) = &self.status {
            status.set_notice((!self.shown).then_some(&text));
        }
        self.notice = Some(text);
        self.notice_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = weak.update(cx, |sheet, cx| {
                sheet.notice = None;
                if let Some(status) = &sheet.status {
                    status.set_notice(None);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn outbox(&self) -> PathBuf {
        if self.writable {
            self.database.with_file_name("outbox")
        } else {
            std::env::temp_dir().join("wdrop-rust-dev").join("outbox")
        }
    }

    pub(super) fn export_selection(
        &mut self,
        index: Option<usize>,
        paste: bool,
        plain: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading || !self.shown || self.browse.scope == Scope::RecentlyDeleted {
            return;
        }
        let selected = index
            .as_ref()
            .map(std::slice::from_ref)
            .unwrap_or(&self.selection.ordered);
        let items: Vec<_> = selected
            .iter()
            .filter_map(|&i| self.items().get(i).cloned())
            .collect();
        self.export_items(items, paste, plain, None, window, cx);
    }

    pub(super) fn export_menu_items(
        &mut self,
        items: Vec<ItemSummary>,
        plain: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() || self.browse.scope == Scope::RecentlyDeleted {
            return;
        }
        self.export_items(items, false, plain, None, window, cx);
    }

    pub(super) fn paste_transformed(
        &mut self,
        transform: TextTransform,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.selection.ordered.len() == 1 {
            if self.loading || !self.shown || self.browse.scope == Scope::RecentlyDeleted {
                return;
            }
            self.export_items(
                self.selected_cards(),
                true,
                true,
                Some(transform),
                window,
                cx,
            );
        }
    }

    fn export_items(
        &mut self,
        items: Vec<ItemSummary>,
        paste: bool,
        plain: bool,
        transform: Option<TextTransform>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let now = Utc::now();
        let path = self.database.clone();
        let outbox = self.outbox();
        let share = !paste && self.writable && crate::lan::enabled(&path, cx);
        let pending = PasteRequest::prepare(self.pasteboard.clone());
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        let pending = pending.with_fixture(self.paste_fixture.clone());
        let read = cx.background_spawn(async move {
            let mut export = loading::reader(&path)?.clipboard_export(&items, plain, &outbox)?;
            if let Some(transform) = transform {
                let [format] = export.formats.as_mut_slice() else {
                    return Err(PersistenceError::ItemUnavailable);
                };
                if format.type_id != "public.utf8-plain-text" {
                    return Err(PersistenceError::ItemUnavailable);
                }
                let text = std::str::from_utf8(&format.data)
                    .map_err(|_| PersistenceError::ItemUnavailable)?;
                let Some(output) = transform.apply(text) else {
                    return Ok(Err(transform.failure()));
                };
                format.data = output.into_bytes();
            }
            let copy = if share {
                wdrop_lan::Command::from_export(&items, &export)
            } else {
                None
            };
            Ok(Ok((export, copy)))
        });
        self.export_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let (ClipboardExport { formats, included }, copy) = match read.await {
                Ok(Ok(export)) => export,
                Ok(Err(message)) => {
                    let _ = weak.update(cx, |sheet, cx| sheet.show_notice(message, cx));
                    return;
                }
                Err(error) => {
                    eprintln!("Cannot load selected content: {error}");
                    let _ = weak.update(cx, |sheet, cx| sheet.show_notice("Unavailable", cx));
                    return;
                }
            };
            #[cfg(windows)]
            let written = cx
                .background_spawn(async move {
                    if paste {
                        pending.write(&formats)
                    } else {
                        pending.write_copy(&formats)
                    }
                })
                .await;
            let _ = weak.update_in(cx, |sheet, window, cx| {
                if paste && !sheet.shown {
                    return;
                }
                #[cfg(not(windows))]
                let written = if paste {
                    pending.write(&formats)
                } else {
                    pending.write_copy(&formats)
                };
                let request = match written {
                    Ok(request) => request,
                    Err(error) => {
                        eprintln!("Cannot write selected content: {error}");
                        sheet.show_notice("Unavailable", cx);
                        return;
                    }
                };
                if sheet.writable {
                    crate::lan::copied(&sheet.database, copy, cx);
                    let path = sheet.database.clone();
                    let moves =
                        paste && Platform::clipboard_preferences().clipboard_moves_pasted_to_front;
                    cx.background_spawn(async move {
                        if let Err(error) = DatabaseWriter::open(&path)
                            .and_then(|db| db.mark_used(&included, moves, now))
                        {
                            eprintln!("Cannot update use history: {error}");
                        }
                    })
                    .detach();
                }
                if !paste {
                    sheet.show_notice("Copied to the clipboard", cx);
                    return;
                }
                sheet.hide(window, cx);
                if !sheet.shown {
                    let title = sheet.t("Paste into a password field?");
                    let message = sheet.t("This field uses secure input, so wdrop doesn't paste automatically. The content is already on the clipboard.");
                    let paste = sheet.t("Paste");
                    let cancel = sheet.t("Cancel");
                    sheet.paste_task = Some(cx.spawn(async move |weak, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(40))
                            .await;
                        let result = request.finish_sheet(title, message, paste, cancel).await;
                        let _ = weak.update(cx, |sheet, cx| {
                            if !sheet.shown && result == PasteOutcome::CopyOnly {
                                sheet.show_notice(crate::platform::paste_hint(sheet.chinese), cx);
                            }
                        });
                    }));
                }
            });
        }));
    }
}

use wdrop_persistence::{LibraryUndo, ManagementAction, PersistenceError};

pub(super) struct CollectionPrompt {
    pub(super) prompt: text_prompt::State,
    items: Vec<ItemSummary>,
}

impl SheetWindow {
    pub(super) fn selected_cards(&self) -> Vec<ItemSummary> {
        self.selection
            .ordered
            .iter()
            .filter_map(|&i| self.items().get(i).cloned())
            .collect()
    }

    pub(super) fn delete_cards(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.change_cards(
            if self.browse.scope == Scope::RecentlyDeleted {
                ManagementAction::DeletePermanently
            } else {
                ManagementAction::Delete
            },
            window,
            cx,
        );
    }

    pub(super) fn change_cards(
        &mut self,
        action: ManagementAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.change_targets(self.selected_cards(), action, window, cx);
    }

    fn change_targets(
        &mut self,
        items: Vec<ItemSummary>,
        action: ManagementAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        use std::collections::HashSet;
        use wdrop_domain::{PreferenceKey, StorageMode};
        use wdrop_platform::SheetDialog;
        if !self.shown || self.loading || !self.writable || self.mutation_busy {
            return;
        }
        let deleted = self.browse.scope == Scope::RecentlyDeleted;
        if deleted
            != matches!(
                action,
                ManagementAction::Restore | ManagementAction::DeletePermanently
            )
        {
            return;
        }
        if self.dialog_task.is_some() {
            return;
        }
        let Some(mut ids) = items
            .iter()
            .map(|i| Some((i.row_id, i.id?)))
            .collect::<Option<Vec<_>>>()
        else {
            self.show_notice("Unavailable", cx);
            return;
        };
        if ids.is_empty() {
            return;
        }
        let message = match action {
            ManagementAction::Pin => "Pinned to Library",
            ManagementAction::Delete if self.browse.scope.zone() == Zone::Library => {
                "Moved to Recently Deleted"
            }
            ManagementAction::Delete => "Deleted",
            _ => "Changes saved",
        };
        let permanent = action == ManagementAction::DeletePermanently;
        if permanent && !CAPABILITIES.native_dialogs.available() {
            self.show_notice("Unavailable", cx);
            return;
        }
        let convert = matches!(
            action,
            ManagementAction::Pin
                | ManagementAction::AddToCollection(_)
                | ManagementAction::AddToNewCollection(_)
        ) && items.iter().any(|i| i.storage == StorageMode::Reference)
            && Platform::preference_bool(PreferenceKey::PIN_CONVERTS_REFERENCES, true);
        let apply = move |ids: Vec<_>, copies: HashSet<_>| {
            move |db: &DatabaseWriter| {
                let receipt = db.mutate_library_with_copies(&ids, action, &copies)?;
                Ok(receipt.can_undo().then_some(CardUndo::Library(receipt)))
            }
        };
        if !permanent && !convert {
            self.run_mutation(message, apply(ids, HashSet::new()), cx);
            return;
        }
        let chinese = self.chinese;
        let database = self.database.clone();
        self.dialog_task=Some(cx.spawn_in(window,async move |weak,cx| {
            let t=|key| localized(key,chinese,false);
            let mut copies=HashSet::new();
            let mut error=false;
            if permanent {
                let one=ids.len()==1;
                let title=if one { t("Delete permanently?").to_string() }else { t("Delete %lld items permanently?").replace("%lld",&ids.len().to_string()) };
                if !SheetDialog::confirm(&title,t(if one {"This item will be removed from wdrop. You can't undo this."}else{"These items will be removed from wdrop. You can't undo this."}),t("Delete"),t("Cancel")).await {ids.clear();}
            } else {
                let threshold=Platform::preference_integer(PreferenceKey::LARGE_FILE_THRESHOLD_MB,1024).saturating_mul(1_048_576);
                let selected=ids.clone();
                let prompts=cx.background_spawn(async move {DatabaseWriter::open(&database)?.pin_confirmation_sizes(&selected,threshold)}).await;
                if let Ok(prompts)=prompts {
                    copies.extend(items.iter().filter(|i|i.storage==StorageMode::Reference).map(|i|i.row_id));
                    for (row,bytes) in prompts {
                        if !CAPABILITIES.native_dialogs.available() {
                            copies.remove(&row);
                            continue;
                        }
                        let size=cards::file_size(bytes,chinese);
                        let name=items.iter().find(|i|i.row_id==row && !i.is_sensitive).map_or(t("Sensitive content"),|i|&i.title);
                        let title=t("“%@” is %@").replace("%1$@",name).replace("%2$@",&size).replacen("%@",name,1).replace("%@",&size);
                        match Platform::confirm_file_copy(title,t("Copy it into the library? Keeping a reference uses no space, but the item won't open if the original is deleted or its disk is disconnected.").to_owned(),t("Copy (%@)").replace("%@",&size),t("Keep Reference").to_owned(),t("Cancel").to_owned()).await {
                            Some(true)=>{},Some(false)=>{copies.remove(&row);},None=>ids.retain(|(id,_)|*id!=row),
                        }
                    }
                }else{error=true;}
            }
            let _=weak.update_in(cx,|s,w,cx|{
                s.dialog_task=None;
                if !s.shown || !s.writable{return;}
                s.present(w, true, cx);
                if error{s.show_notice("Unavailable",cx);}else if !ids.is_empty(){s.run_mutation(message,apply(ids,copies),cx);}
            });
        }));
    }

    pub(super) fn recategorize_selected_cards(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::management::{SelectionPlan, classification_epoch, recategorize_selection};
        use gpui::{PromptButton, PromptLevel};

        if !self.writable || self.mutation_busy || self.dialog_task.is_some() {
            return;
        }
        let ids: Vec<_> = self
            .selected_cards()
            .into_iter()
            .filter_map(|item| item.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let epoch = classification_epoch();
        let database = self.database.clone();
        let source = database.clone();
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = cx.background_spawn(async move {
                SelectionPlan::prepare(&source, &ids, epoch)
            }).await;
            let plan = match result {
                Ok(plan) => plan,
                Err(_) => {
                    let _ = weak.update(cx, |sheet, cx| {
                        sheet.dialog_task = None;
                        sheet.show_notice("Unavailable", cx);
                    });
                    return;
                }
            };
            let choice = if plan.has_manual && plan.current() {
                let prompt = weak.update_in(cx, |sheet, window, cx| {
                    if !sheet.shown || !sheet.writable { return None; }
                    let mut buttons = vec![PromptButton::ok(sheet.t("Recategorize"))];
                    if plan.has_others {
                        buttons.push(PromptButton::new(sheet.t("Skip Manual Categories")));
                    }
                    buttons.push(PromptButton::cancel(sheet.t("Cancel")));
                    Some(window.prompt(PromptLevel::Warning, sheet.t("Replace Manual Categories?"),
                        Some(sheet.t("These items include categories you set yourself. New results will replace them.")), &buttons, cx))
                });
                match prompt {
                    Ok(Some(answer)) => match answer.await {
                        Ok(0) => Some(true),
                        Ok(1) if plan.has_others => Some(false),
                        _ => None,
                    },
                    _ => None,
                }
            } else {
                Some(false)
            };
            let result = if let Some(include_manual) = choice && plan.current() {
                Some(cx.background_spawn(async move {
                    recategorize_selection(&database, &plan, include_manual)
                }).await)
            } else {
                None
            };
            let _ = weak.update(cx, |sheet, cx| {
                sheet.dialog_task = None;
                if !sheet.shown { return; }
                match result {
                    Some(Ok(count)) => {
                        let msg = sheet.t("Queued %lld items").replace("%lld", &count.to_string());
                        sheet.show_notice_text(msg, cx);
                        sheet.refresh(true, cx);
                    }
                    Some(Err(_)) => sheet.show_notice("Unavailable", cx),
                    None => {}
                }
            });
        }));
    }

    pub(super) fn new_collection(&mut self, cx: &mut Context<Self>) {
        if self.dialog_task.is_some() || self.mutation_busy || !self.writable {
            return;
        }
        let parent_focus = self.focus_handle.clone();
        let placeholder = self.t("Name");
        let input = cx.new(move |cx| {
            TextInput::with_placeholder(cx, placeholder.into(), false)
                .with_tab_stop()
                .with_ime_focus_parent(parent_focus)
        });
        let items = self.selected_cards();
        self.collection_prompt = Some(CollectionPrompt {
            prompt: text_prompt::State::new(input, true),
            items,
        });
        cx.notify();
    }

    pub(super) fn collection_prompt_overlay(
        &mut self,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let title = self.t("New Collection");
        let placeholder = self.t("Name");
        let confirm_title = self.t("Create");
        let cancel = cx.listener(|sheet, _, window, cx| sheet.cancel_collection_prompt(window, cx));
        let confirm =
            cx.listener(|sheet, _, window, cx| sheet.submit_collection_prompt(window, cx));
        let prompt = self.collection_prompt.as_mut()?;
        Some(text_prompt::render(
            &mut prompt.prompt,
            &title,
            &placeholder,
            confirm_title,
            false,
            None,
            dark,
            window,
            cx,
            cancel,
            confirm,
        ))
    }

    pub(super) fn cancel_collection_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collection_prompt = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(super) fn submit_collection_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.collection_prompt.take() else {
            return;
        };
        let name = prompt.prompt.input.read(cx).text().trim().to_owned();
        window.focus(&self.focus_handle);
        cx.notify();
        if !name.is_empty() {
            self.change_targets(
                prompt.items,
                ManagementAction::AddToNewCollection(name),
                window,
                cx,
            );
        }
    }

    pub(super) fn undo_cards(&mut self, cx: &mut Context<Self>) {
        if self.mutation_busy || !self.writable {
            return;
        }
        if let Some(receipt) = self.undo.take() {
            let path = self.database.clone();
            self.run_mutation(
                "Undo",
                move |db| {
                    match receipt {
                        CardUndo::PutBack(id) => {
                            db.put_back(id)?;
                        }
                        CardUndo::Library(receipt) => db.undo_library_mutation(receipt)?,
                        CardUndo::Edit(change) => {
                            change.apply(&path, db)?;
                        }
                    }
                    Ok(None)
                },
                cx,
            );
        }
    }

    fn run_mutation(
        &mut self,
        message: &'static str,
        change: impl FnOnce(&DatabaseWriter) -> Result<Option<CardUndo>, PersistenceError>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        self.mutation_busy = true;
        let path = self.database.clone();
        let task =
            cx.background_spawn(
                async move { DatabaseWriter::open(&path).and_then(|db| change(&db)) },
            );
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |sheet, cx| {
                sheet.mutation_busy = false;
                if !sheet.shown {
                    return;
                }
                match result {
                    Ok(undo) => {
                        sheet.undo = undo;
                        sheet.show_notice(message, cx);
                        sheet.refresh(!sheet.loading, cx);
                    }
                    Err(PersistenceError::Cancelled) => {}
                    Err(error) => {
                        eprintln!("Cannot update Sheet cards: {error}");
                        sheet.show_notice("Unavailable", cx);
                    }
                }
            });
        })
        .detach();
    }
}
