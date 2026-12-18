use super::management::{ManagementWindow, SettingsPage, StorageAction};
use super::*;
use controls::{accent, accent_fill, button, group, row, section, switch};
use gpui::{
    AnyElement, Div, ElementId, FontWeight, Stateful, div, linear_color_stop, linear_gradient, rgb,
    rgba,
};
use wdrop_domain::PreferenceKey as Pref;

mod application;
mod content;
pub(crate) mod controls;
pub(super) mod icons;
mod privacy;
mod storage;

type Cx<'a> = Context<'a, ManagementWindow>;

struct Form<'a, 'cx> {
    manager: &'a ManagementWindow,
    cx: &'a Cx<'cx>,
    dark: bool,
}

pub(super) fn render(
    manager: &ManagementWindow,
    page: SettingsPage,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> impl IntoElement + use<> {
    let form = Form { manager, dark, cx };
    let sections = match page {
        SettingsPage::General => form.general(),
        SettingsPage::Sheet => form.sheet(),
        SettingsPage::Clipboard => form.clipboard(),
        SettingsPage::ShelfAndLibrary => form.shelf_and_library(),
        SettingsPage::Storage => form.storage(),
        SettingsPage::Privacy => form.privacy(),
        SettingsPage::Classification | SettingsPage::Categories | SettingsPage::Models => {
            manager.intelligence_sections(page, dark, cx)
        }
        SettingsPage::AgentAccess => manager.agent_sections(dark, cx),
    };
    SettingsForm {
        page,
        dark,
        title: page.title(manager.chinese),
        summary: page.summary(manager.chinese),
        sections,
    }
}

#[derive(gpui::IntoElement)]
struct SettingsForm {
    page: SettingsPage,
    dark: bool,
    title: String,
    summary: String,
    sections: Vec<AnyElement>,
}

impl RenderOnce for SettingsForm {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let index = self.page as usize;
        let scroll =
            window.use_keyed_state(("settings-offset", index), cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx);
        // The management window reserves 36 pt for the transparent title bar above the form.
        let travel = f32::from(scroll.max_offset().height).clamp(0., 36.);
        let offset = (-f32::from(scroll.offset().y)).clamp(0., travel);
        let progress = offset / 36.;
        let margin = ((f32::from(scroll.bounds().size.width) - 600.) / 2.).max(24.) + 4.;
        let canvas = rgb(if self.dark { 0x1d1d1d } else { 0xf5f5f5 });
        let title = div()
            .debug_selector(|| "settings-title".into())
            .text_size(px(22. - 9. * progress))
            .line_height(px(26.))
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
            .child(self.title);
        let mut heading = div().h(px(26.));
        let mut docked = None;
        if offset == 0. {
            heading = heading.child(title);
        } else {
            docked = Some(
                div()
                    .absolute()
                    .top(px(5. - offset))
                    .left(px(margin + (12. - margin) * progress))
                    .right(px(12.))
                    .child(title),
            );
        }
        let form = div()
            .debug_selector(|| "settings-form".into())
            .w(px(600.))
            .max_w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(
                div()
                    .px(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(heading)
                    .child(
                        div()
                            .text_color(secondary_text_color(self.dark))
                            .child(self.summary),
                    ),
            )
            .children(self.sections);
        div()
            .relative()
            .tab_group()
            .size_full()
            .bg(canvas)
            .text_size(px(13.))
            .line_height(px(17.))
            .child(
                div()
                    .id(("management-settings-scroll", index))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .px(px(24.))
                            .pt(px(5.))
                            .pb(px(28.))
                            .child(form),
                    ),
            )
            .when(offset > 0., |shell| {
                shell.child(
                    div()
                        .absolute()
                        .top_0()
                        .w_full()
                        .h(px(10.))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(canvas, 0.),
                            linear_color_stop(canvas, 1.).opacity(0.),
                        )),
                )
            })
            .children(docked)
    }
}

impl Form<'_, '_> {
    fn t(&self, key: &str) -> String {
        self.manager.t_value(key)
    }

    fn section(&self, title: &str, rows: Vec<AnyElement>) -> AnyElement {
        section(&self.t(title), rows, self.dark)
    }

    fn footer(&self, key: &str) -> Option<AnyElement> {
        Some(div().child(self.t(key)).into_any_element())
    }

    fn labeled(
        &self,
        icon: &'static str,
        title: &str,
        description: Option<&str>,
        control: impl IntoElement,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(icons::tile(icon, self.dark))
            .child(row(&self.t(title), description, control, self.dark))
            .into_any_element()
    }

    fn action(
        &self,
        control: Stateful<Div>,
        enabled: bool,
        run: impl Fn(&mut ManagementWindow, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.action_at(control, enabled, move |manager, _, window, cx| {
            run(manager, window, cx);
        })
    }

    fn action_at(
        &self,
        control: Stateful<Div>,
        enabled: bool,
        run: impl Fn(&mut ManagementWindow, &gpui::ClickEvent, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        if !enabled {
            return disabled(control);
        }
        controls::focusable(control, self.dark).on_click(self.cx.listener(
            move |manager, event, window, cx| {
                run(manager, event, window, cx);
            },
        ))
    }

    fn toggle(
        &self,
        icon: &'static str,
        title: &str,
        description: Option<&str>,
        key: &'static str,
        fallback: bool,
    ) -> AnyElement {
        let current = self.manager.preference_bool(key, fallback);
        let control = self.action(
            switch(key, current),
            self.manager.can_write(),
            move |manager, _, cx| {
                manager.set_preference_bool(key, !current, cx);
            },
        );
        self.labeled(
            icon,
            title,
            description.map(|key| self.t(key)).as_deref(),
            control,
        )
    }

    fn picker(
        &self,
        icon: &'static str,
        title: &str,
        description: Option<&str>,
        key: &'static str,
        default: i64,
        options: &'static [(i64, &'static str)],
    ) -> AnyElement {
        let current = self.manager.preference_integer(key, default);
        let selected = options.iter().position(|(value, _)| *value == current);
        let labels: Vec<_> = options
            .iter()
            .map(|(_, label)| {
                if key == Pref::CLIPBOARD_MAXIMUM_ITEM_COUNT {
                    self.t("%@ items").replace("%@", label)
                } else {
                    self.t(label)
                }
            })
            .collect();
        let title_value = selected
            .map(|i| labels[i].clone())
            .unwrap_or_else(|| current.to_string());
        let (button, bounds) = controls::track_bounds(menu_button(key, title_value, self.dark));
        let control = self.action_at(
            button,
            self.manager.can_write(),
            move |manager, event, window, cx| {
                let anchor = controls::picker_origin(&bounds, event, selected);
                manager.show_picker(
                    labels.clone(),
                    selected,
                    anchor,
                    window,
                    cx,
                    move |manager, index, cx| {
                        if let Some(&(value, _)) = options.get(index) {
                            manager.set_preference_integer(key, value, cx);
                        }
                    },
                );
            },
        );
        self.labeled(
            icon,
            title,
            description.map(|key| self.t(key)).as_deref(),
            control,
        )
    }

    fn redirect(&self, id: &'static str, label: &str, page: SettingsPage) -> Stateful<Div> {
        self.action(
            button(id, self.t(label), self.dark),
            true,
            move |manager, _, cx| {
                manager.settings_page(page, cx);
            },
        )
    }
}

fn disabled(control: Stateful<Div>) -> Stateful<Div> {
    control.opacity(0.45).cursor_default()
}

fn menu_button(id: impl Into<ElementId>, label: String, dark: bool) -> Stateful<Div> {
    button(id, label, dark)
        .flex_shrink_0()
        .min_w(px(90.))
        .pr(px(3.))
        .gap(px(9.))
        .justify_between()
        .child(
            div()
                .w(px(16.))
                .h(px(17.))
                .rounded(px(4.))
                .bg(accent(dark))
                .flex()
                .items_center()
                .justify_center()
                .child(symbol("chevron.up.chevron.down", 0xffffff, 11.)),
        )
}

fn error_text(message: String) -> AnyElement {
    div()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(rgb(0xe54842))
        .child(message)
        .into_any_element()
}
