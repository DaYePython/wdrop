use super::*;
use chrono::{DateTime, Local, TimeDelta, TimeZone, Utc};

impl Form<'_, '_> {
    pub(super) fn clipboard(&self) -> Vec<AnyElement> {
        let mut sections = Vec::new();
        if self.manager.pending_save_failure(self.cx) {
            let retry = self.action(
                button("retry-saving", self.t("Retry Saving"), self.dark),
                self.manager.can_write() && !self.manager.storage_busy(),
                |manager, _, cx| manager.retry_saving(cx),
            );
            let detail = self.t(
                "Pending items are kept. Free up disk space or reconnect the storage, then retry.",
            );
            let warning = self.labeled(
                "exclamationmark.triangle",
                "Can't Save · Recording Paused",
                Some(&detail),
                retry,
            );
            sections.push(self.section("", vec![warning]));
        }
        sections.push(self.section(
            "Recording",
            vec![
                self.toggle(
                    "doc.on.clipboard",
                    "Record clipboard history",
                    None,
                    Pref::RECORDS_CLIPBOARD,
                    true,
                ),
                self.toggle(
                    "gearshape.2",
                    "Record content marked as auto-generated",
                    Some("Some apps mark what they put on the clipboard without you copying it."),
                    Pref::CLIPBOARD_RECORDS_AUTO_GENERATED,
                    false,
                ),
                self.toggle(
                    "arrow.up.to.line",
                    "Move items to the front after pasting",
                    None,
                    Pref::CLIPBOARD_MOVES_PASTED_TO_FRONT,
                    true,
                ),
            ],
        ));
        sections.push(self.lan());
        let retention = vec![
            self.picker(
                "clock",
                "Keep history for",
                None,
                Pref::CLIPBOARD_RETENTION_DAYS,
                30,
                &[(1, "1 Day"), (7, "7 Days"), (30, "30 Days"), (90, "90 Days"), (0, "Forever")],
            ),
            self.picker(
                "number",
                "Keep at most",
                None,
                Pref::CLIPBOARD_MAXIMUM_ITEM_COUNT,
                5_000,
                &[(500, "500"), (1_000, "1,000"), (5_000, "5,000"), (10_000, "10,000"), (50_000, "50,000")],
            ),
            self.picker(
                "doc",
                "Largest item",
                Some("Formats that don't fit are skipped. Plain text is kept first."),
                Pref::CLIPBOARD_MAXIMUM_ITEM_SIZE_MB,
                20,
                &[(5, "5 MB"), (10, "10 MB"), (20, "20 MB"), (50, "50 MB"), (100, "100 MB")],
            ),
            self.picker(
                "internaldrive",
                "Total size",
                Some("When history gets larger than the total size, the oldest images and files are deleted first."),
                Pref::CLIPBOARD_MAXIMUM_TOTAL_SIZE_MB,
                2_048,
                &[(512, "512 MB"), (1_024, "1 GB"), (2_048, "2 GB"), (5_120, "5 GB"), (10_240, "10 GB")],
            ),
        ];
        sections.push(self.section("Retention", retention));
        sections.push(self.history());
        sections
    }

    fn history(&self) -> AnyElement {
        let size = self
            .manager
            .storage_usage()
            .and_then(|usage| usage.areas.iter().find(|(area, _, _)| area == "clipboard"))
            .map(|(_, _, bytes)| self.t("Uses %@.").replace("%@", &self.bytes(*bytes)));
        let (clear_button, bounds) = controls::track_bounds(menu_button(
            "clear-history",
            self.t("Clear History"),
            self.dark,
        ));
        let clear = self.action_at(
            clear_button,
            self.manager.can_write() && !self.manager.storage_busy(),
            move |manager, event, window, cx| {
                let labels = ["Last Hour", "Today", "All History"].map(|key| manager.t_value(key));
                let anchor = controls::picker_origin(&bounds, event, None);
                manager.show_picker(
                    labels.into(),
                    None,
                    anchor,
                    window,
                    cx,
                    |manager, index, cx| {
                        if let Some((since, key)) = clear_range(index, Utc::now()) {
                            manager.request_clear_history(since, &manager.t_value(key), cx);
                        }
                    },
                );
            },
        );
        let mut rows = vec![self.labeled("trash", "Clipboard history", size.as_deref(), clear)];
        if let Some(error) = self.manager.storage_error() {
            if self.manager.storage_usage().is_some() {
                let message =
                    self.t("Some items couldn't be removed. Check the storage and try again.");
                let close = self.action(
                    button("dismiss-clear-error", self.t("Close"), self.dark),
                    true,
                    |manager, _, cx| manager.reload_usage(cx),
                );
                rows.push(self.labeled(
                    "exclamationmark.triangle",
                    "Couldn't Clear History",
                    Some(&message),
                    close,
                ));
            } else {
                rows.push(self.usage_error(error));
            }
        }
        self.section("", rows)
    }

    pub(super) fn shelf_and_library(&self) -> Vec<AnyElement> {
        let reset = self.action(
            button("reset-cut", self.t("Show Again"), self.dark),
            self.manager.can_write()
                && self.manager.preference_bool(Pref::HAS_EXPLAINED_CUT, false),
            |manager, _, cx| manager.set_preference_bool(Pref::HAS_EXPLAINED_CUT, false, cx),
        );
        let mut shelf = Vec::new();
        if CAPABILITIES.drag_drop.available() {
            shelf.push(self.toggle(
                "arrow.up.forward.square",
                "Remove items after dragging them out",
                None,
                Pref::SHELF_REMOVES_DRAGGED_ITEMS,
                true,
            ));
        }
        shelf.push(self.picker(
            "timer",
            "Clean up idle items after",
            None,
            Pref::SHELF_IDLE_DAYS,
            3,
            &[(1, "1 Day"), (3, "3 Days"), (7, "7 Days"), (0, "Never")],
        ));
        let library = vec![
            self.toggle(
                "doc.on.doc",
                "Convert references to copies when pinning",
                Some("A copy keeps the item even if the original file is deleted."),
                Pref::PIN_CONVERTS_REFERENCES,
                true,
            ),
            self.picker(
                "questionmark.app",
                "Ask before copying files larger than",
                Some("wdrop only asks when it can't clone the file, such as when it's on another disk."),
                Pref::LARGE_FILE_THRESHOLD_MB,
                1_024,
                &[(500, "500 MB"), (1_024, "1 GB"), (5_120, "5 GB"), (10_240, "10 GB")],
            ),
            self.picker(
                "trash",
                "Keep recently deleted items for",
                None,
                Pref::RECENTLY_DELETED_DAYS,
                30,
                &[(7, "7 Days"), (30, "30 Days"), (90, "90 Days")],
            ),
        ];
        let storage = self.redirect("show-storage", "Show Storage", SettingsPage::Storage);
        let detail = self
            .t("Explains that cut files move into the library and can be put back at any time.");
        let mut actions = vec![self.labeled("internaldrive", "sidebar.storage", None, storage)];
        if CAPABILITIES.native_dialogs.available() {
            actions.push(self.labeled(
                "scissors",
                "Explanation before the first cut",
                Some(&detail),
                reset,
            ));
        }
        vec![
            self.section("Shelf", shelf),
            self.section("Library", library),
            self.section("", actions),
        ]
    }
}

fn clear_range(index: usize, now: DateTime<Utc>) -> Option<(Option<DateTime<Utc>>, &'static str)> {
    clear_range_at(index, now, &Local)
}

fn clear_range_at<Tz>(
    index: usize,
    now: DateTime<Utc>,
    timezone: &Tz,
) -> Option<(Option<DateTime<Utc>>, &'static str)>
where
    Tz: TimeZone,
{
    match index {
        0 => Some((
            Some(now - TimeDelta::hours(1)),
            "Clear the last hour of clipboard history?",
        )),
        1 => {
            let local = now.with_timezone(timezone);
            let start = local.date_naive().and_hms_opt(0, 0, 0)?;
            // Some zones move their clocks forward at midnight (00:00 -> 01:00).
            let since = (0..=180)
                .find_map(|minutes| {
                    timezone
                        .from_local_datetime(&(start + TimeDelta::minutes(minutes)))
                        .earliest()
                })?
                .with_timezone(&Utc);
            Some((Some(since), "Clear today's clipboard history?"))
        }
        2 => Some((None, "Clear all clipboard history?")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, MappedLocalTime, NaiveDate, NaiveDateTime, TimeZone};

    /// Test zone that transitions from UTC-5 to UTC-4 at `transition_hour` on 2026-03-08.
    #[derive(Clone)]
    struct SpringForwardZone {
        transition_hour: u32,
    }

    impl TimeZone for SpringForwardZone {
        type Offset = FixedOffset;

        fn from_offset(offset: &Self::Offset) -> Self {
            let _ = offset;
            Self { transition_hour: 2 }
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<Self::Offset> {
            let _ = local;
            MappedLocalTime::Single(FixedOffset::west_opt(5 * 3_600).unwrap())
        }

        fn offset_from_local_datetime(
            &self,
            local: &NaiveDateTime,
        ) -> MappedLocalTime<Self::Offset> {
            let gap_start = NaiveDate::from_ymd_opt(2026, 3, 8)
                .unwrap()
                .and_hms_opt(self.transition_hour, 0, 0)
                .unwrap();
            let gap_end = gap_start + TimeDelta::hours(1);
            if *local < gap_start {
                MappedLocalTime::Single(FixedOffset::west_opt(5 * 3_600).unwrap())
            } else if *local < gap_end {
                MappedLocalTime::None
            } else {
                MappedLocalTime::Single(FixedOffset::west_opt(4 * 3_600).unwrap())
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
            let _ = utc;
            FixedOffset::west_opt(5 * 3_600).unwrap()
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
            let switch_utc = NaiveDate::from_ymd_opt(2026, 3, 8)
                .unwrap()
                .and_hms_opt(self.transition_hour + 5, 0, 0)
                .unwrap();
            if *utc < switch_utc {
                FixedOffset::west_opt(5 * 3_600).unwrap()
            } else {
                FixedOffset::west_opt(4 * 3_600).unwrap()
            }
        }
    }

    #[test]
    fn history_choices_respect_daylight_saving_and_midnight_gaps() {
        let now = Utc.with_ymd_and_hms(2026, 3, 8, 16, 0, 0).unwrap();
        let midnight = Utc.with_ymd_and_hms(2026, 3, 8, 5, 0, 0).unwrap();

        // Noon is EDT (UTC-4), while the same day's 00:00 was EST (UTC-5 -> 05:00 UTC).
        let new_york = SpringForwardZone { transition_hour: 2 };
        assert_eq!(
            clear_range_at(0, now, &new_york).unwrap().0,
            Some(now - TimeDelta::seconds(3600))
        );
        assert_eq!(clear_range_at(1, now, &new_york).unwrap().0, Some(midnight));
        assert_eq!(clear_range_at(2, now, &new_york).unwrap().0, None);
        assert!(clear_range_at(3, now, &new_york).is_none());

        // Zones that jump 00:00 -> 01:00 at midnight start the day at 01:00 UTC-4 (05:00 UTC).
        let midnight_gap = SpringForwardZone { transition_hour: 0 };
        assert_eq!(
            clear_range_at(1, now, &midnight_gap).unwrap().0,
            Some(midnight)
        );
    }
}
