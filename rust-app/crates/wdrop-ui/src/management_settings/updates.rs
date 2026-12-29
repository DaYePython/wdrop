use super::*;
use crate::updates::{self, Offer, UpdateRuntime};
use gpui_updater::UpdateStatus;

impl Form<'_, '_> {
    pub(super) fn release_controls(&self, product: Div, runtime: &UpdateRuntime) -> AnyElement {
        let label = if runtime.offer.as_ref().is_some_and(|offer| !offer.expanded) {
            "View Update"
        } else {
            "Check for Updates"
        };
        let check = self.action(
            button("check-for-updates", self.t(label), self.dark),
            !runtime.status.is_busy(),
            |_, _, cx| updates::check_manually(cx),
        );
        let automatic = runtime.automatic;
        let mut rows = vec![
            product.child(check).into_any_element(),
            self.labeled(
                "arrow.triangle.2.circlepath",
                "Check for updates automatically",
                None,
                self.action(switch("auto-updates", automatic), true, move |_, _, cx| {
                    updates::set_automatic(cx, !automatic);
                }),
            ),
        ];
        let status = match &runtime.status {
            UpdateStatus::Checking => Some(self.t("Checking for updates…")),
            UpdateStatus::UpToDate => Some(self.t("wdrop is up to date.")),
            UpdateStatus::Downloading { .. } => Some(self.t("Downloading update…")),
            UpdateStatus::Installing => Some(self.t("Installing update…")),
            UpdateStatus::Errored(error) if error.kind() == gpui_updater::ErrorKind::Network => {
                Some(self.t("Couldn't reach the update server. Try again later."))
            }
            UpdateStatus::Errored(error) => Some(error.to_string()),
            _ => None,
        };
        if let Some(message) = status {
            rows.push(
                div()
                    .text_size(px(12.))
                    .text_color(secondary_text_color(self.dark))
                    .child(message)
                    .into_any_element(),
            );
        }
        if let Some(offer) = &runtime.offer {
            let target = offer.latest.version.to_string();
            let mut details = div().w_full().flex().flex_col().gap(px(9.)).child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{}  {target}", self.t("Update Available"))),
            );
            if offer.expanded {
                if !offer.earlier.is_empty() {
                    details = details.child(self.release_tabs(offer));
                }
                details = details.child(self.release_body(offer));
                if offer.loading() {
                    details = details.child(self.t("Loading release notes…"));
                } else if offer.incomplete {
                    details = details.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(secondary_text_color(self.dark))
                            .child(self.t("Some release notes couldn't be loaded."))
                            .child(self.action(
                                button("retry-release-notes", self.t("Retry"), self.dark),
                                !runtime.status.is_busy(),
                                |_, _, cx| updates::load_history(cx),
                            )),
                    );
                }
                details = details.child(self.release_actions(&target, !runtime.status.is_busy()));
            }
            rows.push(details.into_any_element());
        }
        self.section("About", rows)
    }

    fn release_tabs(&self, offer: &Offer) -> impl IntoElement + use<> {
        let mut tabs = div()
            .id("release-tabs")
            .debug_selector(|| "release-tabs".into())
            .w_full()
            .min_w_0()
            .flex()
            .gap(px(4.))
            .overflow_x_scroll()
            .track_scroll(&offer.tab_scroll);
        for (index, entry) in offer.entries().enumerate() {
            let selected = index == offer.selected;
            let tab = div()
                .id(("release-tab", index))
                .debug_selector(|| format!("release-tab-{}", entry.version))
                .flex_shrink_0()
                .px(px(11.))
                .py(px(4.))
                .rounded(px(6.))
                .text_size(px(12.))
                .cursor_pointer()
                .when(selected, |tab| {
                    tab.bg(accent_fill(self.dark))
                        .text_color(accent(self.dark))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |tab| {
                    let fill = accent_fill(self.dark);
                    tab.hover(move |tab| tab.bg(fill))
                })
                .child(entry.version.to_string());
            tabs = tabs.child(self.action(tab, true, move |_, _, cx| updates::select(index, cx)));
        }
        tabs
    }

    fn release_body(&self, offer: &Offer) -> impl IntoElement + use<> {
        let notes = offer.selected_notes();
        let body = notes.localized(self.manager.chinese);
        let mut content = div().w_full().flex().flex_col().gap(px(5.));
        if body.is_empty() {
            content = content
                .text_color(secondary_text_color(self.dark))
                .child(self.t("No release notes available."));
        }
        for line in body {
            let text = line.replace('`', "");
            let item = if let Some(heading) = text.strip_prefix("#### ") {
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(heading.to_owned())
            } else if let Some(bullet) = text.strip_prefix("- ") {
                div()
                    .flex()
                    .gap(px(6.))
                    .child("•")
                    .child(div().flex_1().min_w_0().child(bullet.to_owned()))
            } else {
                div().child(text)
            };
            content = content.child(item.flex_shrink_0());
        }
        div()
            .id("release-body")
            .debug_selector(|| format!("release-body-{}", notes.version))
            .w_full()
            .max_h(px(210.))
            .overflow_y_scroll()
            .track_scroll(&offer.body_scroll)
            .child(content)
    }

    fn release_actions(&self, target: &str, enabled: bool) -> Div {
        let primary = if cfg!(windows) || cfg!(target_os = "macos") {
            "Install %@"
        } else {
            "Download %@"
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .child(self.action(
                button(
                    "skip-update",
                    self.t("Skip %@").replace("%@", target),
                    self.dark,
                ),
                enabled,
                |_, _, cx| updates::skip(cx),
            ))
            .child(self.action(
                button("remind-later", self.t("Remind Me Later"), self.dark),
                enabled,
                |_, _, cx| updates::remind_later(cx),
            ))
            .child(self.action(
                button(
                    "install-update",
                    self.t(primary).replace("%@", target),
                    self.dark,
                ),
                enabled,
                |_, _, cx| updates::install(cx),
            ))
    }
}
