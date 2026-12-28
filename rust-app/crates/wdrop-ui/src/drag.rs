use super::*;
use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point};
use wdrop_domain::PreferenceKey;
use wdrop_persistence::DatabaseWriter;
use wdrop_platform::{CardDrag, DragResult};

#[derive(Default)]
pub(super) struct CardGesture {
    pub(super) pressed: Option<(uuid::Uuid, Point<Pixels>)>,
    pub(super) suppress_click: bool,
    pub(super) active: bool,
    preparing: Option<Task<()>>,
}

impl SheetWindow {
    pub(super) fn press_card(&mut self, index: usize, event: &MouseDownEvent) {
        if self.drag.active {
            return;
        }
        self.drag = CardGesture::default();
        if self.native
            && !self.loading
            && !self.mutation_busy
            && self.browse.scope != Scope::RecentlyDeleted
            && !event.modifiers.control
            && let Some(id) = self.items().get(index).and_then(|item| item.id)
        {
            self.drag.pressed = Some((id, event.position));
        }
    }

    pub(super) fn release_card(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag.pressed = None;
        if !self.drag.active {
            self.drag.preparing = None;
        }
    }

    pub(super) fn drag_card(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !CAPABILITIES.drag_drop.available() {
            return;
        }
        let Some((id, start)) = self.drag.pressed else {
            return;
        };
        let delta = event.position - start;
        if !event.dragging() || f32::from(delta.x).hypot(f32::from(delta.y)) <= 4. {
            return;
        }
        let Some(index) = self.items().iter().position(|item| item.id == Some(id)) else {
            return;
        };
        let Some(bounds) = self.scroll.bounds_for_item(index) else {
            return;
        };
        // GPUI can replay movement after a drag. Wait for an actual AppKit drag event.
        let Some(drag) = CardDrag::capture(window, bounds) else {
            return;
        };
        self.drag.pressed = None;
        self.drag.suppress_click = true;
        self.close_preview(cx);
        let items = if self.selection.ordered.contains(&index) {
            self.selected_cards()
        } else {
            vec![self.items()[index].clone()]
        };
        let zone = self.browse.scope.zone();
        let outbox = self.outbox();
        let database = self.database.clone();
        let name = self.t("Image");
        let prepare = cx.background_spawn(async move {
            loading::reader(&database)?.drag_export(&items, zone, &outbox, name)
        });
        let writable = self.writable;
        let path = self.database.clone();
        self.drag.preparing = Some(cx.spawn_in(window, async move |weak, cx| {
            let Ok(mut export) = prepare.await else {
                let _ = weak.update(cx, |sheet, cx| sheet.show_notice("Unavailable", cx));
                return;
            };
            let Ok(session) = drag.start(&export.formats, export.references_only) else {
                return;
            };
            let _ = weak.update(cx, |sheet, _| {
                sheet.drag.active = true;
                // The OS now owns the session. Later clicks must not cancel its receipt.
                if let Some(task) = sheet.drag.preparing.take() {
                    task.detach();
                }
            });
            let tucked = session.leaves_sheet().await;
            if tucked {
                let _ = weak.update_in(cx, |sheet, window, cx| {
                    if sheet.shown {
                        sheet.slide_out(window, cx);
                    }
                });
            }
            let result = session.finish().await;
            let delivered = result != DragResult::Cancelled;
            let command_move = result == DragResult::CommandMove;
            let remove =
                Platform::preference_bool(PreferenceKey::SHELF_REMOVES_DRAGGED_ITEMS, true);
            let _ = weak.update_in(cx, |sheet, window, cx| {
                sheet.drag.active = false;
                sheet.hovered = None;
                sheet.mutation_busy = delivered && writable;
                if delivered
                    && Platform::preference_bool(PreferenceKey::SHEET_HIDES_AFTER_DRAG, true)
                {
                    sheet.hide(window, cx);
                } else if tucked && sheet.shown {
                    sheet.begin_presentation(window, cx);
                }
                cx.notify();
            });
            if !delivered {
                return;
            }
            export.keep_exports();
            if !writable {
                return;
            }
            let worker = cx.background_spawn(async move {
                DatabaseWriter::open(&path)?.finish_drag(export, zone, remove, command_move)
            });
            let result = worker.await;
            let _ = weak.update(cx, |sheet, cx| {
                sheet.mutation_busy = false;
                match result {
                    Ok(finish) if finish.undo.can_undo() => {
                        let message = if finish.removed == 1 {
                            sheet.t("Dragged out and removed from the shelf").to_owned()
                        } else {
                            sheet
                                .t("Dragged out and removed %lld items from the shelf")
                                .replace("%lld", &finish.removed.to_string())
                        };
                        sheet.undo = Some(actions::CardUndo::Library(finish.undo));
                        sheet.show_notice_text(message, cx);
                    }
                    Err(_) => sheet.show_notice("Unavailable", cx),
                    _ => {}
                }
                if sheet.shown {
                    sheet.refresh(true, cx);
                }
            });
        }));
    }
}
