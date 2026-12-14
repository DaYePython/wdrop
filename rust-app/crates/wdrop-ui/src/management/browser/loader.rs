use super::*;
use crate::{
    card_media::{self, CardMedia, MediaTarget},
    loading,
};
use gpui::Task;
use rusqlite::{Connection, OpenFlags};
use std::{collections::HashMap, path::Path};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Cache {
    rows: HashMap<i64, Detail>,
    task: Option<Task<()>>,
    visible: Range<usize>,
}

impl Cache {
    pub(super) fn get(&self, id: i64) -> Option<&Detail> {
        self.rows.get(&id)
    }
}

// Inspector content, including an explicitly revealed preview, never enters the scrolling cache.
#[derive(Default)]
pub(super) struct Inspector {
    target: Option<(i64, Option<Uuid>, bool)>,
    pub(super) revealed: bool,
    pub(super) detail: Option<Detail>,
    pub(super) text_anchor: Option<usize>,
    pub(super) text_selection: Range<usize>,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct Detail {
    pub(super) media: CardMedia,
    pub(super) text: Option<String>,
    pub(super) collection: Option<Uuid>,
    pub(super) deleted_at: Option<DateTime<Utc>>,
    pub(super) health: Option<wdrop_domain::ReferenceHealth>,
    pub(super) bytes: Option<i64>,
}

impl Detail {
    fn images(self) -> impl Iterator<Item = std::sync::Arc<gpui::RenderImage>> {
        self.media.thumbnail.into_iter().chain(self.media.app_icon)
    }
}

impl Browser {
    pub(super) fn clear_previews(&mut self, cx: &mut Context<ManagementWindow>) {
        let cache = std::mem::take(&mut self.cache);
        let inspector = std::mem::take(&mut self.inspector);
        let images = cache
            .rows
            .into_values()
            .chain(inspector.detail)
            .flat_map(Detail::images);
        // A toolbar click can reset the browser while its window is temporarily borrowed.
        cx.defer(move |cx| {
            for image in images {
                cx.drop_image(image, None);
            }
        });
    }
}

impl ManagementWindow {
    pub(super) fn load_visible(
        &mut self,
        visible: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            return;
        }
        let cache = &mut self.browser.cache;
        if cache.visible != visible {
            for index in cache.visible.clone().filter(|i| !visible.contains(i)) {
                if let Some(item) = self.rows.get(index)
                    && let Some(detail) = cache.rows.remove(&item.row_id)
                {
                    for image in detail.images() {
                        let _ = window.drop_image(image);
                    }
                }
            }
            cache.visible = visible.clone();
        }
        if cache.task.is_some() {
            return;
        }
        // Short batches let a fast scroll redirect work before the next set of decodes.
        let items: Vec<_> = visible
            .filter_map(|index| {
                let item = &self.rows[index];
                (!item.is_sensitive && !cache.rows.contains_key(&item.row_id))
                    .then(|| (index, item.clone()))
            })
            .take(8)
            .collect();
        if items.is_empty() {
            return;
        }
        let database = self.database.clone();
        let generation = self.generation;
        let size = self.browser.size;
        let highlight = self.browser.highlight.clone();
        let list = self.layout == Layout::List;
        let target = if list {
            MediaTarget::List
        } else {
            MediaTarget::Grid(self.browse.scope.zone())
        };
        let membership = !list
            && !self.collection_colors.is_empty()
            && matches!(
                self.section,
                Section::Library | Section::Category(_) | Section::RecentlyDeleted
            );
        let deleted = self.section == Section::RecentlyDeleted;
        let read = cx.background_spawn(async move {
            let db = (list || membership || deleted)
                .then(|| metadata_reader(&database))
                .flatten();
            let mut reader = None;
            let mut loaded = Vec::with_capacity(items.len());
            for (index, item) in items {
                let mut detail = metadata(db.as_ref(), &item, list, membership, deleted);
                if card_media::needed(&item) {
                    detail.media = card_media::load_media(&database, &item, target);
                }
                if !list
                    && item.is_text_truncated
                    && !item.is_file
                    && matches!(item.kind.as_str(), "text" | "richText")
                    && let Some(search) = &highlight
                    && search.first_range(&item.search_text).is_none()
                {
                    let db = reader.get_or_insert_with(|| loading::reader(&database).ok());
                    if let Some(text) = db.as_ref().and_then(|db| db.item_preview(&item).ok()) {
                        let snippet = search.preview_for_card(&text, size);
                        detail.text = Some(if snippet.as_ptr() == text.as_ptr() {
                            snippet.to_owned()
                        } else {
                            format!("…{snippet}")
                        });
                    }
                }
                loaded.push((index, item.row_id, detail));
            }
            loaded
        });
        cache.task = Some(cx.spawn(async move |weak, cx| {
            let loaded = read.await;
            let _ = weak.update(cx, |this, cx| {
                let cache = &mut this.browser.cache;
                cache.task = None;
                if generation != this.generation {
                    return;
                }
                for (index, id, detail) in loaded {
                    if cache.visible.contains(&index)
                        && this
                            .rows
                            .get(index)
                            .is_some_and(|i| i.row_id == id && !i.is_sensitive)
                    {
                        cache.rows.insert(id, detail);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn inspected_item(&self) -> Option<&ItemSummary> {
        if !self.shows_inspector || self.selected.len() != 1 || self.error.is_some() {
            return None;
        }
        let id = *self.selected.iter().next()?;
        self.rows.iter().find(|row| row.row_id == id)
    }

    pub(super) fn sync_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .inspected_item()
            .map(|row| (row.row_id, row.id, row.is_sensitive));
        let inspector = &mut self.browser.inspector;
        if inspector.target != target
            || (inspector.revealed && (!window.is_window_active() || self.loading))
        {
            if let Some(detail) = inspector.detail.take() {
                for image in detail.images() {
                    let _ = window.drop_image(image);
                }
            }
            *inspector = Inspector {
                target,
                ..Default::default()
            };
        }
        let Some((_, _, sensitive)) = target else {
            return;
        };
        if self.loading
            || inspector.task.is_some()
            || inspector.detail.is_some()
            || (sensitive && !inspector.revealed)
        {
            return;
        }
        let Some(item) = self.inspected_item().cloned() else {
            return;
        };
        let database = self.database.clone();
        let generation = self.generation;
        let writable = self.writable;
        let deleted = self.section == Section::RecentlyDeleted;
        let read = cx.background_spawn(async move {
            let db = metadata_reader(&database);
            let mut detail = metadata(db.as_ref(), &item, true, false, deleted);
            if item.storage == wdrop_domain::StorageMode::Reference
                && let Some(id) = item.id
            {
                detail.health = if writable && !deleted {
                    wdrop_persistence::DatabaseWriter::open(&database)
                        .and_then(|db| db.check_reference_health(id))
                        .ok()
                } else {
                    loading::reader(&database)
                        .ok()
                        .and_then(|db| db.reference_health(id).ok().flatten())
                };
            }
            if item.is_file || item.kind == "image" {
                detail.media = card_media::load_media(&database, &item, MediaTarget::Inspector);
                if let Ok(reader) = loading::reader(&database) {
                    detail.text = reader.extracted_preview(&item).ok().flatten();
                }
            } else if item.is_text_truncated
                && let Ok(reader) = loading::reader(&database)
                && let Ok(text) = reader.item_preview(&item)
            {
                detail.text = Some(text.graphemes(true).take(4000).collect());
            }
            detail
        });
        self.browser.inspector.task = Some(cx.spawn(async move |weak, cx| {
            let detail = read.await;
            let _ = weak.update(cx, |this, cx| {
                this.browser.inspector.task = None;
                let current = this
                    .inspected_item()
                    .map(|row| (row.row_id, row.id, row.is_sensitive));
                if generation == this.generation
                    && current == target
                    && (!sensitive || this.browser.inspector.revealed)
                {
                    this.browser.inspector.detail = Some(detail);
                    cx.notify();
                }
            });
        }));
    }
}

// ItemSummary omits these three fields. Read only the visible rows, including on pre-v19 stores.
fn metadata_reader(path: &Path) -> Option<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

fn metadata(
    db: Option<&Connection>,
    item: &ItemSummary,
    size: bool,
    membership: bool,
    deleted: bool,
) -> Detail {
    let mut detail = Detail::default();
    let Some(db) = db.and_then(|db| db.unchecked_transaction().ok()) else {
        return detail;
    };
    if !card_media::matches_item(&db, item) {
        return detail;
    }
    let row_id = item.row_id;
    if size && item.byte_size.is_none() {
        let sql = if db.table_exists(None, "itemRepSize").unwrap_or(false) {
            "SELECT totalBytes FROM itemRepSize WHERE itemRowID=?"
        } else {
            "SELECT SUM(length(data)) FROM representation WHERE itemRowID=?"
        };
        detail.bytes = db.query_row(sql, [row_id], |r| r.get(0)).ok();
    }
    if membership {
        detail.collection = db.query_row(
            "SELECT c.id FROM collectionItem link JOIN itemCollection c ON c.rowID=link.collectionRowID
             WHERE link.itemRowID=? ORDER BY link.addedAt DESC,link.collectionRowID DESC LIMIT 1",
            [row_id], |r| r.get(0).map(Uuid::from_bytes),
        ).ok();
    }
    if deleted {
        detail.deleted_at = db
            .query_row(
                "SELECT CAST(deletedAt AS TEXT) FROM item WHERE rowID=?",
                [row_id],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|value| parse_time(&value));
    }
    detail
}
