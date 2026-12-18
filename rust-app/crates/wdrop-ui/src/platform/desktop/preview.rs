//! Cross-platform Quick Look backed by the shared GPUI preview window.

use super::*;
use wdrop_persistence::PersistenceError;

#[derive(Default)]
pub(super) struct QuickLook {
    selection: Option<(u64, i64)>,
    task: Option<Task<()>>,
}

impl SheetWindow {
    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if self.quick_look.is_some() {
            self.close_preview(cx);
        } else if !self.loading && self.selection.current().is_some() {
            self.quick_look = Some(QuickLook::default());
            cx.notify();
        }
    }

    pub(super) fn follow_preview(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.quick_look.is_none() || self.loading {
            return;
        }
        let Some(item) = self
            .selection
            .current()
            .and_then(|index| self.items().get(index))
            .cloned()
        else {
            self.quick_look = None;
            management::close_preview_window(cx);
            return;
        };
        let key = (self.generation, item.row_id);
        let preview = self.quick_look.as_mut().unwrap();
        if preview.selection == Some(key) {
            return;
        }
        preview.selection = Some(key);
        let Some(id) = item.id else {
            self.quick_look = None;
            management::close_preview_window(cx);
            self.show_notice("Unavailable", cx);
            return;
        };
        let database = self.database.clone();
        let chinese = self.chinese;
        let read = cx.background_spawn(async move {
            let db = loading::reader(&database)?;
            let version = db.data_version()?;
            let data = management::PreviewData::load(&database, &db, item.row_id, id)?;
            Ok::<_, PersistenceError>((database, db, version, data, chinese))
        });
        self.quick_look.as_mut().unwrap().task =
            Some(cx.spawn_in(window, async move |weak, cx| {
                let result = read.await;
                let _ = weak.update_in(cx, |sheet, _, cx| {
                    if !sheet
                        .quick_look
                        .as_ref()
                        .is_some_and(|preview| preview.selection == Some(key))
                    {
                        return;
                    }
                    match result {
                        Ok((database, db, version, data, chinese)) => {
                            if let Err(error) = management::present_preview_window(
                                database, db, version, data, chinese, cx,
                            ) {
                                sheet.quick_look = None;
                                management::close_preview_window(cx);
                                sheet.show_notice("Unavailable", cx);
                                eprintln!("Could not open image preview: {error}");
                            }
                        }
                        Err(_) => {
                            sheet.quick_look = None;
                            management::close_preview_window(cx);
                            sheet.show_notice("Unavailable", cx);
                        }
                    }
                });
            }));
    }

    pub(super) fn close_preview(&mut self, cx: &mut Context<Self>) {
        if self.quick_look.take().is_some() {
            management::close_preview_window(cx);
        }
        cx.notify();
    }
}
