use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use uuid::Uuid;
use wdrop_domain::{ItemKind, SheetCardSize, StorageMode, Zone, category_keys_for_query};
use wdrop_persistence::{ItemFilter, ItemQuery, QueryScope, QuerySort, QuerySortField};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    Clipboard,
    Shelf,
    Library,
    Collection(Uuid),
    RecentlyDeleted,
}

impl From<Zone> for Scope {
    fn from(zone: Zone) -> Self {
        match zone {
            Zone::Clipboard => Self::Clipboard,
            Zone::Shelf => Self::Shelf,
            Zone::Library => Self::Library,
        }
    }
}

impl Scope {
    pub fn zone(self) -> Zone {
        match self {
            Self::Clipboard => Zone::Clipboard,
            Self::Shelf => Zone::Shelf,
            Self::Library | Self::Collection(_) | Self::RecentlyDeleted => Zone::Library,
        }
    }

    pub fn adjacent(self, forward: bool) -> Self {
        match (self.zone(), forward) {
            (Zone::Clipboard, true) | (Zone::Library, false) => Self::Shelf,
            (Zone::Shelf, true) | (Zone::Clipboard, false) => Self::Library,
            (Zone::Library, true) | (Zone::Shelf, false) => Self::Clipboard,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Period {
    Today,
    Week,
    Month,
}

impl Period {
    pub fn title(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Week => "Last 7 Days",
            Self::Month => "Last 30 Days",
        }
    }

    fn since(self, now: DateTime<Local>) -> DateTime<Utc> {
        match self {
            Self::Today => {
                // A time zone can jump past midnight on the day daylight saving begins.
                let midnight = now.date_naive().and_hms_opt(0, 0, 0).unwrap();
                (0..1_440)
                    .find_map(|minutes| {
                        Local
                            .from_local_datetime(&(midnight + Duration::minutes(minutes)))
                            .earliest()
                    })
                    .unwrap_or(now)
            }
            Self::Week => now - Duration::days(7),
            Self::Month => now - Duration::days(30),
        }
        .with_timezone(&Utc)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    View(Scope),
    AllTypes,
    Kind(ItemKind),
    Storage(StorageMode),
    Category(Option<String>),
    Source(Option<String>),
    Time(Option<Period>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Browse {
    pub scope: Scope,
    pub filter: ItemFilter,
    pub period: Option<Period>,
}

fn toggle<T: PartialEq>(slot: &mut Option<T>, value: Option<T>) {
    *slot = if *slot == value { None } else { value };
}

impl Browse {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            filter: ItemFilter::default(),
            period: None,
        }
    }

    pub fn filtered(&self) -> bool {
        self.period.is_some() || self.filter != ItemFilter::default()
    }

    pub fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::View(scope) => {
                if self.scope.zone() != scope.zone() {
                    *self = Self::new(scope);
                } else {
                    self.scope = scope;
                }
            }
            Choice::AllTypes => {
                self.filter.kind = None;
                self.filter.storage = None;
            }
            Choice::Kind(kind) => toggle(&mut self.filter.kind, Some(kind)),
            Choice::Storage(storage) => toggle(&mut self.filter.storage, Some(storage)),
            Choice::Category(key) => toggle(&mut self.filter.category, key),
            Choice::Source(bundle) => toggle(&mut self.filter.source_app, bundle),
            Choice::Time(period) => toggle(&mut self.period, period),
        }
    }

    pub fn query(&self, text: &str, now: DateTime<Local>) -> ItemQuery {
        let scope = match self.scope {
            Scope::Collection(id) => QueryScope::Collection(id),
            Scope::RecentlyDeleted => QueryScope::RecentlyDeleted,
            other => QueryScope::Zone(other.zone()),
        };
        let mut request = ItemQuery::new(scope, text, 500);
        request.category_keys = category_keys_for_query(text);
        request.filter = self.filter.clone();
        request.filter.since = self.period.map(|period| period.since(now));
        if self.scope == Scope::RecentlyDeleted && text.trim().is_empty() && !self.filtered() {
            request.sort = Some(QuerySort {
                field: QuerySortField::Date,
                ascending: false,
            });
        }
        request
    }

    pub fn empty_state(&self, query: &str) -> (&'static str, &'static str) {
        if !query.trim().is_empty() {
            return (
                "No Results for “%@”",
                "Try a different keyword, or press ⇥ to switch tabs.",
            );
        }
        if self.filtered() {
            return ("No Matching Items", "Try removing a filter.");
        }
        match self.scope {
            Scope::Clipboard => (
                "No Clipboard History Yet",
                "Things you copy will appear here.",
            ),
            Scope::Shelf => (
                "Shelf Is Empty",
                "While dragging files, shake the mouse to drop them here.",
            ),
            Scope::Library => (
                "Nothing Here Yet",
                "Select a card and press ⌘P to pin it to the library.",
            ),
            Scope::Collection(_) => (
                "This Collection Is Empty",
                "Right-click a card and choose Add to Collection.",
            ),
            Scope::RecentlyDeleted => (
                "No Recently Deleted Items",
                "Items deleted from the library stay here for 30 days.",
            ),
        }
    }
}

/// The last selected card is current. Shift ranges follow the direction from the anchor.
#[derive(Debug, Default)]
pub struct Selection {
    pub ordered: Vec<usize>,
    anchor: usize,
    base: Vec<usize>,
}

impl Selection {
    pub fn reconcile(
        &mut self,
        previous: &[wdrop_persistence::ItemSummary],
        next: &[wdrop_persistence::ItemSummary],
    ) {
        let by_id: std::collections::HashMap<_, _> = next
            .iter()
            .enumerate()
            .map(|(i, item)| ((item.row_id, item.id), i))
            .collect();
        let remap = |&index: &usize| {
            let item = previous.get(index)?;
            by_id.get(&(item.row_id, item.id)).copied()
        };
        self.ordered = self.ordered.iter().filter_map(remap).collect();
        if let Some(current) = self.current() {
            self.anchor = remap(&self.anchor).unwrap_or(current);
            self.base = self.base.iter().filter_map(remap).collect();
        } else {
            self.reset(next.len());
        }
    }

    pub fn reset(&mut self, count: usize) {
        *self = Self::default();
        if count > 0 {
            self.select(0);
        }
    }

    pub fn select(&mut self, index: usize) {
        self.ordered = vec![index];
        self.anchor = index;
        self.base.clear();
    }

    pub fn current(&self) -> Option<usize> {
        self.ordered.last().copied()
    }

    pub fn click(&mut self, index: usize, command: bool, shift: bool) {
        if command {
            if let Some(position) = self.ordered.iter().position(|&i| i == index) {
                if self.ordered.len() == 1 {
                    return;
                }
                self.ordered.remove(position);
            } else {
                self.ordered.push(index);
            }
            self.anchor = index;
            self.base = self
                .ordered
                .iter()
                .copied()
                .filter(|&i| i != index)
                .collect();
        } else if shift && !self.ordered.is_empty() {
            let range = self.anchor.min(index)..=self.anchor.max(index);
            self.ordered = self
                .base
                .iter()
                .copied()
                .filter(|i| !range.contains(i))
                .collect();
            if index < self.anchor {
                self.ordered.extend(range.rev());
            } else {
                self.ordered.extend(range);
            }
        } else {
            self.select(index);
        }
    }

    pub fn step(&mut self, count: usize, delta: i32, extend: bool) {
        if let Some(current) = self.current().filter(|&index| index < count) {
            let index = current.saturating_add_signed(delta as isize).min(count - 1);
            self.click(index, false, extend);
        } else {
            self.reset(count);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CardLayout {
    pub width: f32,
    pub height: f32,
    pub lines: usize,
}

impl From<SheetCardSize> for CardLayout {
    fn from(size: SheetCardSize) -> Self {
        let (width, height, lines) = match size {
            SheetCardSize::Small => (164., 188., 5),
            SheetCardSize::Medium => (196., 224., 7),
            SheetCardSize::Large => (236., 270., 9),
        };
        Self {
            width,
            height,
            lines,
        }
    }
}

impl CardLayout {
    pub fn window_height(self) -> f32 {
        self.height + 76. + 16.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_left_keeps_paste_order_and_reversing_retracts_the_range() {
        let mut selection = Selection::default();
        selection.select(4);
        selection.step(6, -1, true);
        selection.step(6, -1, true);
        assert_eq!(selection.ordered, [4, 3, 2]);
        selection.step(6, 1, true);
        assert_eq!(selection.ordered, [4, 3]);
        selection.click(1, true, false);
        selection.click(3, false, true);
        assert_eq!(selection.ordered, [4, 1, 2, 3]);
        selection.click(5, false, true);
        assert_eq!(selection.ordered, [1, 2, 3, 4, 5]);
        selection.click(0, false, false);
        selection.click(0, true, false);
        assert_eq!(selection.ordered, [0]);
        selection.step(0, 1, true);
        assert_eq!(selection.current(), None);
    }

    #[test]
    fn recent_deletions_use_deletion_date_only_when_browsing_without_filters() {
        let now = Local::now();
        let mut state = Browse::new(Scope::RecentlyDeleted);
        assert_eq!(
            state.query(" \n", now).sort,
            Some(QuerySort {
                field: QuerySortField::Date,
                ascending: false
            })
        );
        assert_eq!(state.query("apple", now).sort, None);
        state.choose(Choice::Time(Some(Period::Week)));
        let request = state.query("", now);
        assert_eq!(request.sort, None);
        assert_eq!(
            request.filter.since.unwrap(),
            now.with_timezone(&Utc) - Duration::days(7)
        );
        state.choose(Choice::View(Scope::Collection(Uuid::nil())));
        assert!(state.filtered());
        state.choose(Choice::View(Scope::Shelf));
        assert!(!state.filtered());
    }

    #[test]
    fn type_and_storage_are_independent_and_all_types_clears_both() {
        let mut state = Browse::new(Scope::Shelf);
        state.choose(Choice::Kind(ItemKind::Pdf));
        state.choose(Choice::Storage(StorageMode::Moved));
        state.choose(Choice::Source(Some("com.apple.finder".into())));
        state.choose(Choice::Kind(ItemKind::Pdf));
        assert_eq!(state.filter.kind, None);
        assert_eq!(state.filter.storage, Some(StorageMode::Moved));
        state.choose(Choice::AllTypes);
        assert_eq!(state.filter.storage, None);
        assert_eq!(state.filter.source_app.as_deref(), Some("com.apple.finder"));
    }
}
