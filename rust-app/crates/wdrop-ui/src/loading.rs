use super::*;
use chrono::Local;
use std::path::Path;
use std::time::Duration;
use wdrop_persistence::{DatabaseReader, PersistenceError, QueryScope};

pub(super) fn reader(path: &Path) -> Result<DatabaseReader, PersistenceError> {
    let reader = DatabaseReader::open(path)?;
    reader.ensure_supported_schema(20)?;
    Ok(reader)
}

fn missing_files(
    db: &DatabaseReader,
    items: &[ItemSummary],
) -> std::collections::HashSet<uuid::Uuid> {
    items
        .iter()
        .filter(|item| !item.is_stack && item.storage == wdrop_domain::StorageMode::Reference)
        .filter_map(|item| item.id)
        .filter(|id| {
            matches!(
                db.reference_health(*id),
                Ok(Some(wdrop_domain::ReferenceHealth::Missing))
            )
        })
        .collect()
}

pub(super) fn header_colors(
    db: &DatabaseReader,
    scope: &QueryScope,
    rows: &[ItemSummary],
    colors: &HashMap<uuid::Uuid, String>,
) -> Result<HashMap<i64, gpui::Rgba>, PersistenceError> {
    if colors.is_empty() {
        return Ok(HashMap::new());
    }
    let tint = |id: &uuid::Uuid| {
        colors
            .get(id)
            .map(|name| gpui::rgb(management::folder_color(name)))
    };
    match scope {
        QueryScope::Collection(id) => Ok(rows
            .iter()
            .filter_map(|row| Some((row.row_id, tint(id)?)))
            .collect()),
        QueryScope::Zone(Zone::Library) | QueryScope::RecentlyDeleted => Ok(db
            .display_collections(rows)?
            .into_iter()
            .filter_map(|(row, id)| Some((row, tint(&id)?)))
            .collect()),
        _ => Ok(HashMap::new()),
    }
}

impl SheetWindow {
    pub(super) fn header_color(&self, row: i64) -> Option<gpui::Rgba> {
        let parent = self.expanded.as_ref().map_or(row, |(id, _)| *id);
        self.header_colors.get(&parent).copied()
    }

    pub(super) fn cancel_queries(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.row_task = None;
        self.menu_task = None;
        self.preview_task = None;
        self.media_tasks.clear();
        self.stack_task = None;
    }

    pub(super) fn refresh(&mut self, preserve_selection: bool, cx: &mut Context<Self>) {
        self.close_card_menu();
        self.cancel_queries();
        let generation = self.generation;
        let mut query = self.browse.query(&self.query, Local::now());
        crate::management::add_category_matches(&mut query);
        self.error = None;
        if !preserve_selection {
            self.motion.scroll = None;
            self.motion.results = None;
            self.motion.reflow = None;
            self.loading = true;
            self.popup = None;
            self.selection.reset(0);
            self.expanded = None;
            self.hovered = None;
            self.facets = ItemFacets::default();
        }
        let path = self.database.clone();
        let request = query.clone();
        let stack_id = self.expanded.as_ref().map(|(id, _)| *id);
        let stack_uuid = self
            .rows
            .iter()
            .find(|i| Some(i.row_id) == stack_id)
            .and_then(|i| i.id);
        let read = cx.background_spawn(async move {
            let db = reader(&path)?;
            let rows = db.query_items(&request)?.rows;
            let stack = if let Some(id) = stack_id
                && rows
                    .iter()
                    .any(|item| item.row_id == id && item.id == stack_uuid && item.is_stack)
            {
                let members = match stack_uuid {
                    Some(uuid) => db.expand_stack((id, uuid))?,
                    None => db.stack_members(id)?,
                };
                (!members.is_empty()).then_some((id, members))
            } else {
                None
            };
            let mut missing = missing_files(&db, &rows);
            if let Some((_, members)) = &stack {
                missing.extend(missing_files(&db, members));
            }
            let colors = if matches!(
                request.scope,
                QueryScope::Zone(Zone::Library)
                    | QueryScope::Collection(_)
                    | QueryScope::RecentlyDeleted
            ) {
                header_colors(&db, &request.scope, &rows, &db.collection_colors()?)?
            } else {
                HashMap::new()
            };
            Ok::<_, PersistenceError>((rows, stack, missing, colors))
        });
        self.row_task = Some(cx.spawn(async move |weak, cx| {
            let result = read.await;
            let _ = weak.update(cx, |sheet, cx| {
                if generation != sheet.generation {
                    return;
                }
                sheet.close_card_menu();
                sheet.loading = false;
                sheet.previews.clear();
                sheet.media_tasks.clear();
                match result {
                    Ok((rows, stack, missing, colors)) => {
                        sheet.header_colors = colors;
                        sheet.missing_files = missing;
                        let still_expanded = sheet.expanded.as_ref().map(|(id, _)| *id) == stack_id;
                        if !preserve_selection {
                            if sheet
                                .motion
                                .displayed
                                .as_ref()
                                .is_some_and(|old| old != &sheet.browse)
                            {
                                sheet.motion.replace_results(0., cx);
                            }
                            sheet.motion.displayed = Some(sheet.browse.clone());
                            sheet.selection.reset(rows.len());
                            sheet.scroll.set_offset(point(px(0.), px(0.)));
                            sheet.scroll.scroll_to_item(0);
                        } else if let Some((id, old)) = sheet.expanded.as_ref() {
                            if let Some((_, members)) = stack.as_ref().filter(|_| still_expanded) {
                                sheet.selection.reconcile(old, members);
                            } else if still_expanded {
                                sheet.selection.reset(rows.len());
                                if let Some(index) = rows.iter().position(|item| item.row_id == *id)
                                {
                                    sheet.selection.select(index);
                                }
                            }
                        } else {
                            sheet.selection.reconcile(&sheet.rows, &rows);
                        }
                        if still_expanded {
                            sheet.expanded = stack;
                        }
                        sheet.highlight = SearchHighlight::new(&sheet.query);
                        if preserve_selection
                            && sheet.expanded.is_none()
                            && !sheet
                                .rows
                                .iter()
                                .map(|row| (row.row_id, row.id))
                                .eq(rows.iter().map(|row| (row.row_id, row.id)))
                        {
                            let visible = if sheet.rows.is_empty() {
                                0..1
                            } else {
                                sheet.motion.visible.clone()
                            };
                            sheet.motion.reflow =
                                sheet_motion::Reflow::between(&sheet.rows, &rows, visible, cx);
                        }
                        sheet.rows = rows;
                        if preserve_selection {
                            sheet.reveal_selection();
                        }
                    }
                    Err(error) => {
                        sheet.error = Some(error.to_string());
                        sheet.rows.clear();
                        sheet.header_colors.clear();
                        sheet.expanded = None;
                        sheet.selection.reset(0);
                    }
                }
                sheet.retain_sheet_images(cx);
                cx.notify();
            });
        }));
        let path = self.database.clone();
        let menus = cx.background_spawn(async move {
            let db = reader(&path)?;
            Ok::<_, PersistenceError>((db.facets(&query)?, db.collections()?))
        });
        self.menu_task = Some(cx.spawn(async move |weak, cx| {
            let result = menus.await;
            let _ = weak.update(cx, |sheet, cx| {
                if generation != sheet.generation {
                    return;
                }
                match result {
                    Ok((facets, collections)) => {
                        sheet.facets = facets;
                        sheet.collections = collections;
                        if let Scope::Collection(id) = sheet.browse.scope
                            && !sheet
                                .collections
                                .iter()
                                .any(|collection| collection.id == id)
                        {
                            sheet.choose(Choice::View(Scope::Library), cx);
                            return;
                        }
                        sheet.refresh_popup();
                    }
                    Err(error) => {
                        sheet.facets = ItemFacets::default();
                        sheet.collections.clear();
                        sheet.popup = None;
                        eprintln!("Cannot load Sheet filters: {error}");
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn observe_database(&mut self, cx: &mut Context<Self>) {
        self.observation = Some(observe_changes(self.database.clone(), cx, |sheet, cx| {
            sheet.refresh(!sheet.loading, cx);
        }));
    }

    pub(super) fn can_preview(&self, index: usize, item: &ItemSummary) -> bool {
        !cards::is_masked(
            item,
            self.selection.ordered.contains(&index),
            self.hovered == Some(item.row_id),
        )
    }

    pub(super) fn retain_sheet_images(&mut self, cx: &mut Context<Self>) {
        let mut discarded = Vec::new();
        self.media.retain(|_, (item, media)| {
            let keep = cfg!(windows)
                && item.kind == "image"
                && item.id.is_some()
                && !item.is_file
                && !item.is_stack
                && !item.is_sensitive
                && media.thumbnail.is_some()
                && self.rows.iter().take(24).any(|row| row == item);
            if !keep && let Some(image) = media.thumbnail.take() {
                discarded.push(image);
            }
            keep
        });
        if !discarded.is_empty() {
            cx.defer(move |cx| {
                for image in discarded {
                    cx.drop_image(image, None);
                }
            });
        }
    }

    pub(super) fn load_media(&mut self, visible: std::ops::Range<usize>, cx: &mut Context<Self>) {
        const PARALLEL_LOADS: usize = 3;
        let available = PARALLEL_LOADS.saturating_sub(self.media_tasks.len());
        if available == 0 || self.loading {
            return;
        }
        let items = visible
            .filter_map(|i| {
                let item = self.items().get(i)?;
                (card_media::needed(item)
                    && !self.media.contains_key(&item.row_id)
                    && !self.media_tasks.contains_key(&item.row_id)
                    && self.can_preview(i, item))
                .then(|| item.clone())
            })
            .take(available)
            .collect::<Vec<_>>();
        let generation = self.generation;
        for item in items {
            let path = self.database.clone();
            let id = item.row_id;
            let read = cx.background_spawn(async move {
                let media = card_media::load(&path, &item);
                (item, media)
            });
            let task = cx.spawn(async move |weak, cx| {
                let loaded = read.await;
                let _ = weak.update(cx, |sheet, cx| {
                    if generation == sheet.generation {
                        sheet.media_tasks.remove(&id);
                        sheet.media.insert(id, loaded);
                        cx.notify();
                    }
                });
            });
            self.media_tasks.insert(id, task);
        }
    }

    pub(super) fn load_previews(
        &mut self,
        visible: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.preview_task.is_some() || self.loading {
            return;
        }
        let Some(search) = self.highlight.as_ref() else {
            return;
        };
        let ids = visible
            .filter_map(|index| {
                let item = self.items().get(index)?;
                if item.is_text_truncated
                    && matches!(item.kind.as_str(), "text" | "richText")
                    && !item.is_file
                    && !self.previews.contains_key(&item.row_id)
                    && self.can_preview(index, item)
                    && search.first_range(&item.search_text).is_none()
                {
                    Some(item.row_id)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return;
        }
        let search = search.clone();
        let size = self.size;
        let generation = self.generation;
        let path = self.database.clone();
        let read = cx.background_spawn(async move {
            let db = reader(&path).ok();
            ids.into_iter()
                .map(|id| {
                    let full = db
                        .as_ref()
                        .and_then(|reader| reader.search_text(id).ok().flatten());
                    let snippet = full.as_deref().map(|text| {
                        let result = search.preview_for_card(text, size);
                        if text.starts_with(result) {
                            result.to_owned()
                        } else {
                            format!("…{result}")
                        }
                    });
                    (id, snippet)
                })
                .collect::<Vec<_>>()
        });
        self.preview_task = Some(cx.spawn(async move |weak, cx| {
            let previews = read.await;
            let _ = weak.update(cx, |sheet, cx| {
                if generation != sheet.generation {
                    return;
                }
                sheet.preview_task = None;
                sheet.previews.extend(previews);
                cx.notify();
            });
        }));
    }

    pub(super) fn expand(&mut self, id: i64, cx: &mut Context<Self>) {
        let generation = self.generation;
        let path = self.database.clone();
        let uuid = self.rows.iter().find(|i| i.row_id == id).and_then(|i| i.id);
        let read = cx.background_spawn(async move {
            let db = reader(&path)?;
            let members = match uuid {
                Some(uuid) => db.expand_stack((id, uuid)),
                None => db.stack_members(id),
            }?;
            let missing = missing_files(&db, &members);
            Ok::<_, PersistenceError>((members, missing))
        });
        self.stack_task = Some(cx.spawn(async move |weak, cx| {
            let result = read.await;
            let _ = weak.update(cx, |sheet, cx| {
                if generation != sheet.generation {
                    return;
                }
                match result {
                    Ok((members, missing)) if !members.is_empty() => {
                        sheet.missing_files.extend(missing);
                        sheet.selection.reset(members.len());
                        sheet.expanded = Some((id, members));
                        sheet.motion.replace_results(1., cx);
                        sheet.scroll.set_offset(point(px(0.), px(0.)));
                        sheet.hovered = None;
                        cx.notify();
                    }
                    Err(error) => eprintln!("Cannot open file stack: {error}"),
                    _ => {}
                }
            });
        }));
    }

    pub(super) fn collapse(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.expanded.take() {
            self.motion.replace_results(-1., cx);
            self.selection.reset(self.rows.len());
            if let Some(index) = self.rows.iter().position(|item| item.row_id == id) {
                self.selection.select(index);
            }
            self.hovered = None;
            self.reveal_selection();
            cx.notify();
        }
    }
}

// data_version only compares values on the same connection. Keep this reader
// alive while the panel is visible, including across changes to the query.
pub(super) fn observe_changes<T: 'static>(
    path: PathBuf,
    cx: &mut Context<T>,
    refresh: fn(&mut T, &mut Context<T>),
) -> Task<()> {
    cx.spawn(async move |weak, cx| {
        let initial = cx
            .background_spawn(async move {
                let reader = reader(&path)?;
                let baseline = reader.data_version()?;
                Ok::<_, PersistenceError>((reader, baseline))
            })
            .await;
        let Ok((mut db, mut version)) = initial else {
            return;
        };
        while let Some(changed) = next_change(db, version, cx).await {
            (db, version) = changed;
            if weak.update(cx, refresh).is_err() {
                break;
            }
        }
    })
}

pub(super) async fn next_change(
    mut db: DatabaseReader,
    version: i64,
    cx: &gpui::AsyncApp,
) -> Option<(DatabaseReader, i64)> {
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(500))
            .await;
        let (reader, changed) = cx
            .background_spawn(async move {
                let changed = db.data_version();
                (db, changed)
            })
            .await;
        let current = changed.ok()?;
        if current != version {
            return Some((reader, current));
        }
        db = reader;
    }
}
