use super::*;
use chrono::Utc;
use std::time::Duration;
use wdrop_persistence::{ClipboardExport, DatabaseWriter};
use wdrop_platform_macos::{PasteOutcome, PasteRequest};

impl SheetWindow {
    pub(super) fn show_notice(&mut self, message: &'static str, cx: &mut Context<Self>) {
        let text = self.t(message);
        if let Some(status) = &self.status {
            status.set_notice((!self.shown).then_some(text));
        }
        self.notice = Some(text.to_owned());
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
        if items.is_empty() {
            return;
        }
        let now = Utc::now();
        let path = self.database.clone();
        let outbox = if self.writable {
            path.with_file_name("outbox")
        } else {
            std::env::temp_dir().join("wdrop-rust-dev").join("outbox")
        };
        let pending = PasteRequest::prepare(self.pasteboard.clone());
        let read = cx.background_spawn(async move {
            loading::reader(&path)?.clipboard_export(&items, plain, &outbox)
        });
        self.export_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = read.await;
            let _ = weak.update_in(cx, |sheet, window, cx| {
                if !sheet.shown {
                    return;
                }
                let ClipboardExport { formats, included } = match result {
                    Ok(export) => export,
                    Err(error) => {
                        eprintln!("Cannot load selected content: {error}");
                        sheet.show_notice("Unavailable", cx);
                        return;
                    }
                };
                let request = match pending.write(&formats) {
                    Ok(request) => request,
                    Err(error) => {
                        eprintln!("Cannot write selected content: {error}");
                        sheet.show_notice("Unavailable", cx);
                        return;
                    }
                };
                if sheet.writable {
                    let path = sheet.database.clone();
                    let moves =
                        paste && Mac::clipboard_preferences().clipboard_moves_pasted_to_front;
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
                    sheet.paste_task = Some(cx.spawn(async move |weak, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(40))
                            .await;
                        let _ = weak.update(cx, |sheet, cx| {
                            if !sheet.shown && request.finish() == PasteOutcome::CopyOnly {
                                sheet.show_notice("Copied. Press ⌘V to paste.", cx);
                            }
                        });
                    }));
                }
            });
        }));
    }
}
